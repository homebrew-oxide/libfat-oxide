// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 - 2012 Michael "Chishm" Chisholm, Dave "WinterMute" Murphy

//! FAT volumes on the SD cards and USB disks of the GameCube and Wii.
//!
//! [`mount_all`] gives every card and disk that is there a name. After that the functions of
//! [`ogc::fs`] work with paths such as `sd:/saves/game.sav`.
//!
//! What only FAT has is reachable through [`ogc::fs::with`]:
//!
//! ```no_run
//! # fn main() -> ogc::fs::Result {
//! use libfat_ogc::FatFs;
//!
//! let label = ogc::fs::with("sd", |volume: &mut FatFs| volume.0.label())?;
//! # let _ = label;
//! # Ok(())
//! # }
//! ```

#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

mod device;
mod system;

use alloc::boxed::Box;
use alloc::vec::Vec;

pub use device::{DiscDevice, SdGeckoDevice};
pub use libfat;
use libfat::{BlockDevice, DateTime, MountOptions};
use ogc::exi::Channel;
use ogc::{fs, time};
pub use system::FatFs;

/// 4 pages of 64 sectors, any volume, the clock of the console.
pub const OPTIONS: MountOptions = MountOptions {
    cache_pages: 4,
    sectors_per_page: 64,
    clock: Some(now),
    ..MountOptions::DEFAULT
};

fn now() -> Option<DateTime> {
    Some(DateTime::from_unix(time::unix_time().as_secs()))
}

/// Mounts the FAT volume of a device under a name for [`ogc::fs`].
#[doc(alias = "fatMount")]
#[doc(alias = "fatMountSimple")]
pub fn mount<D>(name: &str, device: D, options: &MountOptions) -> fs::Result
where
    D: BlockDevice + Send + 'static,
{
    let device: Box<dyn BlockDevice + Send> = Box::new(device);
    fs::mount(name, FatFs(libfat::FileSystem::mount(device, options).map_err(system::convert)?))
}

/// Writes everything to the device and removes its name. Files that are still open keep the
/// volume in memory.
#[doc(alias = "fatUnmount")]
pub fn unmount(name: &str) -> fs::Result {
    let result = fs::with(name, |volume: &mut FatFs| volume.0.sync_all())?;
    fs::unmount(name)?;
    result.map_err(system::convert)
}

/// Mounts the FAT volumes on all devices that are ready, and returns their names.
///
/// `carda` and `cardb` are SD cards in the slots for memory cards. `sd` is the card in serial
/// port 2 of the GameCube or in the slot of the Wii, and `usb` a disk at the Wii. A disk needs some
/// time after the console starts. Devices that have a volume already are left alone.
#[doc(alias = "fatInit")]
#[doc(alias = "fatInitDefault")]
#[doc(alias = "_FAT_disc_interfaces")]
pub fn mount_all() -> Vec<&'static str> {
    let mut mounted = Vec::new();
    let mut add = |name, result: fs::Result| {
        if result.is_ok() {
            mounted.push(name);
        }
    };
    #[cfg(feature = "wii")]
    {
        let slot = ogc_sd::SdSlot::open().map_err(|_| fs::Error::NoDevice);
        add("sd", slot.and_then(|slot| mount("sd", DiscDevice(slot), &OPTIONS)));
        let disk = ogc::usb_storage::UsbStorage::open().map_err(|_| fs::Error::NoDevice);
        add("usb", disk.and_then(|disk| mount("usb", DiscDevice(disk), &OPTIONS)));
    }
    let slots = [("sd", Channel::Two), ("carda", Channel::Zero), ("cardb", Channel::One)];
    for (name, channel) in slots {
        if cfg!(feature = "wii") && channel == Channel::Two {
            continue;
        }
        let card = SdGeckoDevice::open(channel).map_err(|_| fs::Error::NoDevice);
        add(name, card.and_then(|card| mount(name, card, &OPTIONS)));
    }
    mounted
}
