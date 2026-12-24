// SPDX-License-Identifier: BSD-3-Clause
// SPDX-FileCopyrightText: Copyright (c) 2006 Michael "Chishm" Chisholm

use alloc::vec::Vec;

use crate::cache::Cache;
use crate::directory::{Entry, Metadata, RawEntry, Scan, Target};
use crate::files::Node;
use crate::layout::{FatKind, Layout};
use crate::partition::find_volume;
use crate::table::FreeClusters;
use crate::{Attributes, BlockDevice, DateTime, DirEntry, Error, Result};

/// How to mount a volume.
#[derive(Clone, Copy, Debug)]
pub struct MountOptions {
    /// Number of pages in the cache, at least 2.
    pub cache_pages: usize,
    /// Sectors in a page, from 1 to 64. These are read and written together.
    pub sectors_per_page: u32,
    /// Where the volume starts, as [`partitions`](crate::partitions) tells. `None` takes the first
    /// volume on the device.
    pub start_sector: Option<u32>,
    /// Never writes to the device.
    pub read_only: bool,
    /// Tells the time for new and changed files. Without it they have no dates.
    ///
    /// The function must not use the volume.
    pub clock: Option<fn() -> Option<DateTime>>,
}

impl MountOptions {
    /// 16 pages of 8 sectors, any volume, no clock.
    pub const DEFAULT: Self = Self {
        cache_pages: 16,
        sectors_per_page: 8,
        start_sector: None,
        read_only: false,
        clock: None,
    };
}

impl Default for MountOptions {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How much fits on a volume.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Space {
    /// Bytes per cluster. Files and directories use whole clusters.
    pub cluster_size: u32,
    pub clusters: u32,
    pub free_clusters: u32,
}

impl Space {
    /// Size of all clusters in bytes.
    pub const fn total(&self) -> u64 {
        self.clusters as u64 * self.cluster_size as u64
    }

    /// Size of the free clusters in bytes.
    pub const fn free(&self) -> u64 {
        self.free_clusters as u64 * self.cluster_size as u64
    }
}

/// A directory that is being listed. It has to be closed with [`FileSystem::close_dir`].
pub struct DirHandle {
    directory: u32,
    scan: Scan,
}

/// A mounted volume with a single owner.
///
/// Files are values that go back to the functions of the volume. This suits code that connects
/// the volume to another interface. Programs use a [`Volume`](crate::Volume).
///
/// Paths have slashes between the names. They start at the root directory if they start with a
/// slash, and otherwise at the current directory. Names ignore case, and periods and spaces at
/// their end.
///
/// Dropping it writes everything to the device, as [`sync_all`](Self::sync_all) does.
#[doc(alias = "PARTITION")]
pub struct FileSystem<D: BlockDevice> {
    pub(crate) cache: Cache<D>,
    pub(crate) layout: Layout,
    pub(crate) free: FreeClusters,
    pub(crate) is_read_only: bool,
    clock: Option<fn() -> Option<DateTime>>,
    pub(crate) current_dir: u32,
    /// Open files. Closed ones leave a gap.
    pub(crate) nodes: Vec<Option<Node>>,
    /// First clusters of the directories that are being listed.
    open_dirs: Vec<u32>,
}

impl<D: BlockDevice> FileSystem<D> {
    /// Mounts a volume. The device has to be ready.
    #[doc(alias = "_FAT_partition_constructor")]
    pub fn mount(mut device: D, options: &MountOptions) -> Result<Self> {
        let layout = match options.start_sector {
            Some(start) => Layout::read(&mut device, start)?,
            None => find_volume(&mut device)?,
        };
        let is_read_only = options.read_only || !device.is_writable();
        let cache = Cache::new(device, &layout, options.cache_pages, options.sectors_per_page)?;
        let mut volume = Self {
            cache,
            layout,
            free: FreeClusters::UNKNOWN,
            is_read_only,
            clock: options.clock,
            current_dir: 0,
            nodes: Vec::new(),
            open_dirs: Vec::new(),
        };
        volume.current_dir = volume.root();
        volume.read_info();
        Ok(volume)
    }

    /// Writes everything to the device and reports errors, unlike a drop.
    #[doc(alias = "_FAT_partition_destructor")]
    pub fn unmount(mut self) -> Result {
        self.sync_all()
    }

    /// Writes all open files and the cache to the device.
    pub fn sync_all(&mut self) -> Result {
        // One file that fails must not keep the others from the device.
        let files = (0..self.nodes.len()).map(|index| self.sync_node(index));
        let result = files.fold(Ok(()), Result::and);
        result.and(self.flush())
    }

