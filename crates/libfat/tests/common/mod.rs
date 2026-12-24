// SPDX-License-Identifier: BSD-3-Clause

//! Makes and checks volumes without the library.

#![allow(dead_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

use libfat::{BlockDevice, DateTime, DeviceError, FatKind, MountOptions};

pub const SECTOR: usize = 512;

pub fn clock() -> Option<DateTime> {
    Some(DateTime { year: 2024, month: 2, day: 29, hour: 23, minute: 59, second: 58 })
}

pub const OPTIONS: MountOptions = MountOptions { clock: Some(clock), ..MountOptions::DEFAULT };

/// The size of a new volume.
#[derive(Clone, Copy, Debug)]
pub struct Format {
    pub kind: FatKind,
    /// Sectors before the volume.
    pub start: u32,
    pub sectors_per_cluster: u32,
    pub clusters: u32,
    pub root_entries: u32,
    pub tables: u32,
}

impl Format {
    pub const FAT12: Self = Self {
        kind: FatKind::Fat12,
        start: 0,
        sectors_per_cluster: 1,
        clusters: 700,
        root_entries: 112,
        tables: 2,
    };
    pub const FAT16: Self =
        Self { kind: FatKind::Fat16, clusters: 4100, root_entries: 512, ..Self::FAT12 };
    pub const FAT32: Self =
        Self { kind: FatKind::Fat32, clusters: 900, root_entries: 0, ..Self::FAT12 };

    fn reserved(&self) -> u32 {
        if self.kind == FatKind::Fat32 { 32 } else { 1 }
    }

    fn table_sectors(&self) -> u32 {
        let bits = match self.kind {
            FatKind::Fat12 => 12,
            FatKind::Fat16 => 16,
            FatKind::Fat32 => 32,
        };
        ((self.clusters + 2) * bits).div_ceil(SECTOR as u32 * 8)
    }

    fn data(&self) -> u32 {
        self.reserved() + self.tables * self.table_sectors() + self.root_entries / 16
    }

    pub fn sectors(&self) -> u32 {
        self.data() + self.clusters * self.sectors_per_cluster
    }

    /// Makes an image with a partition table, unless the volume starts at the first sector.
    pub fn image(&self) -> Vec<u8> {
        let mut image = vec![0; (self.start + self.sectors()) as usize * SECTOR];
        if self.start > 0 {
            let entry = &mut image[0x1be..0x1ce];
            entry[4] = 0x0c;
            entry[8..12].copy_from_slice(&self.start.to_le_bytes());
            entry[12..16].copy_from_slice(&self.sectors().to_le_bytes());
            image[0x1fe..0x200].copy_from_slice(&[0x55, 0xaa]);
        }

        let volume = &mut image[self.start as usize * SECTOR..];
        volume[..3].copy_from_slice(&[0xeb, 0x3c, 0x90]);
        volume[0x0b..0x0d].copy_from_slice(&(SECTOR as u16).to_le_bytes());
        volume[0x0d] = self.sectors_per_cluster as u8;
        volume[0x0e] = self.reserved() as u8;
        volume[0x10] = self.tables as u8;
        volume[0x11..0x13].copy_from_slice(&(self.root_entries as u16).to_le_bytes());
        volume[0x15] = 0xf8;
        volume[0x20..0x24].copy_from_slice(&self.sectors().to_le_bytes());
        volume[0x1fe..0x200].copy_from_slice(&[0x55, 0xaa]);
        let extended = if self.kind == FatKind::Fat32 {
            volume[0x24..0x28].copy_from_slice(&self.table_sectors().to_le_bytes());
            volume[0x2c] = 2;
            volume[0x30] = 1;
            volume[SECTOR..][..4].copy_from_slice(b"RRaA");
            volume[SECTOR + 0x1e4..][..4].copy_from_slice(b"rrAa");
            volume[SECTOR + 0x1e8..][..4].copy_from_slice(&(self.clusters - 1).to_le_bytes());
            volume[SECTOR + 0x1fe..][..2].copy_from_slice(&[0x55, 0xaa]);
            0x40
        } else {
            volume[0x16..0x18].copy_from_slice(&(self.table_sectors() as u16).to_le_bytes());
            0x24
        };
        volume[extended + 2] = 0x29;
        volume[extended + 7..][..11].copy_from_slice(b"BOOT LABEL ");
        volume[extended + 18..][..5].copy_from_slice(b"FAT  ");

        for table in 0..self.tables {
            let table = (self.reserved() + table * self.table_sectors()) as usize * SECTOR;
            let first: &[u8] = match self.kind {
                FatKind::Fat12 => &[0xf8, 0xff, 0xff],
                FatKind::Fat16 => &[0xf8, 0xff, 0xff, 0xff],
                FatKind::Fat32 => {
                    &[0xf8, 0xff, 0xff, 0x0f, 0xff, 0xff, 0xff, 0x0f, 0xff, 0xff, 0xff, 0x0f]
                }
            };
            volume[table..][..first.len()].copy_from_slice(first);
        }
        image
    }

