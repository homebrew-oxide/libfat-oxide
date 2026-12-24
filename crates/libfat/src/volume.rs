// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

//! Volumes whose files are values of their own.

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;
use core::fmt;
use core::marker::PhantomData;
use core::mem::ManuallyDrop;

use crate::{
    Attributes, BlockDevice, DirEntry, DirHandle, Error, FatKind, FileHandle, FileSystem, Metadata,
    MountOptions, OpenOptions, Result, Space,
};

/// Lets the files of a volume take turns.
///
/// A [`RefCell`] is enough for programs with one thread. Others use the mutex of their console.
pub trait Lock<T> {
    fn new(value: T) -> Self;

    /// Calls a function with the value while nobody else has it.
    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R;
}

impl<T> Lock<T> for RefCell<T> {
    fn new(value: T) -> Self {
        Self::new(value)
    }

    fn with<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        f(&mut self.borrow_mut())
    }
}

/// A mounted volume.
///
/// Paths have slashes between the names. They start at the root directory if they start with a
/// slash, and otherwise at the current directory. Names ignore case, and periods and spaces at
/// their end.
///
/// Dropping the volume writes everything to the device. [`unmount`](Self::unmount) does the same
/// and reports errors.
pub struct Volume<D: BlockDevice, L: Lock<FileSystem<D>> = RefCell<FileSystem<D>>> {
    system: L,
    device: PhantomData<fn() -> D>,
}

impl<D: BlockDevice> Volume<D> {
    /// Mounts a volume. The device has to be ready.
    #[doc(alias = "fatMountSimple")]
    pub fn mount(device: D, options: &MountOptions) -> Result<Self> {
        Self::with_lock(device, options)
    }
}

impl<D: BlockDevice, L: Lock<FileSystem<D>>> Volume<D, L> {
    /// Mounts a volume with another lock than a [`RefCell`]. The device has to be ready.
    pub fn with_lock(device: D, options: &MountOptions) -> Result<Self> {
        let system = L::new(FileSystem::mount(device, options)?);
        Ok(Self { system, device: PhantomData })
    }

    /// Writes everything to the device and reports errors.
    pub fn unmount(self) -> Result {
        self.sync()
    }

    /// Writes all open files and everything else that is in memory to the device.
    pub fn sync(&self) -> Result {
        self.system.with(FileSystem::sync_all)
    }

    pub fn kind(&self) -> FatKind {
        self.system.with(|system| system.kind())
    }

    /// Whether nothing on the volume can be changed.
    pub fn is_read_only(&self) -> bool {
        self.system.with(|system| system.is_read_only())
    }

    /// Reads the name of the volume, or an empty text if it has none.
    pub fn label(&self) -> Result<String> {
        self.system.with(FileSystem::label)
    }

    /// Counts the free clusters. The first call can take long on large volumes.
    pub fn space(&self) -> Result<Space> {
        self.system.with(FileSystem::space)
    }

    /// Makes other paths continue at a directory.
    pub fn set_current_dir(&self, path: &str) -> Result {
        self.system.with(|system| system.set_current_dir(path))
    }

    /// Describes a file or directory.
    pub fn metadata(&self, path: &str) -> Result<Metadata> {
        self.system.with(|system| system.metadata(path))
    }

    /// Changes whether a file or directory is read-only, hidden, a part of the system or changed
    /// after the last backup. The other attributes stay as they are.
    pub fn set_attributes(&self, path: &str, attributes: Attributes) -> Result {
        self.system.with(|system| system.set_attributes(path, attributes))
    }

    /// Opens a file.
    pub fn open(&self, path: &str, options: &OpenOptions) -> Result<File<'_, D, L>> {
        let handle = self.system.with(|system| system.open(path, options))?;
        Ok(File { volume: self, handle, position: 0, is_append: options.append })
    }

    /// Reads a whole file.
    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        let mut content = Vec::new();
        self.open(path, &OpenOptions::new().read(true))?.read_to_end(&mut content)?;
        Ok(content)
    }

    /// Writes a whole file, and replaces what was in it.
    pub fn write(&self, path: &str, content: &[u8]) -> Result {
        let options = OpenOptions::new().write(true).create(true).truncate(true);
        let mut file = self.open(path, &options)?;
        file.write_all(content)?;
        file.close()
    }

    /// Lists a directory, without the entries for the directory itself and its parent.
    pub fn read_dir(&self, path: &str) -> Result<Directory<'_, D, L>> {
        let handle = self.system.with(|system| system.open_dir(path))?;
        Ok(Directory { volume: self, handle, is_done: false })
    }

    pub fn create_dir(&self, path: &str) -> Result {
        self.system.with(|system| system.create_dir(path))
    }

    /// Removes an empty directory.
    pub fn remove_dir(&self, path: &str) -> Result {
        self.system.with(|system| system.remove_dir(path))
    }

    pub fn remove_file(&self, path: &str) -> Result {
        self.system.with(|system| system.remove_file(path))
    }

    /// Moves a file or directory, which can be open. Fails if the new name exists.
    pub fn rename(&self, from: &str, to: &str) -> Result {
        self.system.with(|system| system.rename(from, to))
    }
}

/// Where [`File::seek`] counts from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SeekFrom {
    Start(u32),
    End(i64),
    Current(i64),
}

