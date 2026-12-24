// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

//! The table that links the clusters of files and directories, and finds free ones.

use alloc::vec;
use alloc::vec::Vec;
use core::ops::{ControlFlow, Range};

use crate::layout::{FIRST_CLUSTER, FatKind};
use crate::partition::u32_at;
use crate::{BlockDevice, Error, FileSystem, Result};

/// The entry of a cluster in the table.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Link {
    Free,
    Next(u32),
    End,
    /// Marked as unusable, or not a cluster of this volume.
    Broken,
}

/// Marks the last cluster of a chain, in as many bits as an entry has.
#[doc(alias = "CLUSTER_EOF")]
const END: u32 = 0x0fff_ffff;

const FREE: u32 = 0;

/// Places in the sector with the number of free clusters.
mod info {
    pub const SIGNATURES: [(usize, [u8; 4]); 3] =
        [(0, *b"RRaA"), (0x1e4, *b"rrAa"), (0x1fc, [0, 0, 0x55, 0xaa])];
    pub const FREE: usize = 0x1e8;
    pub const LAST: usize = 0x1ec;
    pub const UNKNOWN: u32 = u32::MAX;
}

/// What is known about the free clusters.
pub(crate) struct FreeClusters {
    /// Number of free clusters, if it was counted.
    count: Option<u32>,
    /// Where the search for the next one starts.
    next: u32,
    last_allocated: u32,
    /// There is none, so a search is of no use.
    is_full: bool,
    /// The count on the device is old.
    is_changed: bool,
    /// The sector with the count, or nothing if the volume has none.
    info: Vec<u8>,
}

impl FreeClusters {
    pub const UNKNOWN: Self = Self {
        count: None,
        next: FIRST_CLUSTER,
        last_allocated: info::UNKNOWN,
        is_full: false,
        is_changed: false,
        info: Vec::new(),
    };
}

impl<D: BlockDevice> FileSystem<D> {
    /// The byte of the table where the entry of a cluster starts, as a sector and an offset.
    fn entry(&self, cluster: u32) -> (u32, usize) {
        let byte = match self.layout.kind {
            FatKind::Fat12 => cluster + cluster / 2,
            FatKind::Fat16 => cluster * 2,
            FatKind::Fat32 => cluster * 4,
        };
        let size = self.layout.sector_size as u32;
        (self.layout.table.start + byte / size, (byte % size) as usize)
    }

    /// The sectors that the entry of a cluster is in.
    fn entry_sectors(&self, cluster: u32) -> Range<u32> {
        let (sector, offset) = self.entry(cluster);
        let is_split = self.layout.kind == FatKind::Fat12 && offset + 1 == self.layout.sector_size;
        sector..sector + 1 + u32::from(is_split)
    }

    /// The second byte of an entry of 12 bits can be in the next sector.
    fn second_byte(&self, (sector, offset): (u32, usize)) -> (u32, usize) {
        if offset + 1 == self.layout.sector_size { (sector + 1, 0) } else { (sector, offset + 1) }
    }

    #[doc(alias = "_FAT_fat_nextCluster")]
    pub(crate) fn link(&mut self, cluster: u32) -> Result<Link> {
        let clusters = self.layout.clusters();
        if !clusters.contains(&cluster) {
            return Err(Error::Corrupted);
        }
        let (sector, offset) = self.entry(cluster);
        let (value, end) = match self.layout.kind {
            FatKind::Fat12 => {
                let low = self.cache.sector(sector)?[offset];
                let (sector, offset) = self.second_byte((sector, offset));
                let pair = u16::from_le_bytes([low, self.cache.sector(sector)?[offset]]);
                let value = if cluster % 2 == 1 { pair >> 4 } else { pair & 0x0fff };
                (value.into(), 0x0ff8)
            }
            FatKind::Fat16 => {
                let bytes = &self.cache.sector(sector)?[offset..];
                (u16::from_le_bytes([bytes[0], bytes[1]]).into(), 0xfff8)
            }
            // The upper bits belong to nobody and have to stay as they are.
            FatKind::Fat32 => (u32_at(self.cache.sector(sector)?, offset) & END, 0x0fff_fff8),
        };
        Ok(match value {
            FREE => Link::Free,
            next if clusters.contains(&next) => Link::Next(next),
            value if value >= end => Link::End,
            _ => Link::Broken,
        })
    }