    fn sector<'i>(&self, image: &'i [u8], sector: u32) -> &'i [u8] {
        &image[(self.start + sector) as usize * SECTOR..]
    }

    fn table<'i>(&self, image: &'i [u8], index: u32) -> &'i [u8] {
        let table = self.reserved() + index * self.table_sectors();
        &self.sector(image, table)[..self.table_sectors() as usize * SECTOR]
    }

    pub fn link(&self, image: &[u8], cluster: u32) -> u32 {
        let table = self.table(image, 0);
        let cluster = cluster as usize;
        match self.kind {
            FatKind::Fat12 => {
                let at = cluster + cluster / 2;
                let pair = u16::from_le_bytes([table[at], table[at + 1]]);
                (if cluster % 2 == 1 { pair >> 4 } else { pair & 0xfff }).into()
            }
            FatKind::Fat16 => {
                u16::from_le_bytes([table[cluster * 2], table[cluster * 2 + 1]]).into()
            }
            FatKind::Fat32 => {
                u32::from_le_bytes(table[cluster * 4..][..4].try_into().unwrap()) & 0x0fff_ffff
            }
        }
    }

    fn is_end(&self, link: u32) -> bool {
        match self.kind {
            FatKind::Fat12 => link >= 0xff8,
            FatKind::Fat16 => link >= 0xfff8,
            FatKind::Fat32 => link >= 0x0fff_fff8,
        }
    }

    fn chain(&self, image: &[u8], start: u32) -> Result<Vec<u32>, String> {
        let mut chain = Vec::new();
        let mut cluster = start;
        while !self.is_end(cluster) {
            if !(2..self.clusters + 2).contains(&cluster) || chain.len() > self.clusters as usize {
                return Err(format!("chain of {start} leads to {cluster}"));
            }
            chain.push(cluster);
            cluster = self.link(image, cluster);
        }
        Ok(chain)
    }

    fn cluster<'i>(&self, image: &'i [u8], cluster: u32) -> &'i [u8] {
        let sector = self.data() + (cluster - 2) * self.sectors_per_cluster;
        &self.sector(image, sector)[..self.sectors_per_cluster as usize * SECTOR]
    }

    /// Checks everything that has to be right at any time.
    pub fn check(&self, image: &[u8]) -> Result<Leftovers, String> {
        let mut owners = HashMap::new();
        let mut leftovers = Leftovers::default();
        let root = if self.kind == FatKind::Fat32 { 2 } else { 0 };
        self.check_dir(image, "", root, 0, &mut owners, &mut leftovers)?;
        let used = |cluster: &u32| self.link(image, *cluster) != 0;
        let used = (2..self.clusters + 2).filter(used).count() as u32;
        leftovers.clusters += used - owners.len() as u32;
        Ok(leftovers)
    }

    /// Checks that nothing is wrong on a volume that was unmounted.
    pub fn check_all(&self, image: &[u8]) {
        assert_eq!(self.check(image), Ok(Leftovers::default()));
        for index in 1..self.tables {
            assert!(self.table(image, 0) == self.table(image, index), "tables are not the same");
        }
        if self.kind == FatKind::Fat32 {
            let free = (2..self.clusters + 2).filter(|c| self.link(image, *c) == 0).count() as u32;
            let info = &self.sector(image, 1)[0x1e8..0x1ec];
            let known = u32::from_le_bytes(info.try_into().unwrap());
            assert!(known == free || known == u32::MAX, "{known} free clusters instead of {free}");
        }
    }

    fn check_dir(
        &self,
        image: &[u8],
        path: &str,
        start: u32,
        parent: u32,
        owners: &mut HashMap<u32, String>,
        leftovers: &mut Leftovers,
    ) -> Result<(), String> {
        let mut entries = Vec::new();
        if start == 0 {
            let root = self.sector(image, self.data() - self.root_entries / 16);
            entries.extend_from_slice(&root[..self.root_entries as usize * 32]);
        } else {
            for cluster in self.own(image, path, start, owners)? {
                entries.extend_from_slice(self.cluster(image, cluster));
            }
        }

        let is_root = path.is_empty();
        let mut names = Vec::new();
        let mut parts = Vec::new();
        for (index, entry) in entries.as_chunks::<32>().0.iter().enumerate() {
            if entry[0] == 0 {
                break;
            }
            if entry[0] == 0xe5 {
                leftovers.names += u32::from(!parts.is_empty());
                parts.clear();
                continue;
            }
            if entry[11] == 0x0f {
                parts.push((entry[0], entry[13]));
                continue;
            }
            let name: [u8; 11] = entry[..11].try_into().unwrap();
            let sum = name.iter().fold(0u8, |sum, b| sum.rotate_right(1).wrapping_add(*b));
            let numbers = (1..=parts.len() as u8).rev();
            let is_named = parts.iter().zip(numbers).enumerate().all(|(i, (part, number))| {
                *part == (if i == 0 { number | 0x40 } else { number }, sum)
            });
            let path = format!("{path}/{}", String::from_utf8_lossy(&name));
            leftovers.names += u32::from(!is_named);
            if names.contains(&name) {
                return Err(format!("{path} exists twice"));
            }
            names.push(name);
            parts.clear();

            let half = |at: usize| u32::from(u16::from_le_bytes([entry[at], entry[at + 1]]));
            let cluster = half(20) << 16 | half(26);
            let size = u32::from_le_bytes(entry[28..].try_into().unwrap());
            if !is_root && index < 2 {
                let expected: (&[u8; 11], u32) =
                    [(b".          ", start), (b"..         ", parent)][index];
                if (&name, cluster) != expected {
                    return Err(format!("{path} leads to {cluster}"));
                }
            } else if entry[11] & 0x10 != 0 {
                let own = if is_root { 0 } else { start };
                self.check_dir(image, &path, cluster, own, owners, leftovers)?;
            } else if entry[11] & 0x08 == 0 {
                let chain = match cluster {
                    0 => Vec::new(),
                    _ => self.own(image, &path, cluster, owners)?,
                };
                let count = chain.len() as u32;
                let needed = size.div_ceil(self.sectors_per_cluster * SECTOR as u32);
                leftovers.clusters += count
                    .checked_sub(needed)
                    .ok_or(format!("{path} has {count} of {needed} clusters"))?;
            }
        }
        Ok(())
    }

    fn own(
        &self,
        image: &[u8],
        path: &str,
        start: u32,
        owners: &mut HashMap<u32, String>,
    ) -> Result<Vec<u32>, String> {
        let chain = self.chain(image, start)?;
        for cluster in &chain {
            if let Some(other) = owners.insert(*cluster, path.into()) {
                return Err(format!("{path} and {other} share {cluster}"));
            }
        }
        Ok(chain)
    }
}

