// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

//! Entries of directories: finding, adding and removing them.

use alloc::string::{String, ToString};
use alloc::vec::Vec;

use crate::layout::{ENTRY_SIZE, Root};
use crate::name::{
    self, FoundName, MAX_LONG_ENTRIES, MAX_TAIL, NewName, ShortName, UNITS_PER_ENTRY,
};
use crate::partition::{u16_at, u32_at};
use crate::{BlockDevice, DateTime, Error, FatKind, FileSystem, Result};

/// First byte of an entry that ends the directory.
const LAST: u8 = 0x00;

/// First byte of an entry that was removed.
const REMOVED: u8 = 0xe5;

/// Other systems cannot read directories with more entries.
const MAX_ENTRIES: u32 = 65536;

/// Stands for the root directory of FAT12 and FAT16, which has no cluster.
pub(crate) const FIXED_ROOT: u32 = 0;

/// Places in an entry.
mod field {
    pub const ATTRIBUTES: usize = 0x0b;
    pub const CASE: usize = 0x0c;
    pub const CREATED_MS: usize = 0x0d;
    pub const CREATED_TIME: usize = 0x0e;
    pub const CREATED_DATE: usize = 0x10;
    pub const ACCESSED_DATE: usize = 0x12;
    pub const CLUSTER_HIGH: usize = 0x14;
    pub const MODIFIED_TIME: usize = 0x16;
    pub const MODIFIED_DATE: usize = 0x18;
    pub const CLUSTER_LOW: usize = 0x1a;
    pub const SIZE: usize = 0x1c;

    /// Checksum of the short name in an entry of a long name.
    pub const CHECKSUM: usize = 0x0d;
    /// Characters in an entry of a long name.
    pub const UNITS: [usize; 13] =
        [0x01, 0x03, 0x05, 0x07, 0x09, 0x0e, 0x10, 0x12, 0x14, 0x16, 0x18, 0x1c, 0x1e];
    /// Mark in the number of the last entry of a long name.
    pub const LAST_PART: u8 = 0x40;
}

bitflags::bitflags! {
    /// Attributes of a file or directory.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct Attributes: u8 {
        #[doc(alias = "ATTR_READONLY")]
        const READ_ONLY = 0x01;
        #[doc(alias = "ATTR_HIDDEN")]
        const HIDDEN = 0x02;
        #[doc(alias = "ATTR_SYSTEM")]
        const SYSTEM = 0x04;
        /// The entry holds the name of the volume.
        #[doc(alias = "ATTR_VOLUME")]
        const VOLUME = 0x08;
        #[doc(alias = "ATTR_DIRECTORY")]
        const DIRECTORY = 0x10;
        /// The file changed after the last backup.
        #[doc(alias = "ATTR_ARCHIVE")]
        const ARCHIVE = 0x20;
    }
}

/// The attributes of entries that hold a part of a long name.
const LONG_NAME: Attributes = Attributes::READ_ONLY
    .union(Attributes::HIDDEN)
    .union(Attributes::SYSTEM)
    .union(Attributes::VOLUME);

/// What is known about a file or directory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Metadata {
    pub attributes: Attributes,
    /// Size in bytes. Zero for directories.
    pub size: u32,
    /// The first cluster, which no other file has. Zero for empty files.
    pub first_cluster: u32,
    pub created: Option<DateTime>,
    pub modified: Option<DateTime>,
    /// Only has a date.
    pub accessed: Option<DateTime>,
}

impl Metadata {
    pub const fn is_dir(&self) -> bool {
        self.attributes.contains(Attributes::DIRECTORY)
    }

    pub const fn is_file(&self) -> bool {
        !self.is_dir()
    }
}

/// A file or directory in a directory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DirEntry {
    pub name: String,
    pub metadata: Metadata,
}

/// An entry as it is on the device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RawEntry(pub [u8; ENTRY_SIZE]);

impl RawEntry {
    /// An entry without name, content and dates.
    pub fn new(attributes: Attributes) -> Self {
        let mut raw = Self([0; ENTRY_SIZE]);
        raw.set_attributes(attributes);
        raw
    }

    fn name(&self) -> ShortName {
        ShortName(core::array::from_fn(|i| self.0[i]))
    }

    /// Changes the short name, which is all in capital letters.
    pub fn set_name(&mut self, name: ShortName) {
        self.0[..11].copy_from_slice(&name.0);
        self.0[field::CASE] = 0;
    }

    /// Whether this is the entry of a directory for itself or its parent.
    pub fn is_dot(&self) -> bool {
        [ShortName::DOT, ShortName::DOT_DOT].contains(&self.name())
    }

