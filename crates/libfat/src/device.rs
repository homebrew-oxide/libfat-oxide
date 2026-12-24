// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

use alloc::boxed::Box;
use alloc::vec;
use alloc::vec::Vec;
use core::fmt;

use crate::{Error, Result};

/// A block device could not read or write.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeviceError;

impl fmt::Display for DeviceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("the device failed")
    }
}

impl core::error::Error for DeviceError {}

/// A card, disk or image that is read and written in whole sectors.
///
/// It has to be ready for transfers. Buffers are a whole number of sectors long. Large ones are
/// aligned to 32 bytes.
#[doc(alias = "DISC_INTERFACE")]
pub trait BlockDevice {
    /// Bytes per sector, a power of two from 512 to 4096.
    fn sector_size(&self) -> usize {
        512
    }

    /// Whether sectors can be written. Volumes on other devices are read-only.
    #[doc(alias = "FEATURE_MEDIUM_CANWRITE")]
    fn is_writable(&self) -> bool {
        true
    }

    /// Reads consecutive sectors.
    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), DeviceError>;

    /// Writes consecutive sectors. When this returns, the device has them.
    fn write(&mut self, sector: u32, data: &[u8]) -> Result<(), DeviceError>;
}

/// Reads one sector.
pub(crate) fn read_sector(device: &mut impl BlockDevice, sector: u32) -> Result<Vec<u8>> {
    let size = device.sector_size();
    if !(512..=4096).contains(&size) || !size.is_power_of_two() {
        return Err(Error::Device);
    }
    let mut data = vec![0; size];
    device.read(sector, &mut data)?;
    Ok(data)
}

macro_rules! forward {
    ($($generics:tt)*) => {
        $($generics)* {
            fn sector_size(&self) -> usize {
                (**self).sector_size()
            }

            fn is_writable(&self) -> bool {
                (**self).is_writable()
            }

            fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), DeviceError> {
                (**self).read(sector, buffer)
            }

            fn write(&mut self, sector: u32, data: &[u8]) -> Result<(), DeviceError> {
                (**self).write(sector, data)
            }
        }
    };
}

forward!(impl<D: BlockDevice + ?Sized> BlockDevice for &mut D);
forward!(impl<D: BlockDevice + ?Sized> BlockDevice for Box<D>);

/// An image in memory with sectors of 512 bytes.
impl BlockDevice for Vec<u8> {
    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), DeviceError> {
        let start = sector as usize * 512;
        let data = self.get(start..start + buffer.len()).ok_or(DeviceError)?;
        buffer.copy_from_slice(data);
        Ok(())
    }

    fn write(&mut self, sector: u32, data: &[u8]) -> Result<(), DeviceError> {
        let start = sector as usize * 512;
        let place = self.get_mut(start..start + data.len()).ok_or(DeviceError)?;
        place.copy_from_slice(data);
        Ok(())
    }
}