    /// The cluster after this one in its chain, or `None` at the end.
    pub(crate) fn next_cluster(&mut self, cluster: u32) -> Result<Option<u32>> {
        match self.link(cluster)? {
            Link::Next(next) => Ok(Some(next)),
            Link::End => Ok(None),
            Link::Free | Link::Broken => Err(Error::Corrupted),
        }
    }

    #[doc(alias = "_FAT_fat_writeFatEntry")]
    fn set_link(&mut self, cluster: u32, value: u32) -> Result {
        if !self.layout.clusters().contains(&cluster) {
            return Err(Error::Corrupted);
        }
        let (sector, offset) = self.entry(cluster);
        match self.layout.kind {
            FatKind::Fat12 => {
                let is_odd = cluster % 2 == 1;
                let bits = if is_odd { value << 4 } else { value & 0x0fff };
                let [low, high, ..] = bits.to_le_bytes();
                let place = &mut self.cache.sector_mut(sector)?[offset];
                *place = if is_odd { *place & 0x0f | low } else { low };
                let (sector, offset) = self.second_byte((sector, offset));
                let place = &mut self.cache.sector_mut(sector)?[offset];
                *place = if is_odd { high } else { *place & 0xf0 | high };
            }
            FatKind::Fat16 => {
                let bytes = &mut self.cache.sector_mut(sector)?[offset..][..2];
                bytes.copy_from_slice(&(value as u16).to_le_bytes());
            }
            FatKind::Fat32 => {
                let bytes = &mut self.cache.sector_mut(sector)?[offset..][..4];
                let reserved = u32_at(bytes, 0) & !END;
                bytes.copy_from_slice(&(value | reserved).to_le_bytes());
            }
        }
        Ok(())
    }

    /// Calls a function with each free cluster until it breaks.
    fn visit_free(
        &mut self,
        clusters: Range<u32>,
        mut visit: impl FnMut(u32) -> ControlFlow<()>,
    ) -> Result {
        let mut cluster = clusters.start;
        while cluster < clusters.end {
            let (sector, offset) = self.entry(cluster);
            let (width, mask) = match self.layout.kind {
                FatKind::Fat12 => {
                    if self.link(cluster)? == Link::Free && visit(cluster).is_break() {
                        return Ok(());
                    }
                    cluster += 1;
                    continue;
                }
                FatKind::Fat16 => (2, 0xff),
                FatKind::Fat32 => (4, 0x0f),
            };
            let entries = self.cache.sector(sector)?[offset..].chunks_exact(width);
            for entry in entries.take((clusters.end - cluster) as usize) {
                let is_free =
                    entry[..width - 1].iter().all(|b| *b == 0) && entry[width - 1] & mask == 0;
                if is_free && visit(cluster).is_break() {
                    return Ok(());
                }
                cluster += 1;
            }
        }
        Ok(())
    }

    fn find_free(&mut self) -> Result<u32> {
        let Range { start, end } = self.layout.clusters();
        let next = self.free.next.clamp(start, end);
        for clusters in [next..end, start..next] {
            let mut found = None;
            if !self.free.is_full {
                self.visit_free(clusters, |cluster| {
                    found = Some(cluster);
                    ControlFlow::Break(())
                })?;
            }
            if let Some(cluster) = found {
                return Ok(cluster);
            }
        }
        self.free.is_full = true;
        self.free.is_changed |= self.free.count != Some(0);
        self.free.count = Some(0);
        Err(Error::NoSpace)
    }

    /// Takes a free cluster and makes it the end of a chain, or a chain of its own.
    ///
    /// The new cluster is marked on the device before the chain goes there. Otherwise an
    /// interruption could leave a chain that continues in a free cluster.
    #[doc(alias = "_FAT_fat_linkFreeCluster")]
    pub(crate) fn allocate(&mut self, last: Option<u32>) -> Result<u32> {
        let cluster = self.take_free()?;
        if let Some(last) = last {
            if self.entry_sectors(last) != self.entry_sectors(cluster) {
                self.cache.flush_sectors(self.entry_sectors(cluster))?;
            }
            self.set_link(last, cluster)?;
        }
        Ok(cluster)
    }

    /// Same as [`allocate`](Self::allocate) with zeros in the cluster, which are on the device
    /// before the chain goes there.
    #[doc(alias = "_FAT_fat_linkFreeClusterCleared")]
    pub(crate) fn allocate_cleared(&mut self, last: Option<u32>) -> Result<u32> {
        let cluster = self.take_free()?;
        let sector = self.layout.cluster_sector(cluster)?;
        self.cache.clear(sector, self.layout.sectors_per_cluster)?;
        if let Some(last) = last {
            self.cache.flush()?;
            self.set_link(last, cluster)?;
        }
        Ok(cluster)
    }