    pub fn attributes(&self) -> Attributes {
        Attributes::from_bits_retain(self.0[field::ATTRIBUTES])
    }

    pub fn set_attributes(&mut self, attributes: Attributes) {
        self.0[field::ATTRIBUTES] = attributes.bits();
    }

    pub fn is_dir(&self) -> bool {
        self.attributes().contains(Attributes::DIRECTORY)
    }

    pub fn size(&self) -> u32 {
        u32_at(&self.0, field::SIZE)
    }

    /// The first cluster. Only FAT32 defines the upper half.
    #[doc(alias = "_FAT_directory_entryGetCluster")]
    pub fn cluster(&self, kind: FatKind) -> u32 {
        let high = if kind == FatKind::Fat32 { u16_at(&self.0, field::CLUSTER_HIGH) } else { 0 };
        u32::from(high) << 16 | u32::from(u16_at(&self.0, field::CLUSTER_LOW))
    }

    pub fn set_content(&mut self, cluster: u32, size: u32) {
        let [a, b, c, d] = cluster.to_le_bytes();
        self.0[field::CLUSTER_LOW..][..2].copy_from_slice(&[a, b]);
        self.0[field::CLUSTER_HIGH..][..2].copy_from_slice(&[c, d]);
        self.0[field::SIZE..][..4].copy_from_slice(&size.to_le_bytes());
    }

    fn set_u16(&mut self, at: usize, value: u16) {
        self.0[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }

    pub fn set_created(&mut self, time: Option<DateTime>) {
        let (date, time) = time.map_or((0, 0), DateTime::pack);
        self.set_u16(field::CREATED_DATE, date);
        self.set_u16(field::CREATED_TIME, time);
        self.0[field::CREATED_MS] = 0;
    }

    pub fn set_modified(&mut self, time: Option<DateTime>) {
        let (date, time) = time.map_or((0, 0), DateTime::pack);
        self.set_u16(field::MODIFIED_DATE, date);
        self.set_u16(field::MODIFIED_TIME, time);
        self.set_u16(field::ACCESSED_DATE, date);
    }

    #[doc(alias = "_FAT_directory_entryStat")]
    pub fn metadata(&self, kind: FatKind) -> Metadata {
        let time = |date, time| DateTime::unpack(u16_at(&self.0, date), time);
        Metadata {
            attributes: self.attributes(),
            size: if self.is_dir() { 0 } else { self.size() },
            first_cluster: self.cluster(kind),
            created: time(field::CREATED_DATE, u16_at(&self.0, field::CREATED_TIME)),
            modified: time(field::MODIFIED_DATE, u16_at(&self.0, field::MODIFIED_TIME)),
            accessed: time(field::ACCESSED_DATE, 0),
        }
    }
}

/// Where an entry is: its index in a cluster, or in the [`FIXED_ROOT`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    cluster: u32,
    index: u32,
}

/// A file or directory that was found.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Entry {
    pub raw: RawEntry,
    /// Start of the long name, or the same as `place`.
    first: Place,
    pub place: Place,
}

/// What a path leads to.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Target {
    Root,
    Entry(Entry),
}

impl Target {
    /// The entry of something that can be moved or removed.
    pub fn into_entry(self) -> Result<Entry> {
        match self {
            Self::Entry(entry) if !entry.raw.is_dot() => Ok(entry),
            _ => Err(Error::InvalidInput),
        }
    }
}

/// Goes through a directory.
pub(crate) struct Scan {
    next: Option<Place>,
    /// Entries that are left before the directory must be damaged.
    left: u32,
    /// The name of the entry that was found last.
    pub name: FoundName,
}

impl Scan {
    pub fn new(directory: u32) -> Self {
        Self {
            next: Some(Place { cluster: directory, index: 0 }),
            left: MAX_ENTRIES,
            name: FoundName::new(),
        }
    }
}

/// A part of a long name that was read, and what has to come next.
struct LongName {
    first: Place,
    parts: u8,
    left: u8,
    checksum: u8,
}

impl<D: BlockDevice> FileSystem<D> {
    pub(crate) fn root(&self) -> u32 {
        match self.layout.root {
            Root::Fixed { .. } => FIXED_ROOT,
            Root::Cluster(cluster) => cluster,
        }
    }

    fn locate(&self, place: Place) -> Result<(u32, usize)> {
        let per_sector = (self.layout.sector_size / ENTRY_SIZE) as u32;
        let first = match self.layout.root {
            Root::Fixed { sector, .. } if place.cluster == FIXED_ROOT => sector,
            _ => self.layout.cluster_sector(place.cluster)?,
        };
        Ok((first + place.index / per_sector, (place.index % per_sector) as usize * ENTRY_SIZE))
    }

