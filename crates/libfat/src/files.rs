// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

//! Open files: their clusters, size and content.

use crate::directory::{Entry, Metadata, Place, RawEntry, Target};
use crate::table::Link;
use crate::{Attributes, BlockDevice, Error, FileSystem, Result};

/// How to open a file. At least one of `read`, `write` and `append` is needed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OpenOptions {
    pub(crate) read: bool,
    pub(crate) write: bool,
    pub(crate) append: bool,
    truncate: bool,
    create: bool,
    create_new: bool,
}

impl OpenOptions {
    /// Options with everything off.
    pub const fn new() -> Self {
        Self {
            read: false,
            write: false,
            append: false,
            truncate: false,
            create: false,
            create_new: false,
        }
    }

    pub const fn read(mut self, read: bool) -> Self {
        self.read = read;
        self
    }

    pub const fn write(mut self, write: bool) -> Self {
        self.write = write;
        self
    }

    /// Writes at the end of the file, wherever the current position is. Implies `write`.
    pub const fn append(mut self, append: bool) -> Self {
        self.append = append;
        self
    }

    /// Empties the file. Has no effect without `write` or `append`.
    pub const fn truncate(mut self, truncate: bool) -> Self {
        self.truncate = truncate;
        self
    }

    /// Creates the file if it does not exist.
    pub const fn create(mut self, create: bool) -> Self {
        self.create = create;
        self
    }

    /// Creates the file, and fails if it exists.
    pub const fn create_new(mut self, create_new: bool) -> Self {
        self.create_new = create_new;
        self
    }

    const fn can_write(&self) -> bool {
        self.write || self.append
    }
}

/// An open file. All handles of the same file share it.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Node {
    pub place: Place,
    /// The first cluster, or 0.
    pub start: u32,
    pub size: u32,
    /// The entry on the device is old.
    is_changed: bool,
    /// Counts how often clusters were taken away.
    cuts: u32,
    handles: u32,
}

/// A cluster of a file and its index, so that the next access does not start at the first one.
#[derive(Clone, Copy, Debug, Default)]
struct Cursor {
    index: u32,
    cluster: u32,
    cuts: u32,
}

/// A file that a [`FileSystem`] opened. It has to be closed with [`FileSystem::close`], and only
/// means something to the volume that it comes from.
#[doc(alias = "FILE_STRUCT")]
#[derive(Debug)]
pub struct FileHandle {
    pub(crate) node: usize,
    can_write: bool,
    cursor: Cursor,
}

/// A part of a file whose clusters follow each other on the device.
struct Run {
    sector: u32,
    /// Offset in the first sector.
    offset: usize,
    len: usize,
}

impl<D: BlockDevice> FileSystem<D> {
    /// Opens a file.
    #[doc(alias = "_FAT_open_r")]
    pub fn open(&mut self, path: &str, options: &OpenOptions) -> Result<FileHandle> {
        if !options.read && !options.can_write() {
            return Err(Error::InvalidInput);
        }
        let mut is_new = false;
        let entry = match self.lookup(path) {
            Ok(_) if options.create_new => return Err(Error::AlreadyExists),
            Ok(target) if !self.is_file(&target) => return Err(Error::IsADirectory),
            Ok(target) => target.into_entry()?,
            Err(Error::NotFound) if options.create || options.create_new => {
                is_new = true;
                self.create_file(path)?
            }
            Err(error) => return Err(error),
        };
        if options.can_write() {
            self.check_writable()?;
            if entry.raw.attributes().contains(Attributes::READ_ONLY) {
                return Err(Error::ReadOnly);
            }
        }

        let node = self.open_node(&entry);
        self.node(node)?.is_changed |= is_new;
        let mut file =
            FileHandle { node, can_write: options.can_write(), cursor: Cursor::default() };
        if options.truncate
            && options.can_write()
            && let Err(error) = self.set_len(&mut file, 0)
        {
            let _ = self.close(file);
            return Err(error);
        }
        Ok(file)
    }

