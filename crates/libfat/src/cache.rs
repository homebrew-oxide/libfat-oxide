// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

//! Keeps sectors in memory and reads whole pages of them ahead.
//!
//! The page that was not used for the longest time makes room for others. Only sectors that
//! changed are written, so an interrupted write cannot damage their neighbors.

use alloc::vec::Vec;
use core::ops::Range;

use crate::layout::Layout;
use crate::{BlockDevice, Error, Result};

/// Alignment of buffers that devices with direct memory access like.
const ALIGN: usize = 32;

/// Sectors of a page that changed are bits of a number.
const MAX_SECTORS_PER_PAGE: u32 = u64::BITS;

#[doc(alias = "CACHE_ENTRY")]
struct Page {
    memory: Vec<u8>,
    /// Where the aligned part of the memory starts.
    align: usize,
    /// The sectors in the page, or nothing.
    sectors: Range<u32>,
    dirty: u64,
    last_use: u64,
}

impl Page {
    fn bytes(&mut self) -> &mut [u8] {
        &mut self.memory[self.align..]
    }
}

pub(crate) struct Cache<D> {
    device: D,
    sector_size: usize,
    /// Nothing outside of these is ever read or written.
    volume: Range<u32>,
    table: Range<u32>,
    table_copies: u32,
    sectors_per_page: u32,
    pages: Vec<Page>,
    uses: u64,
}

impl<D: BlockDevice> Cache<D> {
    #[doc(alias = "_FAT_cache_constructor")]
    pub fn new(device: D, layout: &Layout, pages: usize, sectors_per_page: u32) -> Result<Self> {
        let sectors_per_page = sectors_per_page.clamp(1, MAX_SECTORS_PER_PAGE);
        let len = sectors_per_page as usize * layout.sector_size + ALIGN;
        let mut cache = Self {
            device,
            sector_size: layout.sector_size,
            volume: layout.sectors.clone(),
            table: layout.table.clone(),
            table_copies: layout.copies,
            sectors_per_page,
            pages: Vec::new(),
            uses: 0,
        };
        for _ in 0..pages.max(2) {
            let mut memory = Vec::new();
            memory.try_reserve_exact(len).map_err(|_| Error::NoMemory)?;
            memory.resize(len, 0);
            cache.pages.push(Page {
                align: memory.as_ptr().align_offset(ALIGN).min(ALIGN),
                memory,
                sectors: 0..0,
                dirty: 0,
                last_use: 0,
            });
        }
        Ok(cache)
    }

    pub fn device(&self) -> &D {
        &self.device
    }

    fn page_with(&self, sector: u32) -> Option<usize> {
        self.pages.iter().position(|page| page.sectors.contains(&sector))
    }

    /// The sectors that share a page with this one.
    fn neighbors(&self, sector: u32) -> Range<u32> {
        let first = sector - sector % self.sectors_per_page;
        let end = first.saturating_add(self.sectors_per_page);
        first.max(self.volume.start)..end.min(self.volume.end)
    }

    fn check(&self, sector: u32, count: usize) -> Result {
        let end = u32::try_from(count).ok().and_then(|count| sector.checked_add(count));
        match end {
            Some(end) if sector >= self.volume.start && end <= self.volume.end => Ok(()),
            _ => Err(Error::Corrupted),
        }
    }

    /// Finds the page for a sector, or makes one. The content is only read if it is needed.
    #[doc(alias = "_FAT_cache_getPage")]
    fn page(&mut self, sector: u32, is_read: bool) -> Result<&mut Page> {
        self.check(sector, 1)?;
        self.uses += 1;
        let index = match self.page_with(sector) {
            Some(index) => index,
            None => self.replace_page(sector, is_read)?,
        };
        let page = &mut self.pages[index];
        page.last_use = self.uses;
        Ok(page)
    }

    fn replace_page(&mut self, sector: u32, is_read: bool) -> Result<usize> {
        let pages = self.pages.iter().enumerate();
        // There are at least two pages.
        let index = pages.min_by_key(|(_, page)| page.last_use).map_or(0, |(index, _)| index);
        self.write_page(index)?;

        let sectors = self.neighbors(sector);
        let page = &mut self.pages[index];
        page.sectors = 0..0;
        page.last_use = 0;
        if is_read {
            let len = sectors.len() * self.sector_size;
            self.device.read(sectors.start, &mut page.bytes()[..len])?;
        }
        page.sectors = sectors;
        Ok(index)
    }

    /// Writes the sectors of a page that changed. What could not be written stays marked.
    fn write_page(&mut self, index: usize) -> Result {
        let page = &mut self.pages[index];
        while page.dirty != 0 {
            let skipped = page.dirty.trailing_zeros();
            let count = (page.dirty >> skipped).trailing_ones();
            let first = page.sectors.start + skipped;
            let start = skipped as usize * self.sector_size;
            let data = &page.memory[page.align + start..][..count as usize * self.sector_size];
            self.device.write(first, data)?;

            let in_table = first.max(self.table.start)..(first + count).min(self.table.end);
            if !in_table.is_empty() {
                let data = &data[(in_table.start - first) as usize * self.sector_size..];
                let data = &data[..in_table.len() * self.sector_size];
                for copy in 1..=self.table_copies {
                    let distance = copy * self.table.len() as u32;
                    self.device.write(in_table.start + distance, data)?;
                }
            }
            page.dirty &= !(u64::MAX >> (u64::BITS - count) << skipped);
        }
        Ok(())
    }