/// What an interruption can leave. It takes up space, but does no harm.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Leftovers {
    /// Clusters that nothing needs but that are not free.
    pub clusters: u32,
    /// Parts of long names without a file.
    pub names: u32,
}

/// A write of consecutive sectors.
pub struct Write {
    pub sector: u32,
    pub data: Vec<u8>,
}

pub struct State {
    pub image: Vec<u8>,
    pub writes: Vec<Write>,
    pub reads: usize,
    /// Transfers that succeed before all others fail.
    pub left: Option<usize>,
    /// Sectors that can be used.
    allowed: Range<u32>,
}

/// A device that can be looked at while a volume uses it.
#[derive(Clone)]
pub struct Disk(pub Rc<RefCell<State>>);

impl Disk {
    pub fn new(image: Vec<u8>) -> Self {
        let allowed = 0..(image.len() / SECTOR) as u32;
        Self(Rc::new(RefCell::new(State {
            image,
            writes: Vec::new(),
            reads: 0,
            left: None,
            allowed,
        })))
    }

    pub fn image(&self) -> Vec<u8> {
        self.0.borrow().image.clone()
    }

    /// Writes outside of these sectors are a mistake of the library.
    pub fn restrict(&self, sectors: Range<u32>) {
        self.0.borrow_mut().allowed = sectors;
    }

    pub fn fail_after(&self, transfers: Option<usize>) {
        self.0.borrow_mut().left = transfers;
    }
}

impl State {
    fn count(&mut self) -> Result<(), DeviceError> {
        if let Some(left) = &mut self.left {
            *left = left.checked_sub(1).ok_or(DeviceError)?;
        }
        Ok(())
    }
}

impl BlockDevice for Disk {
    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), DeviceError> {
        let mut state = self.0.borrow_mut();
        state.count()?;
        state.reads += 1;
        assert!(!buffer.is_empty() && buffer.len().is_multiple_of(SECTOR));
        state.image.read(sector, buffer)
    }

    fn write(&mut self, sector: u32, data: &[u8]) -> Result<(), DeviceError> {
        let mut state = self.0.borrow_mut();
        state.count()?;
        let end = sector + (data.len() / SECTOR) as u32;
        assert!(!data.is_empty() && data.len().is_multiple_of(SECTOR));
        assert!(state.allowed.start <= sector && end <= state.allowed.end, "write to {sector}");
        state.writes.push(Write { sector, data: data.into() });
        state.image.write(sector, data)
    }
}

/// The same numbers on every run.
pub struct Random(pub u64);

impl Random {
    pub fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }

    pub fn below(&mut self, end: u32) -> u32 {
        self.next() % end
    }
}