    fn create_file(&mut self, path: &str) -> Result<Entry> {
        self.check_writable()?;
        if path.ends_with('/') {
            return Err(Error::IsADirectory);
        }
        let (parent, name) = self.lookup_parent(path)?;
        let mut raw = RawEntry::new(Attributes::ARCHIVE);
        raw.set_created(self.now());
        raw.set_modified(self.now());
        self.add_entry(parent, name, raw)
    }

    fn open_node(&mut self, entry: &Entry) -> usize {
        let place = Some(entry.place);
        let position = self.nodes.iter().position(|n| n.as_ref().map(|n| n.place) == place);
        let index = position
            .or_else(|| self.nodes.iter().position(|node| node.is_none()))
            .unwrap_or_else(|| {
                self.nodes.push(None);
                self.nodes.len() - 1
            });
        let node = self.nodes[index].get_or_insert_with(|| Node {
            place: entry.place,
            start: entry.raw.cluster(self.layout.kind),
            size: entry.raw.size(),
            is_changed: false,
            cuts: 0,
            handles: 0,
        });
        node.handles += 1;
        index
    }

    fn node(&mut self, index: usize) -> Result<&mut Node> {
        self.nodes.get_mut(index).and_then(Option::as_mut).ok_or(Error::InvalidInput)
    }

    /// Writes a file to the device and closes it. It is closed even if this fails.
    #[doc(alias = "_FAT_close_r")]
    pub fn close(&mut self, file: FileHandle) -> Result {
        self.release(&file)
    }

    pub(crate) fn release(&mut self, file: &FileHandle) -> Result {
        self.node(file.node)?;
        let result = self.sync_node(file.node);
        let node = self.node(file.node)?;
        node.handles -= 1;
        if node.handles == 0 {
            self.nodes[file.node] = None;
        }
        result
    }

    /// Writes everything of a file to the device.
    #[doc(alias = "_FAT_fsync_r")]
    pub fn sync(&mut self, file: &FileHandle) -> Result {
        self.node(file.node)?;
        self.sync_node(file.node)
    }

    /// Writes the content and the table before the entry, so that the entry never promises more
    /// than there is.
    #[doc(alias = "_FAT_syncToDisc")]
    pub(crate) fn sync_node(&mut self, index: usize) -> Result {
        let Some(node) = self.nodes[index].filter(|node| node.is_changed) else {
            return Ok(());
        };
        self.cache.flush()?;
        let now = self.now();
        self.change_entry(node.place, |raw| {
            raw.set_content(node.start, node.size);
            raw.set_modified(now);
            raw.set_attributes(raw.attributes() | Attributes::ARCHIVE);
        })?;
        self.flush()?;
        self.node(index)?.is_changed = false;
        Ok(())
    }

    /// Size of an open file in bytes.
    pub fn len(&mut self, file: &FileHandle) -> Result<u32> {
        Ok(self.node(file.node)?.size)
    }

    /// Describes an open file.
    #[doc(alias = "_FAT_fstat_r")]
    #[doc(alias = "_FAT_directory_entryFromPosition")]
    pub fn file_metadata(&mut self, file: &FileHandle) -> Result<Metadata> {
        let node = *self.node(file.node)?;
        let raw = self.read_entry(node.place)?;
        let metadata = raw.metadata(self.layout.kind);
        Ok(Metadata { size: node.size, first_cluster: node.start, ..metadata })
    }

    /// Finds a cluster of a file by its index, and adds clusters up to there if it is allowed to.
    fn cluster_at(&mut self, file: &mut FileHandle, index: u32, can_add: bool) -> Result<u32> {
        let node = *self.node(file.node)?;
        if file.cursor.cluster == 0 || file.cursor.cuts != node.cuts || file.cursor.index > index {
            let start = match node.start {
                0 if can_add => {
                    let start = self.allocate(None)?;
                    self.node(file.node)?.start = start;
                    start
                }
                start => start,
            };
            if !self.layout.clusters().contains(&start) {
                return Err(Error::Corrupted);
            }
            file.cursor = Cursor { index: 0, cluster: start, cuts: node.cuts };
        }
        while file.cursor.index < index {
            let last = file.cursor.cluster;
            file.cursor.cluster = match self.link(last)? {
                Link::Next(next) => next,
                Link::End if can_add => self.allocate(Some(last))?,
                _ => return Err(Error::Corrupted),
            };
            file.cursor.index += 1;
        }
        Ok(file.cursor.cluster)
    }