/// An open file with a position.
///
/// Dropping it closes it. [`close`](Self::close) does the same and reports errors.
pub struct File<'v, D: BlockDevice, L: Lock<FileSystem<D>> = RefCell<FileSystem<D>>> {
    volume: &'v Volume<D, L>,
    handle: FileHandle,
    position: u32,
    is_append: bool,
}

impl<D: BlockDevice, L: Lock<FileSystem<D>>> File<'_, D, L> {
    /// Writes everything to the device and reports errors.
    pub fn close(self) -> Result {
        let file = ManuallyDrop::new(self);
        file.volume.system.with(|system| system.release(&file.handle))
    }

    /// Writes everything of the file to the device.
    pub fn sync(&self) -> Result {
        self.volume.system.with(|system| system.sync(&self.handle))
    }

    /// Describes the file.
    pub fn metadata(&self) -> Result<Metadata> {
        self.volume.system.with(|system| system.file_metadata(&self.handle))
    }

    /// Size in bytes.
    pub fn len(&self) -> Result<u32> {
        self.volume.system.with(|system| system.len(&self.handle))
    }

    pub fn is_empty(&self) -> Result<bool> {
        Ok(self.len()? == 0)
    }

    /// Cuts the file off, or extends it with zeros. The position stays where it is.
    pub fn set_len(&mut self, size: u32) -> Result {
        self.volume.system.with(|system| system.set_len(&mut self.handle, size))
    }

    /// Where the next byte is read or written.
    pub fn position(&self) -> u32 {
        self.position
    }

    /// Changes the position, which can be behind the end of the file.
    #[doc(alias = "_FAT_seek_r")]
    pub fn seek(&mut self, to: SeekFrom) -> Result<u32> {
        let (from, distance) = match to {
            SeekFrom::Start(position) => (position, 0),
            SeekFrom::End(distance) => (self.len()?, distance),
            SeekFrom::Current(distance) => (self.position, distance),
        };
        let position = i64::from(from).checked_add(distance).ok_or(Error::InvalidInput)?;
        self.position = position.try_into().map_err(|_| Error::InvalidInput)?;
        Ok(self.position)
    }

    /// Reads at the position and returns the number of bytes, which is zero at the end of the
    /// file.
    pub fn read(&mut self, buffer: &mut [u8]) -> Result<usize> {
        let count = self
            .volume
            .system
            .with(|system| system.read_at(&mut self.handle, self.position, buffer))?;
        self.position += count as u32;
        Ok(count)
    }

    /// Reads up to the end of the file and returns the number of bytes.
    pub fn read_to_end(&mut self, content: &mut Vec<u8>) -> Result<usize> {
        let start = content.len();
        let rest = self.len()?.saturating_sub(self.position) as usize;
        content.try_reserve_exact(rest).map_err(|_| Error::NoMemory)?;
        content.resize(start + rest, 0);
        let mut end = start;
        let result = loop {
            match self.read(&mut content[end..]) {
                Ok(0) => break Ok(end - start),
                Ok(count) => end += count,
                Err(error) => break Err(error),
            }
        };
        content.truncate(end);
        result
    }

    /// Writes at the position, or at the end of files that were opened for that, and returns the
    /// number of bytes. It is smaller than the data if the volume becomes full.
    pub fn write(&mut self, data: &[u8]) -> Result<usize> {
        self.volume.system.with(|system| {
            if self.is_append {
                return system.append(&mut self.handle, data);
            }
            let count = system.write_at(&mut self.handle, self.position, data)?;
            self.position += count as u32;
            Ok(count)
        })
    }

    /// Writes all of the data.
    pub fn write_all(&mut self, mut data: &[u8]) -> Result {
        while !data.is_empty() {
            let count = self.write(data)?;
            data = &data[count..];
        }
        Ok(())
    }
}

impl<D: BlockDevice, L: Lock<FileSystem<D>>> fmt::Write for File<'_, D, L> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.write_all(s.as_bytes()).map_err(|_| fmt::Error)
    }
}

impl<D: BlockDevice, L: Lock<FileSystem<D>>> Drop for File<'_, D, L> {
    fn drop(&mut self) {
        let _ = self.volume.system.with(|system| system.release(&self.handle));
    }
}

/// The files and directories in a directory. The iterator ends after an error.
#[doc(alias = "DIR_STATE_STRUCT")]
pub struct Directory<'v, D: BlockDevice, L: Lock<FileSystem<D>> = RefCell<FileSystem<D>>> {
    volume: &'v Volume<D, L>,
    handle: DirHandle,
    is_done: bool,
}

impl<D: BlockDevice, L: Lock<FileSystem<D>>> Directory<'_, D, L> {
    /// Starts from the first entry again.
    pub fn rewind(&mut self) {
        self.volume.system.with(|system| system.rewind_dir(&mut self.handle));
        self.is_done = false;
    }
}

impl<D: BlockDevice, L: Lock<FileSystem<D>>> Iterator for Directory<'_, D, L> {
    type Item = Result<DirEntry>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.is_done {
            return None;
        }
        let entry = self.volume.system.with(|system| system.next_dir_entry(&mut self.handle));
        self.is_done = !matches!(entry, Ok(Some(_)));
        entry.transpose()
    }
}

impl<D: BlockDevice, L: Lock<FileSystem<D>>> Drop for Directory<'_, D, L> {
    fn drop(&mut self) {
        self.volume.system.with(|system| system.release_dir(&self.handle));
    }
}