    fn take_free(&mut self) -> Result<u32> {
        let cluster = self.find_free()?;
        self.set_link(cluster, END)?;
        self.free.next = cluster + 1;
        self.free.last_allocated = cluster;
        self.free.count = self.free.count.map(|count| count.saturating_sub(1));
        self.free.is_changed = true;
        Ok(cluster)
    }

    /// Frees a cluster and all that follow. Nothing on the device may lead there.
    ///
    /// A damaged chain is freed up to where the damage is.
    #[doc(alias = "_FAT_fat_clearLinks")]
    pub(crate) fn free_chain(&mut self, start: u32) -> Result {
        let mut next = Some(start);
        while let Some(cluster) = next.filter(|cluster| self.layout.clusters().contains(cluster)) {
            next = match self.link(cluster)? {
                // Also the way out of a chain that leads back into itself.
                Link::Free => break,
                Link::Next(next) => Some(next),
                Link::End | Link::Broken => None,
            };
            self.set_link(cluster, FREE)?;
            self.free.next = self.free.next.min(cluster);
            self.free.count =
                self.free.count.map(|count| (count + 1).min(self.layout.cluster_count));
            self.free.is_full = false;
            self.free.is_changed = true;
        }
        Ok(())
    }

    /// Makes a cluster the last one of its chain and frees the rest.
    #[doc(alias = "_FAT_fat_trimChain")]
    pub(crate) fn cut_chain(&mut self, last: u32) -> Result {
        let rest = self.link(last)?;
        if rest == Link::End {
            return Ok(());
        }
        self.set_link(last, END)?;
        self.cache.flush_sectors(self.entry_sectors(last))?;
        match rest {
            Link::Next(next) => self.free_chain(next),
            _ => Ok(()),
        }
    }

    #[doc(alias = "_FAT_fat_freeClusterCount")]
    pub(crate) fn free_count(&mut self) -> Result<u32> {
        if let Some(count) = self.free.count {
            return Ok(count);
        }
        let mut count = 0;
        self.visit_free(self.layout.clusters(), |_| {
            count += 1;
            ControlFlow::Continue(())
        })?;
        self.free.count = Some(count);
        self.free.is_changed = true;
        Ok(count)
    }

    /// Reads what the device knows about free clusters. This is only a hint, so errors do not
    /// matter.
    #[doc(alias = "_FAT_partition_readFSinfo")]
    #[doc(alias = "_FAT_partition_createFSinfo")]
    pub(crate) fn read_info(&mut self) {
        let Some(sector) = self.layout.info.and_then(|info| self.cache.sector(info).ok()) else {
            return;
        };
        if info::SIGNATURES.iter().any(|(at, bytes)| sector[*at..*at + 4] != *bytes) {
            self.free.info = vec![0; sector.len()];
            for (at, bytes) in info::SIGNATURES {
                self.free.info[at..at + 4].copy_from_slice(&bytes);
            }
            return;
        }
        self.free.info = sector.into();
        let (count, last) = (u32_at(sector, info::FREE), u32_at(sector, info::LAST));
        // Some systems write 0 when they do not know the number.
        self.free.count = (1..=self.layout.cluster_count).contains(&count).then_some(count);
        if self.layout.clusters().contains(&last) {
            (self.free.next, self.free.last_allocated) = (last, last);
        }
    }

    #[doc(alias = "_FAT_partition_writeFSinfo")]
    fn write_info(&mut self) -> Result {
        let count = self.free.count.unwrap_or(info::UNKNOWN);
        if let Some(place) = self.layout.info.filter(|_| !self.free.info.is_empty()) {
            self.free.info[info::FREE..][..4].copy_from_slice(&count.to_le_bytes());
            let last = self.free.last_allocated.to_le_bytes();
            self.free.info[info::LAST..][..4].copy_from_slice(&last);
            self.cache.write_around(place, &self.free.info)?;
        }
        self.free.is_changed = false;
        Ok(())
    }

    /// Writes everything that is in memory to the device.
    pub(crate) fn flush(&mut self) -> Result {
        if self.free.is_changed && !self.is_read_only {
            self.write_info()?;
        }
        self.cache.flush()
    }
}