    /// Finds the longest part of a file that can be moved at once.
    fn run(
        &mut self,
        file: &mut FileHandle,
        position: u32,
        len: usize,
        can_add: bool,
    ) -> Result<Run> {
        let cluster_size = self.layout.cluster_size();
        let index = position / cluster_size;
        let first = self.cluster_at(file, index, can_add)?;
        let offset = position % cluster_size;
        let mut available = (cluster_size - offset) as usize;
        let mut count = 1;
        while available < len {
            // The next run sees the error again, if there is one.
            match self.cluster_at(file, index + count, can_add) {
                Ok(cluster) if cluster == first + count => {}
                _ => break,
            }
            available += cluster_size as usize;
            count += 1;
        }
        let sector_size = self.layout.sector_size as u32;
        Ok(Run {
            sector: self.layout.cluster_sector(first)? + offset / sector_size,
            offset: (offset % sector_size) as usize,
            len: len.min(available),
        })
    }

    /// Reads from an offset and returns the number of bytes. It is zero at the end of the file
    /// and behind it.
    #[doc(alias = "_FAT_read_r")]
    pub fn read_at(
        &mut self,
        file: &mut FileHandle,
        offset: u32,
        buffer: &mut [u8],
    ) -> Result<usize> {
        let rest = self.node(file.node)?.size.saturating_sub(offset) as usize;
        let len = buffer.len().min(rest);
        let mut done = 0;
        while done < len {
            let result = self
                .run(file, offset + done as u32, len - done, false)
                .and_then(|run| self.read_run(&run, &mut buffer[done..][..run.len]));
            match result {
                Ok(count) => done += count,
                Err(error) if done == 0 => return Err(error),
                Err(_) => break,
            }
        }
        Ok(done)
    }

    fn read_run(&mut self, run: &Run, buffer: &mut [u8]) -> Result<usize> {
        let size = self.layout.sector_size;
        let len = buffer.len();
        let (head, rest) = buffer.split_at_mut(head_len(run, size));
        let mut sector = run.sector;
        if !head.is_empty() {
            head.copy_from_slice(&self.cache.sector(sector)?[run.offset..][..head.len()]);
            sector += 1;
        }
        let (whole, tail) = rest.split_at_mut(rest.len() - rest.len() % size);
        self.cache.read(sector, whole)?;
        if !tail.is_empty() {
            sector += (whole.len() / size) as u32;
            tail.copy_from_slice(&self.cache.sector(sector)?[..tail.len()]);
        }
        Ok(len)
    }

    /// Writes to an offset and returns the number of bytes, which is smaller than the data if the
    /// volume becomes full. A gap between the end of the file and the offset is filled with zeros.
    #[doc(alias = "_FAT_write_r")]
    pub fn write_at(&mut self, file: &mut FileHandle, offset: u32, data: &[u8]) -> Result<usize> {
        if !file.can_write {
            return Err(Error::WrongMode);
        }
        if data.is_empty() {
            return Ok(0);
        }
        let len = data.len().min((u32::MAX - offset) as usize);
        if len == 0 {
            return Err(Error::TooLarge);
        }
        if offset > self.node(file.node)?.size {
            self.extend(file, offset)?;
        }
        let mut done = 0;
        while done < len {
            let position = offset + done as u32;
            let end = self.node(file.node)?.size;
            let result = self.run(file, position, len - done, true).and_then(|run| {
                let is_end = position + run.len as u32 >= end;
                self.write_run(&run, &data[done..][..run.len], is_end)
            });
            match result {
                Ok(count) => done += count,
                Err(error) if done == 0 => {
                    // The first cluster may be new.
                    self.node(file.node)?.is_changed = true;
                    return Err(error);
                }
                Err(_) => break,
            }
            let node = self.node(file.node)?;
            node.size = node.size.max(offset + done as u32);
            node.is_changed = true;
        }
        Ok(done)
    }

    /// Writes to the end of the file, wherever that is.
    pub fn append(&mut self, file: &mut FileHandle, data: &[u8]) -> Result<usize> {
        let end = self.len(file)?;
        self.write_at(file, end, data)
    }

