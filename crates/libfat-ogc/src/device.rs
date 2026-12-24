// SPDX-License-Identifier: BSD-3-Clause

use libfat::{BlockDevice, DeviceError};
use ogc::disc::{Disc, Features};
use ogc::exi::Channel;
use ogc_sd::{Cid, SdGecko};

/// Any storage device of the console.
pub struct DiscDevice<D>(pub D);

impl<D: Disc> BlockDevice for DiscDevice<D> {
    fn sector_size(&self) -> usize {
        self.0.sector_size()
    }

    fn is_writable(&self) -> bool {
        self.0.features().contains(Features::WRITE)
    }

    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), DeviceError> {
        self.0.read_sectors(sector, buffer).map_err(|_| DeviceError)
    }

    fn write(&mut self, sector: u32, data: &[u8]) -> Result<(), DeviceError> {
        self.0.write_sectors(sector, data).map_err(|_| DeviceError)
    }
}

/// An SD card in an adapter for the memory card slots or serial port 2.
///
/// The driver starts a new card by itself. What belongs to the old card must never go there, so
/// all transfers fail after the card was replaced.
pub struct SdGeckoDevice {
    card: SdGecko,
    id: Cid,
}

impl SdGeckoDevice {
    /// Starts the card in a memory card slot, or with [`Channel::Two`] the one in serial port 2.
    pub fn open(channel: Channel) -> Result<Self, ogc_sd::Error> {
        let mut card = SdGecko::open(channel)?;
        let id = card.cid()?;
        Ok(Self { card, id })
    }

    fn check(&mut self) -> Result<(), DeviceError> {
        if self.card.cid() == Ok(self.id) { Ok(()) } else { Err(DeviceError) }
    }
}

impl BlockDevice for SdGeckoDevice {
    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), DeviceError> {
        self.check()?;
        self.card.read_sectors(sector, buffer).map_err(|_| DeviceError)
    }

    fn write(&mut self, sector: u32, data: &[u8]) -> Result<(), DeviceError> {
        self.check()?;
        self.card.write_sectors(sector, data).map_err(|_| DeviceError)
    }
}