    pub(crate) fn read_entry(&mut self, place: Place) -> Result<RawEntry> {
        let (sector, offset) = self.locate(place)?;
        let sector = self.cache.sector(sector)?;
        Ok(RawEntry(core::array::from_fn(|i| sector[offset + i])))
    }

    fn write_entry(&mut self, place: Place, raw: &RawEntry) -> Result {
        let (sector, offset) = self.locate(place)?;
        self.cache.sector_mut(sector)?[offset..][..ENTRY_SIZE].copy_from_slice(&raw.0);
        Ok(())
    }

    /// Changes an entry and leaves the fields alone that the function does not touch.
    pub(crate) fn change_entry(
        &mut self,
        place: Place,
        change: impl FnOnce(&mut RawEntry),
    ) -> Result {
        let mut raw = self.read_entry(place)?;
        change(&mut raw);
        self.write_entry(place, &raw)
    }

    /// The place after this one, or `None` at the end of the directory.
    #[doc(alias = "_FAT_directory_incrementDirEntryPosition")]
    fn next_place(&mut self, Place { cluster, index }: Place) -> Result<Option<Place>> {
        let next = Place { cluster, index: index + 1 };
        let count = match self.layout.root {
            Root::Fixed { entries, .. } if cluster == FIXED_ROOT => entries,
            _ => self.layout.cluster_size() / ENTRY_SIZE as u32,
        };
        if next.index < count {
            return Ok(Some(next));
        }
        if cluster == FIXED_ROOT {
            return Ok(None);
        }
        Ok(self.next_cluster(cluster)?.map(|cluster| Place { cluster, index: 0 }))
    }

    /// Reads the next entry, whatever it is.
    fn next_raw(&mut self, scan: &mut Scan) -> Result<Option<(Place, RawEntry)>> {
        let Some(place) = scan.next else {
            return Ok(None);
        };
        // Damaged directories can lead back into themselves.
        scan.left = scan.left.checked_sub(1).ok_or(Error::Corrupted)?;
        let raw = self.read_entry(place)?;
        scan.next = self.next_place(place)?;
        Ok(Some((place, raw)))
    }

    /// Finds the next file or directory, including the entries for the directory itself and its
    /// parent. Its name is in `scan`.
    #[doc(alias = "_FAT_directory_getNextEntry")]
    pub(crate) fn next_entry(&mut self, scan: &mut Scan) -> Result<Option<Entry>> {
        let mut long: Option<LongName> = None;
        while let Some((place, raw)) = self.next_raw(scan)? {
            let start = raw.0[0];
            if start == LAST {
                scan.next = None;
                break;
            }
            if start == REMOVED {
                long = None;
            } else if raw.attributes() & Attributes::all() == LONG_NAME {
                long = continue_name(long, place, &raw);
                if let Some(long) = &long {
                    let units = field::UNITS.map(|at| u16_at(&raw.0, at));
                    scan.name.set_part(long.left.into(), units);
                }
            } else if raw.attributes().contains(Attributes::VOLUME)
                || (start <= b' ' && start != 0x05)
            {
                long = None;
            } else {
                let name = raw.name();
                let long = long.filter(|long| long.left == 0 && long.checksum == name.checksum());
                let parts = long.as_ref().map_or(0, |long| long.parts.into());
                scan.name.finish(parts, name, raw.0[field::CASE]);
                let first = long.map_or(place, |long| long.first);
                return Ok(Some(Entry { raw, first, place }));
            }
        }
        Ok(None)
    }

    fn find(&mut self, directory: u32, name: &str) -> Result<Option<Entry>> {
        let mut scan = Scan::new(directory);
        while let Some(entry) = self.next_entry(&mut scan)? {
            if scan.name.matches(name) {
                return Ok(Some(entry));
            }
        }
        Ok(None)
    }

    /// The first cluster of what a path leads to, which has to be a directory.
    pub(crate) fn directory(&self, target: &Target) -> Result<u32> {
        let entry = match target {
            Target::Root => return Ok(self.root()),
            Target::Entry(entry) => entry,
        };
        if !entry.raw.is_dir() {
            return Err(Error::NotADirectory);
        }
        let cluster = entry.raw.cluster(self.layout.kind);
        // Only directories below the root say that something is the root.
        if cluster == 0 && entry.raw.is_dot() {
            return Ok(self.root());
        }
        if !self.layout.clusters().contains(&cluster) {
            return Err(Error::Corrupted);
        }
        Ok(cluster)
    }