    /// Writes everything that changed, in the order of the sectors.
    #[doc(alias = "_FAT_cache_flush")]
    pub fn flush(&mut self) -> Result {
        self.pages.sort_unstable_by_key(|page| page.sectors.start);
        (0..self.pages.len()).try_for_each(|index| self.write_page(index))
    }

    /// Writes what changed in the pages with these sectors.
    pub fn flush_sectors(&mut self, sectors: Range<u32>) -> Result {
        for index in 0..self.pages.len() {
            let page = &self.pages[index].sectors;
            if page.start < sectors.end && sectors.start < page.end {
                self.write_page(index)?;
            }
        }
        Ok(())
    }

    /// The content of a sector.
    #[doc(alias = "_FAT_cache_readPartialSector")]
    pub fn sector(&mut self, sector: u32) -> Result<&[u8]> {
        let size = self.sector_size;
        let page = self.page(sector, true)?;
        let start = (sector - page.sectors.start) as usize * size;
        Ok(&page.bytes()[start..start + size])
    }

    /// The content of a sector that is going to change.
    #[doc(alias = "_FAT_cache_writePartialSector")]
    pub fn sector_mut(&mut self, sector: u32) -> Result<&mut [u8]> {
        let size = self.sector_size;
        let page = self.page(sector, true)?;
        let index = sector - page.sectors.start;
        page.dirty |= 1 << index;
        let start = index as usize * size;
        Ok(&mut page.bytes()[start..start + size])
    }

    /// Number of sectors at the start of a transfer that can skip the cache. These are whole pages
    /// that are not in it.
    fn uncached(&self, sector: u32, buffer: &[u8]) -> u32 {
        if !buffer.as_ptr().addr().is_multiple_of(ALIGN) {
            return 0;
        }
        let end = sector + (buffer.len() / self.sector_size) as u32;
        let mut next = sector;
        while next < end {
            let page = self.neighbors(next);
            if page.start != next || page.end > end || self.page_with(next).is_some() {
                break;
            }
            next = page.end;
        }
        next - sector
    }

    /// Reads whole sectors.
    #[doc(alias = "_FAT_cache_readSectors")]
    pub fn read(&mut self, mut sector: u32, mut buffer: &mut [u8]) -> Result {
        let size = self.sector_size;
        self.check(sector, buffer.len() / size)?;
        while !buffer.is_empty() {
            let direct = self.uncached(sector, buffer);
            let count = if direct > 0 {
                self.device.read(sector, &mut buffer[..direct as usize * size])?;
                direct
            } else {
                let page = self.page(sector, true)?;
                let start = (sector - page.sectors.start) as usize * size;
                let len = buffer.len().min(page.sectors.len() * size - start);
                buffer[..len].copy_from_slice(&page.bytes()[start..start + len]);
                (len / size) as u32
            };
            buffer = &mut buffer[count as usize * size..];
            sector += count;
        }
        Ok(())
    }

    /// Writes whole sectors.
    #[doc(alias = "_FAT_cache_writeSectors")]
    pub fn write(&mut self, mut sector: u32, mut data: &[u8]) -> Result {
        let size = self.sector_size;
        self.check(sector, data.len() / size)?;
        while !data.is_empty() {
            let direct = self.uncached(sector, data);
            let count = if direct > 0 {
                self.device.write(sector, &data[..direct as usize * size])?;
                direct
            } else {
                let count = (data.len() / size) as u32;
                let place = self.overwrite(sector, count)?;
                let len = place.len();
                place.copy_from_slice(&data[..len]);
                (len / size) as u32
            };
            data = &data[count as usize * size..];
            sector += count;
        }
        Ok(())
    }

    /// Writes one sector at once and leaves the pages alone. It must not be read later.
    pub fn write_around(&mut self, sector: u32, data: &[u8]) -> Result {
        self.check(sector, 1)?;
        Ok(self.device.write(sector, data)?)
    }

    /// Fills whole sectors with zeros.
    pub fn clear(&mut self, mut sector: u32, mut count: u32) -> Result {
        self.check(sector, count as usize)?;
        while count > 0 {
            let place = self.overwrite(sector, count)?;
            place.fill(0);
            let cleared = (place.len() / self.sector_size) as u32;
            sector += cleared;
            count -= cleared;
        }
        Ok(())
    }

    /// Memory for new content of as many of the sectors as are in one page.
    fn overwrite(&mut self, sector: u32, count: u32) -> Result<&mut [u8]> {
        let size = self.sector_size;
        let neighbors = self.neighbors(sector);
        let end = neighbors.end.min(sector + count);
        // Sectors around the new content have to be read, because they share the page.
        let page = self.page(sector, neighbors != (sector..end))?;
        let index = sector - page.sectors.start;
        let count = end - sector;
        page.dirty |= u64::MAX >> (u64::BITS - count) << index;
        let start = index as usize * size;
        Ok(&mut page.bytes()[start..start + count as usize * size])
    }
}