    /// Writes consecutive sectors. `is_end` tells that nothing of the file comes after them.
    fn write_run(&mut self, run: &Run, data: &[u8], is_end: bool) -> Result<usize> {
        let size = self.layout.sector_size;
        let (head, rest) = data.split_at(head_len(run, size));
        let mut sector = run.sector;
        if !head.is_empty() {
            self.cache.sector_mut(sector)?[run.offset..][..head.len()].copy_from_slice(head);
            sector += 1;
        }
        let (whole, tail) = rest.split_at(rest.len() - rest.len() % size);
        self.cache.write(sector, whole)?;
        if !tail.is_empty() {
            sector += (whole.len() / size) as u32;
            let place = self.cache.sector_mut(sector)?;
            place[..tail.len()].copy_from_slice(tail);
            if is_end {
                place[tail.len()..].fill(0);
            }
        }
        Ok(data.len())
    }

    /// Makes a file longer and fills it with zeros. Nothing changes if there is not enough space.
    #[doc(alias = "_FAT_file_extend_r")]
    fn extend(&mut self, file: &mut FileHandle, size: u32) -> Result {
        let old = *self.node(file.node)?;
        let result = self.fill_with_zeros(file, old.size, size);
        if result.is_err() {
            let had_clusters = u32::from(old.start != 0);
            let count = old.size.div_ceil(self.layout.cluster_size()).max(had_clusters);
            // The space is only lost if this fails as well.
            let _ = self.cut(file, count);
            return result;
        }
        let node = self.node(file.node)?;
        node.size = size;
        node.is_changed = true;
        Ok(())
    }

    fn fill_with_zeros(&mut self, file: &mut FileHandle, mut start: u32, end: u32) -> Result {
        let sector_size = self.layout.sector_size as u32;
        while start < end {
            let run = self.run(file, start, (end - start) as usize, true)?;
            let len = run.len as u32;
            let mut sector = run.sector;
            let mut rest = len;
            if run.offset > 0 {
                self.cache.sector_mut(sector)?[run.offset..].fill(0);
                sector += 1;
                rest = rest.saturating_sub(sector_size - run.offset as u32);
            }
            // What follows the end in its sector does not matter.
            self.cache.clear(sector, rest.div_ceil(sector_size))?;
            start += len;
        }
        Ok(())
    }

    /// Frees the clusters of a file after the first ones. The entry on the device must not need
    /// them.
    fn cut(&mut self, file: &mut FileHandle, count: u32) -> Result {
        let node = self.node(file.node)?;
        node.cuts = node.cuts.wrapping_add(1);
        let start = node.start;
        if start == 0 {
            return Ok(());
        }
        match count.checked_sub(1) {
            Some(last) => {
                let last = self.cluster_at(file, last, false)?;
                self.cut_chain(last)
            }
            None => {
                node.start = 0;
                self.free_chain(start)
            }
        }
    }

    /// Cuts the file off, or extends it with zeros.
    #[doc(alias = "_FAT_ftruncate_r")]
    pub fn set_len(&mut self, file: &mut FileHandle, size: u32) -> Result {
        if !file.can_write {
            return Err(Error::WrongMode);
        }
        let node = self.node(file.node)?;
        if size > node.size {
            return self.extend(file, size);
        }
        if size == node.size && (size > 0 || node.start == 0) {
            return Ok(());
        }
        // The entry stops using the clusters before they are free for others.
        let start = node.start;
        node.size = size;
        node.is_changed = true;
        if size == 0 {
            node.start = 0;
        }
        let result = self.sync_node(file.node);
        self.node(file.node)?.start = start;
        result?;
        self.cut(file, size.div_ceil(self.layout.cluster_size()))?;
        self.flush()
    }

    pub(crate) fn is_file(&self, target: &Target) -> bool {
        self.directory(target) == Err(Error::NotADirectory)
    }
}

/// Bytes of a run in its first sector, if it does not start at the beginning of that.
fn head_len(run: &Run, sector_size: usize) -> usize {
    if run.offset == 0 { 0 } else { run.len.min(sector_size - run.offset) }
}
