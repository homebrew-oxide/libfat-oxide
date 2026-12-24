// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 - 2012 Michael "Chishm" Chisholm, Dave "WinterMute" Murphy

//! FAT12, FAT16 and FAT32 volumes on any block device.
//!
//! ```
//! use libfat::{BlockDevice, MountOptions, OpenOptions, Volume};
//!
//! fn add_score(device: impl BlockDevice) -> libfat::Result {
//!     let volume = Volume::mount(device, &MountOptions::DEFAULT)?;
//!     let mut scores = volume.open("/scores.txt", &OpenOptions::new().append(true).create(true))?;
//!     scores.write_all(b"1200\n")?;
//!     scores.close()?;
//!     volume.unmount()
//! }
//! ```
//!
//! [`Volumes`] gives volumes names, for paths such as `sd:/scores.txt`. [`FileSystem`] is for code
//! that connects a volume to another interface.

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
