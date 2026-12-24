// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

//! Finds the volumes on a device.

use alloc::vec;
use alloc::vec::Vec;

use crate::layout::Layout;
use crate::{BlockDevice, Error, Result};

const TABLE: usize = 0x1be;
const ENTRY: usize = 16;

/// Extended partitions form a list, which can be damaged and never end.
const MAX_LOGICAL: usize = 64;

/// A part of a device, as the partition table lists it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Partition {
    /// First sector, for [`MountOptions::start_sector`](crate::MountOptions::start_sector).
    pub start: u32,
    /// Number of sectors.
    pub sectors: u32,
    /// The type code. Codes of FAT volumes are 0x01, 0x04, 0x06, 0x0b, 0x0c and 0x0e.
    pub kind: u8,
    /// Whether the partition is marked for starting a computer.
    pub is_active: bool,
}

pub(crate) fn u16_at(bytes: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

pub(crate) fn u32_at(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([0, 1, 2, 3].map(|i| bytes[offset + i]))
}

/// Entries of the table in a sector whose places count from `base`.
fn entries(sector: &[u8], base: u32) -> impl Iterator<Item = Partition> {
    let table =
        if sector[0x1fe..0x200] == [0x55, 0xaa] { &sector[TABLE..TABLE + 4 * ENTRY] } else { &[] };
    table.as_chunks::<ENTRY>().0.iter().filter_map(move |entry| {
        let start = base.checked_add(u32_at(entry, 8))?;
        (entry[4] != 0).then(|| Partition {
            start,
            sectors: u32_at(entry, 12),
            kind: entry[4],
            is_active: entry[0] & 0x80 != 0,
        })
    })
}

fn is_extended(partition: &Partition) -> bool {
    matches!(partition.kind, 0x05 | 0x0f | 0x85)
}

/// Lists the partitions of a device with a partition table (MBR), logical ones after the entry
/// that contains them.
pub fn partitions(device: &mut impl BlockDevice) -> Result<Vec<Partition>> {
    let mut sector = vec![0; device.sector_size()];
    device.read(0, &mut sector)?;
    let mut found = Vec::new();
    for primary in entries(&sector.clone(), 0) {
        if !is_extended(&primary) {
            found.push(primary);
            continue;
        }
        let mut table = primary.start;
        for _ in 0..MAX_LOGICAL {
            // What was found so far is still of use.
            if device.read(table, &mut sector).is_err() {
                break;
            }
            // Places of partitions count from their own table, the next table from the first one.
            found.extend(entries(&sector, table).filter(|p| !is_extended(p)).take(1));
            match entries(&sector, primary.start).find(is_extended) {
                Some(next) => table = next.start,
                None => break,
            }
        }
    }
    Ok(found)
}

/// Finds the first FAT volume, which can fill the whole device.
#[doc(alias = "FindFirstValidPartition")]
pub(crate) fn find_volume(device: &mut impl BlockDevice) -> Result<Layout> {
    match Layout::read(device, 0) {
        Err(Error::NoFileSystem) => {}
        result => return result,
    }
    let mut result = Err(Error::NoFileSystem);
    for partition in partitions(device)? {
        match Layout::read(device, partition.start) {
            Err(Error::NoFileSystem) => {}
            Ok(layout) => return Ok(layout),
            // Others may still be good.
            Err(error) => result = Err(error),
        }
    }
    result
}
