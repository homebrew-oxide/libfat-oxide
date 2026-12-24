// SPDX-License-Identifier: BSD-3-Clause

use alloc::boxed::Box;
use alloc::vec::Vec;

use libfat::{BlockDevice, FileHandle};
use ogc::fs::{
    DirEntry, EntryKind, Error, FileSystem, Metadata, OpenOptions, Result, Space, TimeStamps,
};

/// A FAT volume that [`ogc::fs`] can mount.
pub struct FatFs(pub libfat::FileSystem<Box<dyn BlockDevice + Send>>);

pub(crate) fn convert(error: libfat::Error) -> Error {
    match error {
        libfat::Error::Device => Error::Io,
        libfat::Error::NoFileSystem => Error::Unsupported,
        libfat::Error::Corrupted => Error::Corrupted,
        libfat::Error::NotFound => Error::NotFound,
        libfat::Error::AlreadyExists => Error::AlreadyExists,
        libfat::Error::NotADirectory => Error::NotADirectory,
        libfat::Error::IsADirectory => Error::IsADirectory,
        libfat::Error::DirectoryNotEmpty => Error::DirectoryNotEmpty,
        libfat::Error::InvalidName => Error::InvalidPath,
        libfat::Error::InvalidInput => Error::InvalidInput,
        libfat::Error::NoSpace | libfat::Error::TooLarge => Error::NoSpace,
        libfat::Error::ReadOnly => Error::ReadOnly,
        libfat::Error::WrongMode => Error::WrongMode,
        libfat::Error::InUse => Error::PermissionDenied,
        libfat::Error::NoVolume => Error::NoDevice,
        libfat::Error::CrossesVolumes => Error::CrossesDevices,
        libfat::Error::NoMemory => Error::NoMemory,
    }
}

fn metadata(from: &libfat::Metadata) -> Metadata {
    let kind = if from.is_dir() { EntryKind::Directory } else { EntryKind::File };
    let any = from.modified.or(from.created).or(from.accessed);
    let seconds = |time: Option<libfat::DateTime>, or| time.unwrap_or(or).to_unix();
    Metadata {
        inode: from.first_cluster.into(),
        time_stamps: any.map(|any| TimeStamps {
            created: seconds(from.created, any),
            modified: seconds(from.modified, any),
            accessed: seconds(from.accessed, any),
        }),
        ..Metadata::new(kind, from.size.into())
    }
}

impl FileSystem for FatFs {
    type File = FileHandle;

    fn open(&mut self, path: &str, options: &OpenOptions) -> Result<FileHandle> {
        let options = libfat::OpenOptions::new()
            .read(options.read)
            .write(options.can_write())
            .truncate(options.truncate)
            .create(options.create)
            .create_new(options.create_new);
        self.0.open(path, &options).map_err(convert)
    }

    fn close(&mut self, file: FileHandle) -> Result {
        self.0.close(file).map_err(convert)
    }

    fn read(&mut self, file: &mut FileHandle, offset: u64, buffer: &mut [u8]) -> Result<usize> {
        // Files end before this.
        let Ok(offset) = u32::try_from(offset) else {
            return Ok(0);
        };
        self.0.read_at(file, offset, buffer).map_err(convert)
    }

    fn write(&mut self, file: &mut FileHandle, offset: u64, data: &[u8]) -> Result<usize> {
        let offset = u32::try_from(offset).map_err(|_| Error::NoSpace)?;
        self.0.write_at(file, offset, data).map_err(convert)
    }

    fn set_len(&mut self, file: &mut FileHandle, size: u64) -> Result {
        let size = u32::try_from(size).map_err(|_| Error::NoSpace)?;
        self.0.set_len(file, size).map_err(convert)
    }

    fn sync(&mut self, file: &mut FileHandle) -> Result {
        self.0.sync(file).map_err(convert)
    }

    fn file_metadata(&mut self, file: &mut FileHandle) -> Result<Metadata> {
        self.0.file_metadata(file).map(|found| metadata(&found)).map_err(convert)
    }

    fn metadata(&mut self, path: &str) -> Result<Metadata> {
        self.0.metadata(path).map(|found| metadata(&found)).map_err(convert)
    }

    fn read_dir(&mut self, path: &str) -> Result<Vec<DirEntry>> {
        let mut directory = self.0.open_dir(path).map_err(convert)?;
        let next = || self.0.next_dir_entry(&mut directory).transpose();
        let entries = core::iter::from_fn(next).map(|entry| {
            let entry = entry.map_err(convert)?;
            Ok(DirEntry { metadata: metadata(&entry.metadata), name: entry.name })
        });
        let entries = entries.collect();
        self.0.close_dir(directory);
        entries
    }

    fn create_dir(&mut self, path: &str) -> Result {
        self.0.create_dir(path).map_err(convert)
    }

    fn remove_dir(&mut self, path: &str) -> Result {
        self.0.remove_dir(path).map_err(convert)
    }

    fn remove_file(&mut self, path: &str) -> Result {
        self.0.remove_file(path).map_err(convert)
    }

    fn rename(&mut self, from: &str, to: &str) -> Result {
        self.0.rename(from, to).map_err(convert)
    }

    fn space(&mut self) -> Result<Space> {
        let space = self.0.space().map_err(convert)?;
        Ok(Space { free: space.free(), total: space.total() })
    }
}
