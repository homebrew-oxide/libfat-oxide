// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 - 2012 Michael "Chishm" Chisholm, Dave "WinterMute" Murphy

//! FAT volumes on flash cards and on the SD card of the Nintendo DS and DSi.
//!
//! [`mount_all`] gives every card that is there a name: `sd` for the slot of the DSi, and `fat` for
//! a flash card with a DLDI driver. The ARM7 has to call [`calico::blk::init`] as well.

// The ARM7 serves the cards and has too little memory for more.
#![cfg(target_feature = "v5te")]
#![no_std]
#![forbid(unsafe_code)]

use calico::blk::{self, BlkDevice};
use calico::sync::Mutex;
use calico::{nitrorom, system};
pub use libfat;
use libfat::{BlockDevice, DateTime, DeviceError, Error, FileSystem, Lock, MountOptions, Result};

/// 16 pages of 8 sectors, any volume, the clock of the console.
pub const OPTIONS: MountOptions = MountOptions { clock: Some(now), ..MountOptions::DEFAULT };

/// The time, unless the ARM7 does not tell it.
fn now() -> Option<DateTime> {
    let seconds = system::unix_time();
    (seconds != 0).then(|| DateTime::from_unix(seconds.into()))
}

/// A storage device of the console.
pub struct Storage(BlkDevice);

impl Storage {
    /// Prepares a device for transfers.
    pub fn open(device: BlkDevice) -> Result<Self> {
        blk::init();
        blk::init_device(device).map_err(|_| Error::Device)?;
        Ok(Self(device))
    }
}

impl BlockDevice for Storage {
    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), DeviceError> {
        blk::read_sectors(self.0, sector, buffer).map_err(|_| DeviceError)
    }

    fn write(&mut self, sector: u32, data: &[u8]) -> Result<(), DeviceError> {
        blk::write_sectors(self.0, sector, data).map_err(|_| DeviceError)
    }
}

/// Lets the threads of a program share a volume.
pub struct ThreadLock<T>(Mutex<T>);

impl<T> Lock<T> for ThreadLock<T> {
    fn new(value: T) -> Self {
        Self(Mutex::new(value))
    }

    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        f(&mut self.0.lock())
    }
}

/// A volume that threads can share.
pub type Volume = libfat::Volume<Storage, ThreadLock<FileSystem<Storage>>>;

/// Volumes with names that threads can share.
pub type Volumes = libfat::Volumes<Storage, ThreadLock<FileSystem<Storage>>>;

/// Mounts the FAT volumes on all cards that are there.
///
/// Paths without a name start in the directory of the program if its loader tells where that is,
/// and otherwise at the root of the first volume.
#[doc(alias = "fatInit")]
#[doc(alias = "fatInitDefault")]
#[doc(alias = "_FAT_disc_interfaces")]
pub fn mount_all() -> Volumes {
    let mut volumes = Volumes::default();
    for (name, device) in [("sd", BlkDevice::TwlSdCard), ("fat", BlkDevice::Dldi)] {
        // Most consoles only have one of them.
        let _ = Storage::open(device).and_then(|storage| volumes.mount(name, storage, &OPTIONS));
    }
    let mut path = [0; 1024];
    if let Some((directory, _)) = nitrorom::program_path(&mut path).and_then(|p| p.rsplit_once('/'))
    {
        // The program can come from a device without a FAT volume.
        let _ = volumes.set_current_dir(directory);
    }
    volumes
}