    pub fn device(&self) -> &D {
        self.cache.device()
    }

    pub fn kind(&self) -> FatKind {
        self.layout.kind
    }

    /// Whether nothing on the volume can be changed.
    pub fn is_read_only(&self) -> bool {
        self.is_read_only
    }

    /// Bytes per cluster. Reading and writing is fastest in multiples of this.
    pub fn cluster_size(&self) -> u32 {
        self.layout.cluster_size()
    }

    /// Counts the free clusters. The first call can take long on large volumes.
    #[doc(alias = "_FAT_statvfs_r")]
    pub fn space(&mut self) -> Result<Space> {
        Ok(Space {
            cluster_size: self.layout.cluster_size(),
            clusters: self.layout.cluster_count,
            free_clusters: self.free_count()?,
        })
    }

    pub(crate) fn now(&self) -> Option<DateTime> {
        self.clock.and_then(|clock| clock())
    }

    pub(crate) fn check_writable(&self) -> Result {
        if self.is_read_only { Err(Error::ReadOnly) } else { Ok(()) }
    }

    /// The metadata of an entry, with changes to open files that are not on the device.
    pub(crate) fn current_metadata(&self, entry: &Entry) -> Metadata {
        let mut metadata = entry.raw.metadata(self.layout.kind);
        if let Some(node) = self.nodes.iter().flatten().find(|node| node.place == entry.place) {
            (metadata.size, metadata.first_cluster) = (node.size, node.start);
        }
        metadata
    }

    /// Describes a file or directory.
    #[doc(alias = "_FAT_stat_r")]
    #[doc(alias = "FAT_getAttr")]
    pub fn metadata(&mut self, path: &str) -> Result<Metadata> {
        Ok(match self.lookup(path)? {
            Target::Root => Metadata {
                first_cluster: self.root(),
                ..RawEntry::new(Attributes::DIRECTORY).metadata(self.layout.kind)
            },
            Target::Entry(entry) => self.current_metadata(&entry),
        })
    }

    /// Changes whether a file or directory is read-only, hidden, a part of the system or changed
    /// after the last backup. The other attributes stay as they are.
    #[doc(alias = "FAT_setAttr")]
    pub fn set_attributes(&mut self, path: &str, attributes: Attributes) -> Result {
        self.check_writable()?;
        let entry = self.lookup(path)?.into_entry()?;
        let fixed = Attributes::VOLUME | Attributes::DIRECTORY;
        self.change_entry(entry.place, |raw| {
            raw.set_attributes(raw.attributes() & fixed | (attributes - fixed));
        })?;
        self.flush()
    }

    /// Makes other paths continue at a directory.
    #[doc(alias = "_FAT_chdir_r")]
    pub fn set_current_dir(&mut self, path: &str) -> Result {
        let target = self.lookup(path)?;
        self.current_dir = self.directory(&target)?;
        Ok(())
    }

    /// Starts to list a directory.
    #[doc(alias = "_FAT_diropen_r")]
    pub fn open_dir(&mut self, path: &str) -> Result<DirHandle> {
        let target = self.lookup(path)?;
        let directory = self.directory(&target)?;
        self.open_dirs.push(directory);
        Ok(DirHandle { directory, scan: Scan::new(directory) })
    }

    /// The next file or directory, without the entries for the directory itself and its parent.
    #[doc(alias = "_FAT_dirnext_r")]
    pub fn next_dir_entry(&mut self, dir: &mut DirHandle) -> Result<Option<DirEntry>> {
        while let Some(entry) = self.next_entry(&mut dir.scan)? {
            if !entry.raw.is_dot() {
                return Ok(Some(self.dir_entry(&dir.scan, &entry)));
            }
        }
        Ok(None)
    }

    /// Lists the directory from the start again.
    #[doc(alias = "_FAT_dirreset_r")]
    pub fn rewind_dir(&mut self, dir: &mut DirHandle) {
        dir.scan = Scan::new(dir.directory);
    }

    #[doc(alias = "_FAT_dirclose_r")]
    pub fn close_dir(&mut self, dir: DirHandle) {
        self.release_dir(&dir);
    }

    pub(crate) fn release_dir(&mut self, dir: &DirHandle) {
        if let Some(index) = self.open_dirs.iter().position(|open| *open == dir.directory) {
            self.open_dirs.swap_remove(index);
        }
    }