    /// Finds what a path leads to. Paths without a slash at the start continue at the current
    /// directory.
    #[doc(alias = "_FAT_directory_entryFromPath")]
    pub(crate) fn lookup(&mut self, path: &str) -> Result<Target> {
        let mut directory = if path.starts_with('/') { self.root() } else { self.current_dir };
        let mut target = None;
        for name in path.split('/').filter(|name| !name.is_empty()) {
            if let Some(target) = &target {
                directory = self.directory(target)?;
            }
            let is_dots = [".", ".."].contains(&name);
            if is_dots && directory == self.root() {
                target = Some(Target::Root);
                continue;
            }
            let name = if is_dots { name } else { name::trim(name) };
            if name.is_empty() {
                return Err(Error::NotFound);
            }
            let entry = self.find(directory, name)?.ok_or(Error::NotFound)?;
            target = Some(Target::Entry(entry));
        }
        let target = match target {
            Some(target) => target,
            None if directory == self.root() => Target::Root,
            // Every directory below the root has an entry for itself.
            None => Target::Entry(self.find(directory, ".")?.ok_or(Error::Corrupted)?),
        };
        if path.ends_with('/') {
            self.directory(&target)?;
        }
        // The parent of a directory in the root is the root.
        match &target {
            Target::Entry(entry)
                if entry.raw.is_dot() && self.directory(&target)? == self.root() =>
            {
                Ok(Target::Root)
            }
            _ => Ok(target),
        }
    }

