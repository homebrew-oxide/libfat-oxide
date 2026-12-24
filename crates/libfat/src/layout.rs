// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

//! Where the parts of a volume are, as its boot sector says.

use alloc::vec;
use core::ops::Range;

use crate::partition::{u16_at, u32_at};
use crate::{BlockDevice, Error, Result};

/// Size of a directory entry.
pub(crate) const ENTRY_SIZE: usize = 32;

/// The number of the first cluster.
pub(crate) const FIRST_CLUSTER: u32 = 2;

/// The three versions of the file system, which differ in the size of their table entries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[doc(alias = "FS_TYPE")]
pub enum FatKind {
    Fat12,
    Fat16,
    Fat32,
}

/// Where the root directory is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Root {
    /// A place of its own, with a fixed number of entries.
    Fixed { sector: u32, entries: u32 },
    /// A chain of clusters like all other directories.
    Cluster(u32),
}

/// Places and sizes in sectors of the device. Everything lies within `sectors`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Layout {
    pub kind: FatKind,
    pub sector_size: usize,
    /// The whole volume.
    pub sectors: Range<u32>,
    /// The table that is read.
    pub table: Range<u32>,
    /// Number of copies behind the table that have to stay the same.
    pub copies: u32,
    pub root: Root,
    /// First sector of the first cluster.
    pub data: u32,
    pub sectors_per_cluster: u32,
    pub cluster_count: u32,
    /// The sector with the number of free clusters.
    pub info: Option<u32>,
    pub label: [u8; 11],
}

/// Whether a sector starts a volume and not a partition table or something else.
fn is_boot_sector(sector: &[u8]) -> bool {
    let names_fat = &sector[0x36..0x39] == b"FAT" || &sector[0x52..0x55] == b"FAT";
    let starts_with_jump = matches!(sector[0], 0xeb | 0xe9);
    sector[0x1fe..0x200] == [0x55, 0xaa] && (names_fat || starts_with_jump)
}

impl Layout {
    /// Reads the boot sector at the start of a volume.
    pub fn read(device: &mut impl BlockDevice, start: u32) -> Result<Self> {
        let mut sector = vec![0; device.sector_size()];
        device.read(start, &mut sector)?;
        Self::parse(&sector, start)
    }

    /// Understands a boot sector of a device with sectors of the same size.
    fn parse(boot: &[u8], start: u32) -> Result<Self> {
        if !is_boot_sector(boot) {
            return Err(Error::NoFileSystem);
        }
        Self::places(boot, start).ok_or(Error::NoFileSystem)
    }

    fn places(boot: &[u8], start: u32) -> Option<Self> {
        let sector_size = u32::from(u16_at(boot, 0x0b));
        let device_size = boot.len() as u32;
        if !(512..=4096).contains(&sector_size) || !sector_size.is_power_of_two() {
            return None;
        }
        // The volume can have larger sectors than the device.
        let scale = sector_size / device_size;
        let sectors_per_cluster = u32::from(boot[0x0d]);
        if scale == 0 || !sectors_per_cluster.is_power_of_two() {
            return None;
        }

        let sectors = match u16_at(boot, 0x13) {
            0 => u32_at(boot, 0x20),
            small => small.into(),
        };
        let reserved = u32::from(u16_at(boot, 0x0e));
        let table_count = u32::from(boot[0x10]);
        let small_table = u32::from(u16_at(boot, 0x16));
        let is_fat32 = small_table == 0;
        let table_size = if is_fat32 { u32_at(boot, 0x24) } else { small_table };
        let root_entries = if is_fat32 { 0 } else { u32::from(u16_at(boot, 0x11)) };
        if reserved == 0 || table_count == 0 || table_size == 0 {
            return None;
        }

        // 32 bits cannot overflow after these checks, because all parts end before the volume.
        let root = u64::from(reserved) + u64::from(table_count) * u64::from(table_size);
        let root_size = (root_entries * ENTRY_SIZE as u32).div_ceil(sector_size);
        let data = root + u64::from(root_size);
        let end = u64::from(start) + u64::from(sectors) * u64::from(scale);
        if data >= u64::from(sectors) || end > u64::from(u32::MAX) {
            return None;
        }
        let (root, data) = (root as u32, data as u32);
        let place = |sector: u32| start + sector * scale;

        let cluster_count = (sectors - data) / sectors_per_cluster;
        let (kind, entry_bits, max_count) = match cluster_count {
            _ if is_fat32 => (FatKind::Fat32, 32, 0x0fff_fff5),
            0..4085 => (FatKind::Fat12, 12, 4084),
            _ => (FatKind::Fat16, 16, 65524),
        };
        // Clusters without an entry in the table cannot be used.
        let entries = u64::from(table_size) * u64::from(sector_size) * 8 / entry_bits;
        let entries = u32::try_from(entries).unwrap_or(u32::MAX);
        let cluster_count = cluster_count.min(max_count).min(entries - FIRST_CLUSTER);
        if cluster_count == 0 {
            return None;
        }

        let flags = if is_fat32 { u16_at(boot, 0x28) } else { 0 };
        let has_copies = flags & 0x80 == 0;
        let active = if has_copies { 0 } else { u32::from(flags & 0x0f) };
        if active >= table_count {
            return None;
        }
        let table = place(reserved + active * table_size);

        let root = if is_fat32 {
            let cluster = u32_at(boot, 0x2c) & 0x0fff_ffff;
            if !(FIRST_CLUSTER..FIRST_CLUSTER + cluster_count).contains(&cluster) {
                return None;
            }
            Root::Cluster(cluster)
        } else if root_entries == 0 {
            return None;
        } else {
            Root::Fixed { sector: place(root), entries: root_entries }
        };
        // Sector 0 is the boot sector, so it cannot have the information as well.
        let info = is_fat32.then(|| u32::from(u16_at(boot, 0x30)));
        let info = info.filter(|info| (1..reserved).contains(info));
        // Old volumes have other data in the place of the label.
        let label = if is_fat32 { 0x47 } else { 0x2b };
        let has_label = boot[label - 5] == 0x29;

        Some(Self {
            kind,
            sector_size: device_size as usize,
            sectors: start..end as u32,
            table: table..table + table_size * scale,
            copies: if has_copies { table_count - 1 } else { 0 },
            root,
            data: place(data),
            sectors_per_cluster: sectors_per_cluster * scale,
            cluster_count,
            info: info.map(place),
            label: core::array::from_fn(|i| if has_label { boot[label + i] } else { b' ' }),
        })
    }

    pub fn cluster_size(&self) -> u32 {
        self.sectors_per_cluster * self.sector_size as u32
    }

    /// The numbers of all clusters.
    pub fn clusters(&self) -> Range<u32> {
        FIRST_CLUSTER..FIRST_CLUSTER + self.cluster_count
    }

    /// First sector of a cluster, which has to be one of [`clusters`](Self::clusters).
    pub fn cluster_sector(&self, cluster: u32) -> Result<u32> {
        if !self.clusters().contains(&cluster) {
            return Err(Error::Corrupted);
        }
        Ok(self.data + (cluster - FIRST_CLUSTER) * self.sectors_per_cluster)
    }
}