    /// Fails if something with this name exists.
    fn check_unused(&mut self, path: &str) -> Result {
        match self.lookup(path) {
            Ok(_) => Err(Error::AlreadyExists),
            Err(Error::NotFound) => Ok(()),
            Err(error) => Err(error),
        }
    }

    #[doc(alias = "_FAT_mkdir_r")]
    pub fn create_dir(&mut self, path: &str) -> Result {
        self.check_writable()?;
        self.check_unused(path)?;
        let (parent, name) = self.lookup_parent(path)?;

        let cluster = self.allocate_cleared(None)?;
        let result = self.fill_new_dir(cluster, parent, name);
        if result.is_err() {
            let _ = self.free_chain(cluster);
        }
        result?;
        self.flush()
    }

    /// Links a new directory to its parent after it is complete on the device.
    fn fill_new_dir(&mut self, cluster: u32, parent: u32, name: &str) -> Result {
        let up = if parent == self.root() { 0 } else { parent };
        self.write_dot_entries(cluster, up)?;
        self.flush()?;
        let mut raw = RawEntry::new(Attributes::DIRECTORY);
        raw.set_content(cluster, 0);
        raw.set_created(self.now());
        raw.set_modified(self.now());
        self.add_entry(parent, name, raw).map(drop)
    }

    /// Removes an empty directory.
    #[doc(alias = "_FAT_rmdir_r")]
    pub fn remove_dir(&mut self, path: &str) -> Result {
        self.check_writable()?;
        let target = self.lookup(path)?;
        let cluster = self.directory(&target)?;
        let entry = target.into_entry()?;
        if cluster == self.root() {
            return Err(Error::Corrupted);
        }
        let mut scan = Scan::new(cluster);
        while let Some(entry) = self.next_entry(&mut scan)? {
            if !entry.raw.is_dot() {
                return Err(Error::DirectoryNotEmpty);
            }
        }
        if cluster == self.current_dir || self.open_dirs.contains(&cluster) {
            return Err(Error::InUse);
        }
        self.remove(&entry, cluster)
    }

    #[doc(alias = "_FAT_unlink_r")]
    pub fn remove_file(&mut self, path: &str) -> Result {
        self.check_writable()?;
        let target = self.lookup(path)?;
        if !self.is_file(&target) {
            return Err(Error::IsADirectory);
        }
        let entry = target.into_entry()?;
        if self.nodes.iter().flatten().any(|node| node.place == entry.place) {
            return Err(Error::InUse);
        }
        self.remove(&entry, entry.raw.cluster(self.layout.kind))
    }

    /// Removes an entry, and then frees what it had. An interruption in between wastes clusters,
    /// but the entry never leads to clusters of another file.
    fn remove(&mut self, entry: &Entry, cluster: u32) -> Result {
        self.remove_entry(entry)?;
        self.flush()?;
        self.free_chain(cluster)?;
        self.flush()
    }

    /// Moves a file or directory, which can be open. Fails if the new name exists.
    #[doc(alias = "_FAT_rename_r")]
    pub fn rename(&mut self, from: &str, to: &str) -> Result {
        self.check_writable()?;
        let target = self.lookup(from)?;
        let old = target.into_entry()?;
        self.check_unused(to)?;
        let (parent, name) = self.lookup_parent(to)?;
        // Directories know their parent.
        let up = if old.raw.is_dir() {
            let directory = self.directory(&target)?;
            self.check_outside(parent, directory)?;
            Some(self.parent_entry(directory)?)
        } else {
            None
        };

        // An interruption leaves two names for the file, but never none.
        let new = self.add_entry(parent, name, old.raw)?;
        if let Err(error) = self.flush() {
            let _ = self.remove_entry(&new);
            return Err(error);
        }
        if let Some(up) = up {
            let cluster = if parent == self.root() { 0 } else { parent };
            self.change_entry(up.place, |raw| raw.set_content(cluster, 0))?;
        }
        self.remove_entry(&old)?;
        for node in self.nodes.iter_mut().flatten() {
            if node.place == old.place {
                node.place = new.place;
            }
        }
        self.flush()
    }

    /// Fails if a directory is inside of another one.
    fn check_outside(&mut self, mut inner: u32, outer: u32) -> Result {
        // Damaged directories can be their own parents.
        for _ in 0..=u16::MAX {
            if inner == outer {
                return Err(Error::InvalidInput);
            }
            if inner == self.root() {
                return Ok(());
            }
            inner = self.parent(inner)?;
        }
        Err(Error::Corrupted)
    }
}

impl<D: BlockDevice> Drop for FileSystem<D> {
    fn drop(&mut self) {
        let _ = self.sync_all();
    }
}
