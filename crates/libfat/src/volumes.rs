// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

use alloc::string::String;
use alloc::vec::Vec;
use core::cell::RefCell;

use crate::{
    Attributes, BlockDevice, Directory, Error, File, FileSystem, Lock, Metadata, MountOptions,
    OpenOptions, Result, Volume,
};

/// Mounted volumes with names, for paths such as `sd:/saves/game.sav`.
///
/// Paths without a name belong to the volume of the last [`set_current_dir`](Self::set_current_dir),
/// and before that to the one that was mounted first.
pub struct Volumes<D: BlockDevice, L: Lock<FileSystem<D>> = RefCell<FileSystem<D>>> {
    volumes: Vec<(String, Volume<D, L>)>,
    current: usize,
}

impl<D: BlockDevice, L: Lock<FileSystem<D>>> Default for Volumes<D, L> {
    fn default() -> Self {
        Self { volumes: Vec::new(), current: 0 }
    }
}

impl<D: BlockDevice> Volumes<D> {
    /// No volumes. [`default`](Self::default) does the same for other locks than a [`RefCell`].
    pub fn new() -> Self {
        Self::default()
    }
}

impl<D: BlockDevice, L: Lock<FileSystem<D>>> Volumes<D, L> {
    /// Mounts a volume. The name has no colon and is not in use. The device has to be ready.
    #[doc(alias = "fatMount")]
    pub fn mount(&mut self, name: &str, device: D, options: &MountOptions) -> Result {
        if name.is_empty() || name.contains([':', '/']) {
            return Err(Error::InvalidName);
        }
        if self.get(name).is_some() {
            return Err(Error::AlreadyExists);
        }
        self.volumes.push((name.into(), Volume::with_lock(device, options)?));
        Ok(())
    }

    /// Writes everything to the device and removes the volume, even if this fails.
    #[doc(alias = "fatUnmount")]
    pub fn unmount(&mut self, name: &str) -> Result {
        let index = self.position(name)?;
        let (_, volume) = self.volumes.remove(index);
        if self.current == index {
            self.current = 0;
        } else if self.current > index {
            self.current -= 1;
        }
        volume.unmount()
    }

    /// The names and volumes in the order in which they were mounted.
    pub fn iter(&self) -> impl Iterator<Item = (&str, &Volume<D, L>)> {
        self.volumes.iter().map(|(name, volume)| (name.as_str(), volume))
    }

    pub fn get(&self, name: &str) -> Option<&Volume<D, L>> {
        self.iter().find(|(known, _)| *known == name).map(|(_, volume)| volume)
    }

    fn position(&self, name: &str) -> Result<usize> {
        self.iter().position(|(known, _)| known == name).ok_or(Error::NoVolume)
    }

    /// Splits a path into the volume and the path on it.
    fn split<'p>(&self, path: &'p str) -> Result<(usize, &'p str)> {
        match path.split_once(':') {
            Some((name, path)) => Ok((self.position(name)?, path)),
            None => Ok((self.current, path)),
        }
    }

    /// Finds the volume of a path, and the path on it.
    #[doc(alias = "_FAT_partition_getPartitionFromPath")]
    pub fn resolve<'p>(&self, path: &'p str) -> Result<(&Volume<D, L>, &'p str)> {
        let (index, path) = self.split(path)?;
        let (_, volume) = self.volumes.get(index).ok_or(Error::NoVolume)?;
        Ok((volume, path))
    }

    /// Makes paths without a name continue at a directory. Every volume keeps its own directory
    /// for paths such as `sd:game.sav`.
    pub fn set_current_dir(&mut self, path: &str) -> Result {
        let (volume, rest) = self.resolve(path)?;
        volume.set_current_dir(rest)?;
        (self.current, _) = self.split(path)?;
        Ok(())
    }

    /// Same as [`Volume::metadata`].
    pub fn metadata(&self, path: &str) -> Result<Metadata> {
        let (volume, path) = self.resolve(path)?;
        volume.metadata(path)
    }

    /// Same as [`Volume::set_attributes`].
    pub fn set_attributes(&self, path: &str, attributes: Attributes) -> Result {
        let (volume, path) = self.resolve(path)?;
        volume.set_attributes(path, attributes)
    }

    /// Same as [`Volume::open`].
    pub fn open(&self, path: &str, options: &OpenOptions) -> Result<File<'_, D, L>> {
        let (volume, path) = self.resolve(path)?;
        volume.open(path, options)
    }

    /// Same as [`Volume::read`].
    pub fn read(&self, path: &str) -> Result<Vec<u8>> {
        let (volume, path) = self.resolve(path)?;
        volume.read(path)
    }

    /// Same as [`Volume::write`].
    pub fn write(&self, path: &str, content: &[u8]) -> Result {
        let (volume, path) = self.resolve(path)?;
        volume.write(path, content)
    }

    /// Same as [`Volume::read_dir`].
    pub fn read_dir(&self, path: &str) -> Result<Directory<'_, D, L>> {
        let (volume, path) = self.resolve(path)?;
        volume.read_dir(path)
    }

    /// Same as [`Volume::create_dir`].
    pub fn create_dir(&self, path: &str) -> Result {
        let (volume, path) = self.resolve(path)?;
        volume.create_dir(path)
    }

    /// Same as [`Volume::remove_dir`].
    pub fn remove_dir(&self, path: &str) -> Result {
        let (volume, path) = self.resolve(path)?;
        volume.remove_dir(path)
    }

    /// Same as [`Volume::remove_file`].
    pub fn remove_file(&self, path: &str) -> Result {
        let (volume, path) = self.resolve(path)?;
        volume.remove_file(path)
    }

    /// Same as [`Volume::rename`]. Both paths have to be on the same volume.
    pub fn rename(&self, from: &str, to: &str) -> Result {
        let ((from_volume, from), (to_volume, to)) = (self.split(from)?, self.split(to)?);
        if from_volume != to_volume {
            return Err(Error::CrossesVolumes);
        }
        let (_, volume) = self.volumes.get(from_volume).ok_or(Error::NoVolume)?;
        volume.rename(from, to)
    }
}