    /// The directory for a new file or directory, and its name.
    pub(crate) fn lookup_parent<'p>(&mut self, path: &'p str) -> Result<(u32, &'p str)> {
        let path = path.trim_end_matches('/');
        let (parent, name) = match path.rfind('/') {
            Some(slash) => path.split_at(slash + 1),
            None => ("", path),
        };
        let name = name::trim(name);
        name::check(name)?;
        let target = self.lookup(parent)?;
        Ok((self.directory(&target)?, name))
    }

    /// Adds an entry and gives it the name. The name must not exist yet.
    #[doc(alias = "_FAT_directory_addEntry")]
    pub(crate) fn add_entry(
        &mut self,
        directory: u32,
        name: &str,
        mut raw: RawEntry,
    ) -> Result<Entry> {
        let len = name::check(name)?;
        let new = NewName::new(name);
        let parts = match new {
            NewName::Short(_) => 0,
            _ => len.div_ceil(UNITS_PER_ENTRY),
        };
        let short = match new {
            NewName::Numbered(base) => self.unique_name(directory, base)?,
            _ => new.short(),
        };
        raw.set_name(short);

        let first = self.find_gap(directory, parts as u32 + 1)?;
        let mut place = first;
        for part in (0..parts).rev() {
            let is_last = part + 1 == parts;
            let number = (part as u8 + 1) | if is_last { field::LAST_PART } else { 0 };
            self.write_entry(place, &name_part(name, part, number, short.checksum()))?;
            place = self.next_place(place)?.ok_or(Error::Corrupted)?;
        }
        self.write_entry(place, &raw)?;
        Ok(Entry { raw, first, place })
    }

    /// Makes a short name unique with the smallest number that is free.
    fn unique_name(&mut self, directory: u32, base: ShortName) -> Result<ShortName> {
        let mut taken = Vec::new();
        let mut scan = Scan::new(directory);
        while self.next_entry(&mut scan)?.is_some() {
            taken.extend(scan.name.tails(base).into_iter().flatten());
        }
        taken.sort_unstable();
        taken.dedup();
        let number = (1..).zip(taken.iter().copied().chain([0])).find(|(n, taken)| n != taken);
        match number {
            Some((number, _)) if number <= MAX_TAIL => Ok(base.with_tail(number)),
            _ => Err(Error::NoSpace),
        }
    }

    /// Finds room for consecutive entries, and makes the directory longer if there is none.
    #[doc(alias = "_FAT_directory_findEntryGap")]
    fn find_gap(&mut self, directory: u32, count: u32) -> Result<Place> {
        let mut scan = Scan::new(directory);
        let mut gap: Option<(Place, u32)> = None;
        let mut last = Place { cluster: directory, index: 0 };
        let mut is_end = false;
        while let Some((place, raw)) = self.next_raw(&mut scan)? {
            // Whatever comes after the end was never used.
            is_end |= raw.0[0] == LAST;
            last = place;
            if !is_end && raw.0[0] != REMOVED {
                gap = None;
                continue;
            }
            let (first, len) = gap.map_or((place, 1), |(first, len)| (first, len + 1));
            gap = Some((first, len));
            if len == count {
                // The end moves behind the new entries.
                if is_end
                    && let Some(next) = scan.next
                    && self.read_entry(next)?.0[0] != LAST
                {
                    self.change_entry(next, |raw| raw.0[0] = LAST)?;
                }
                return Ok(first);
            }
        }

        let missing = count - gap.map_or(0, |(_, len)| len);
        let per_cluster = self.layout.cluster_size() / ENTRY_SIZE as u32;
        let new_clusters = missing.div_ceil(per_cluster);
        if last.cluster == FIXED_ROOT || scan.left < new_clusters * per_cluster {
            return Err(Error::NoSpace);
        }
        let mut cluster = last.cluster;
        for _ in 0..new_clusters {
            cluster = self.allocate_cleared(Some(cluster))?;
            gap = gap.or(Some((Place { cluster, index: 0 }, 0)));
        }
        gap.map(|(first, _)| first).ok_or(Error::NoSpace)
    }

    /// Marks an entry and its long name as removed.
    #[doc(alias = "_FAT_directory_removeEntry")]
    pub(crate) fn remove_entry(&mut self, entry: &Entry) -> Result {
        let mut place = entry.first;
        for _ in 0..=MAX_LONG_ENTRIES {
            self.change_entry(place, |raw| raw.0[0] = REMOVED)?;
            if place == entry.place {
                return Ok(());
            }
            place = self.next_place(place)?.ok_or(Error::Corrupted)?;
        }
        Err(Error::Corrupted)
    }

    /// Writes the entries that a new directory has for itself and its parent.
    pub(crate) fn write_dot_entries(&mut self, directory: u32, parent: u32) -> Result {
        let entries = [(ShortName::DOT, directory), (ShortName::DOT_DOT, parent)];
        for (index, (name, cluster)) in (0..).zip(entries) {
            let mut raw = RawEntry::new(Attributes::DIRECTORY);
            raw.set_name(name);
            raw.set_content(cluster, 0);
            self.write_entry(Place { cluster: directory, index }, &raw)?;
        }
        Ok(())
    }

    /// The entry that a directory has for its parent.
    pub(crate) fn parent_entry(&mut self, directory: u32) -> Result<Entry> {
        self.find(directory, "..")?.ok_or(Error::Corrupted)
    }

    pub(crate) fn parent(&mut self, directory: u32) -> Result<u32> {
        let entry = self.parent_entry(directory)?;
        self.directory(&Target::Entry(entry))
    }

    /// Reads the name of the volume, or an empty text if it has none.
    #[doc(alias = "fatGetVolumeLabel")]
    #[doc(alias = "_FAT_directory_getVolumeLabel")]
    pub fn label(&mut self) -> Result<String> {
        let mut scan = Scan::new(self.root());
        let mut label = self.layout.label;
        while let Some((_, raw)) = self.next_raw(&mut scan)? {
            if raw.0[0] == LAST {
                break;
            }
            let kind = raw.attributes() & Attributes::all();
            if raw.0[0] != REMOVED && kind - Attributes::ARCHIVE == Attributes::VOLUME {
                label = raw.name().0;
                break;
            }
        }
        let label = name::label(&label);
        Ok(if label.starts_with("NO NAME") { String::new() } else { label })
    }

    pub(crate) fn dir_entry(&self, scan: &Scan, entry: &Entry) -> DirEntry {
        DirEntry { name: scan.name.to_string(), metadata: self.current_metadata(entry) }
    }
}

/// Checks the next part of a long name. Parts come from the last to the first.
fn continue_name(long: Option<LongName>, place: Place, raw: &RawEntry) -> Option<LongName> {
    let (number, checksum) = (raw.0[0], raw.0[field::CHECKSUM]);
    if number & field::LAST_PART != 0 {
        let parts = number & !field::LAST_PART;
        let is_valid = (1..=MAX_LONG_ENTRIES).contains(&parts.into());
        return is_valid.then(|| LongName { first: place, parts, left: parts - 1, checksum });
    }
    let long =
        long.filter(|long| long.left == number && number > 0 && long.checksum == checksum)?;
    Some(LongName { left: number - 1, ..long })
}

/// Makes the entry for a part of a long name.
fn name_part(name: &str, part: usize, number: u8, checksum: u8) -> RawEntry {
    let mut raw = RawEntry::new(LONG_NAME);
    raw.0[0] = number;
    raw.0[field::CHECKSUM] = checksum;
    // A zero ends the name, and ones fill the rest of the last part.
    let units = name.encode_utf16().chain([0]).chain(core::iter::repeat(0xffff));
    for (at, unit) in field::UNITS.into_iter().zip(units.skip(part * UNITS_PER_ENTRY)) {
        raw.set_u16(at, unit);
    }
    raw
}
