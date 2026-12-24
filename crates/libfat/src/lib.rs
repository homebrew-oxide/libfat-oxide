// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 - 2012 Michael "Chishm" Chisholm, Dave "WinterMute" Murphy

//! FAT12, FAT16 and FAT32 volumes on any block device.

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

#[cfg(test)]
extern crate std;

mod cache;
mod device;
mod directory;
mod error;
mod files;
mod layout;
mod name;
mod partition;
mod system;
mod table;
mod time;
mod volume;
mod volumes;

pub use device::{BlockDevice, DeviceError};
pub use directory::{Attributes, DirEntry, Metadata};
pub use error::{Error, Result};
pub use files::{FileHandle, OpenOptions};
pub use layout::FatKind;
pub use partition::{Partition, partitions};
pub use system::{DirHandle, FileSystem, MountOptions, Space};
pub use time::DateTime;
pub use volume::{Directory, File, Lock, SeekFrom, Volume};
pub use volumes::Volumes;
