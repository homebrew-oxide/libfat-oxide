// SPDX-License-Identifier: BSD-3-Clause

//! Uses volumes through the file functions of the console library.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use libfat_ogc::libfat::{Attributes, BlockDevice, DeviceError, MountOptions};
use libfat_ogc::{FatFs, mount, unmount};
use ogc::fs::{self, EntryKind, Error, File, OpenOptions, SeekFrom};

const OPTIONS: MountOptions = MountOptions { clock: None, ..libfat_ogc::OPTIONS };

/// The locks of the console library do not know the threads of the test runner.
fn alone() -> MutexGuard<'static, ()> {
    static LOCK: Mutex<()> = Mutex::new(());
    LOCK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A disk in memory that the test can look at, and take away.
#[derive(Clone)]
struct Disk(Arc<Mutex<Option<Vec<u8>>>>);

impl Disk {
    /// An empty FAT12 volume with 123 clusters of 512 bytes.
    fn new() -> Self {
        let mut disk = vec![0; 128 * 512];
        disk[11..17].copy_from_slice(&[0, 2, 1, 1, 0, 2]);
        disk[17..24].copy_from_slice(&[32, 0, 128, 0, 0xf8, 1, 0]);
        disk[54..62].copy_from_slice(b"FAT12   ");
        disk[510..512].copy_from_slice(&[0x55, 0xaa]);
        for table in [512, 1024] {
            disk[table..table + 3].copy_from_slice(&[0xf8, 0xff, 0xff]);
        }
        Self(Arc::new(Mutex::new(Some(disk))))
    }
}

impl BlockDevice for Disk {
    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), DeviceError> {
        let disk = self.0.lock().unwrap();
        let data = &disk.as_ref().ok_or(DeviceError)?[sector as usize * 512..][..buffer.len()];
        buffer.copy_from_slice(data);
        Ok(())
    }

    fn write(&mut self, sector: u32, data: &[u8]) -> Result<(), DeviceError> {
        let mut disk = self.0.lock().unwrap();
        disk.as_mut().ok_or(DeviceError)?[sector as usize * 512..][..data.len()]
            .copy_from_slice(data);
        Ok(())
    }
}

#[test]
fn files_survive_a_new_mount() {
    let _alone = alone();
    let disk = Disk::new();
    mount("one", disk.clone(), &OPTIONS).unwrap();
    assert_eq!(mount("one", disk.clone(), &OPTIONS), Err(Error::AlreadyExists));
    fs::create_dir("one:/dir").unwrap();
    fs::write("one:/dir/A long name.txt", b"Hello from Rust").unwrap();
    fs::rename("one:/dir/A long name.txt", "one:/dir/text").unwrap();
    unmount("one").unwrap();
    assert_eq!(fs::read("one:/dir/text"), Err(Error::NoDevice));

    mount("one", disk, &OPTIONS).unwrap();
    assert_eq!(fs::read("one:/dir/text").unwrap(), b"Hello from Rust");
    let entries = fs::read_dir("one:/").unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!((entries[0].name.as_str(), entries[0].metadata.kind), ("dir", EntryKind::Directory));
    assert_eq!(fs::remove_dir("one:/dir"), Err(Error::DirectoryNotEmpty));
    fs::remove_file("one:/dir/text").unwrap();
    fs::remove_dir("one:/dir").unwrap();
    let space = fs::space("one:/").unwrap();
    assert_eq!((space.free, space.total), (123 * 512, 123 * 512));
    unmount("one").unwrap();
}

#[test]
fn open_files_follow_their_position() {
    let _alone = alone();
    mount("two", Disk::new(), &OPTIONS).unwrap();
    let create = OpenOptions { read: true, write: true, create: true, ..OpenOptions::default() };
    let mut file = File::open_with("two:/file", create).unwrap();
    file.write_all(b"0123456789").unwrap();
    file.seek(SeekFrom::Start(3)).unwrap();
    let mut out = [0; 4];
    assert_eq!((file.read(&mut out), &out), (Ok(4), b"3456"));
    file.set_len(5).unwrap();
    assert_eq!(file.metadata().unwrap().size, 5);
    assert_eq!(file.read(&mut out), Ok(0));
    assert_eq!(fs::remove_file("two:/file"), Err(Error::PermissionDenied));
    file.close().unwrap();
    assert_eq!(fs::read("two:/file").unwrap(), b"01234");

    assert_eq!(fs::write("two:/large", &[1; 64 * 1024]), Err(Error::NoSpace));
    assert_eq!(fs::read("two:/none"), Err(Error::NotFound));
    assert_eq!(fs::write("two:/a?b", b""), Err(Error::InvalidPath));
    assert_eq!(fs::create_dir("two:/file"), Err(Error::AlreadyExists));
    unmount("two").unwrap();
}

#[test]
fn volumes_have_more_than_the_file_functions() {
    let _alone = alone();
    mount("three", Disk::new(), &OPTIONS).unwrap();
    fs::write("three:/file", b"data").unwrap();
    let attributes = fs::with("three", |volume: &mut FatFs| {
        volume.0.set_attributes("/file", Attributes::READ_ONLY)?;
        volume.0.metadata("/file").map(|found| found.attributes)
    });
    assert_eq!(attributes.unwrap(), Ok(Attributes::READ_ONLY));
    assert_eq!(fs::write("three:/file", b"other"), Err(Error::ReadOnly));
    unmount("three").unwrap();
}

#[test]
fn a_missing_disk_gives_errors() {
    let _alone = alone();
    let disk = Disk::new();
    mount("four", disk.clone(), &OPTIONS).unwrap();
    let mut file = File::create("four:/file").unwrap();
    file.write_all(b"data").unwrap();
    let taken = disk.0.lock().unwrap().take();
    assert_eq!(file.sync(), Err(Error::Io));
    assert_eq!(unmount("four"), Err(Error::Io));
    drop(file);
    assert!(taken.is_some());
    assert_eq!(mount("four", disk, &OPTIONS), Err(Error::Io));
    assert_eq!(unmount("four"), Err(Error::NoDevice));

    let empty = Disk(Arc::new(Mutex::new(Some(vec![0; 1 << 20]))));
    assert_eq!(mount("four", empty, &OPTIONS), Err(Error::Unsupported));
}
