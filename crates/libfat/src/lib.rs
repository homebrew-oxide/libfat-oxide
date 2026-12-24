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
mod error;
mod layout;
mod name;
mod partition;
mod time;

pub use device::{BlockDevice, DeviceError};
pub use error::{Error, Result};
pub use layout::FatKind;
pub use partition::{Partition, partitions};
pub use time::DateTime;
