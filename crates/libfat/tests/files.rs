// SPDX-License-Identifier: BSD-3-Clause

mod common;

use common::{Disk, Format, OPTIONS, SECTOR, clock};
use libfat::{Attributes, Error, FatKind, MountOptions, OpenOptions, SeekFrom, Volume, Volumes};

const ALL: [Format; 6] = [
    Format::FAT12,
    Format::FAT16,
    Format::FAT32,
    Format { start: 63, sectors_per_cluster: 128, clusters: 60, ..Format::FAT12 },
    Format { start: 2048, sectors_per_cluster: 8, clusters: 4090, tables: 1, ..Format::FAT16 },
    Format { start: 1, sectors_per_cluster: 4, clusters: 300, ..Format::FAT32 },
];

fn volume(format: Format) -> (Disk, Volume<Disk>) {
    let disk = Disk::new(format.image());
    disk.restrict(format.start..format.start + format.sectors());
    let volume = Volume::mount(disk.clone(), &OPTIONS).unwrap();
    (disk, volume)
}

fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i ^ i >> 8) as u8).collect()
}

fn names(volume: &Volume<Disk>, path: &str) -> Vec<String> {
    volume.read_dir(path).unwrap().map(|entry| entry.unwrap().name).collect()
}

#[test]
fn files_survive_a_remount() {
    for format in ALL {
        let (disk, volume) = volume(format);
        assert_eq!(volume.kind(), format.kind);
        let content = pattern(100_000);
        volume.create_dir("/Saved Games").unwrap();
        volume.create_dir("/Saved Games/deeper").unwrap();
        volume.write("/Saved Games/deeper/A long name with spaces.data", &content).unwrap();
        volume.write("/SHORT.TXT", b"text").unwrap();
        volume.write("/höhe.ß", b"").unwrap();
        volume.unmount().unwrap();
        format.check_all(&disk.image());

        let volume = Volume::mount(disk.clone(), &OPTIONS).unwrap();
        assert_eq!(names(&volume, "/"), ["Saved Games", "SHORT.TXT", "höhe.ß"]);
        assert_eq!(names(&volume, "saved games/DEEPER"), ["A long name with spaces.data"]);
        let path = "saved games//deeper/../DEEPER/a LONG name with spaces.data";
        assert_eq!(volume.read(path).unwrap(), content);
        assert_eq!(volume.read("/SAVEDG~1/deeper/ALONGN~1.DAT").unwrap(), content);
        let metadata = volume.metadata("short.txt").unwrap();
        assert_eq!((metadata.size, metadata.attributes), (4, Attributes::ARCHIVE));
        assert_eq!(metadata.modified, clock());
        assert_eq!(volume.metadata("höhe.ß").unwrap().first_cluster, 0);
    }
}

#[test]
fn space_comes_back() {
    for format in ALL {
        let (disk, volume) = volume(format);
        let before = volume.space().unwrap();
        assert_eq!(before.clusters, format.clusters);
        volume.create_dir("dir").unwrap();
        volume.write("dir/file", &pattern(70_000)).unwrap();
        let used = 1 + 70_000_u32.div_ceil(before.cluster_size);
        assert_eq!(volume.space().unwrap().free_clusters, before.free_clusters - used);
        assert_eq!(volume.remove_dir("dir"), Err(Error::DirectoryNotEmpty));
        assert_eq!(volume.remove_file("dir"), Err(Error::IsADirectory));
        assert_eq!(volume.remove_dir("dir/file"), Err(Error::NotADirectory));
        volume.remove_file("dir/file").unwrap();
        volume.remove_dir("dir").unwrap();
        assert_eq!(volume.space().unwrap(), before);
        assert_eq!(volume.metadata("dir"), Err(Error::NotFound));
        volume.unmount().unwrap();
        format.check_all(&disk.image());
    }
}

#[test]
fn a_full_volume_takes_what_fits() {
    let (disk, volume) = volume(Format::FAT12);
    let free = volume.space().unwrap().free() as usize;
    let mut file = volume.open("big", &OpenOptions::new().write(true).create(true)).unwrap();
    assert_eq!(file.write(&pattern(free + 1000)), Ok(free));
    assert_eq!(file.write(b"more"), Err(Error::NoSpace));
    file.close().unwrap();
    assert_eq!(volume.create_dir("dir"), Err(Error::NoSpace));
    assert!(volume.read("big").unwrap() == pattern(free));
    volume.write("empty", b"").unwrap();
    let mut empty = volume.open("empty", &OpenOptions::new().write(true)).unwrap();
    assert_eq!(empty.set_len(1), Err(Error::NoSpace));
    assert_eq!(empty.len(), Ok(0));
    drop(empty);
    volume.unmount().unwrap();
    Format::FAT12.check_all(&disk.image());
}

#[test]
fn directories_grow() {
    for format in ALL {
        let (disk, volume) = volume(format);
        volume.create_dir("many").unwrap();
        for i in 0..150 {
            volume.write(&format!("many/a file with number {i}"), &[]).unwrap();
        }
        assert_eq!(names(&volume, "many").len(), 150);
        for i in (0..150).step_by(2) {
            volume.remove_file(&format!("many/A FILE WITH NUMBER {i}")).unwrap();
        }
        assert_eq!(names(&volume, "many").len(), 75);
        volume.unmount().unwrap();
        format.check_all(&disk.image());
    }
}

#[test]
fn the_fixed_root_directory_fills_up() {
    let (disk, volume) = volume(Format::FAT12);
    let count = Format::FAT12.root_entries;
    for i in 0..count {
        volume.write(&format!("{i}"), &[]).unwrap();
    }
    assert_eq!(volume.write("one more", &[]), Err(Error::NoSpace));
    assert_eq!(names(&volume, "/").len(), count as usize);
    volume.unmount().unwrap();
    Format::FAT12.check_all(&disk.image());
}

#[test]
fn a_file_has_a_position() {
    let (disk, volume) = volume(Format::FAT32);
    let options = OpenOptions::new().read(true).write(true).create_new(true);
    let mut file = volume.open("file", &options).unwrap();
    file.write_all(&pattern(3000)).unwrap();
    assert_eq!(file.seek(SeekFrom::Current(-1000)), Ok(2000));
    file.write_all(&[7; 10]).unwrap();
    assert_eq!(file.seek(SeekFrom::Start(0)), Ok(0));
    assert_eq!(file.seek(SeekFrom::Current(-1)), Err(Error::InvalidInput));
    let mut content = Vec::new();
    assert_eq!(file.read_to_end(&mut content), Ok(3000));
    let mut expected = pattern(3000);
    expected[2000..2010].fill(7);
    assert_eq!(content, expected);

    // The gap is filled with zeros.
    assert_eq!(file.seek(SeekFrom::End(2000)), Ok(5000));
    assert_eq!(file.read(&mut [0; 4]), Ok(0));
    file.write_all(b"end").unwrap();
    file.set_len(5002).unwrap();
    expected.resize(5000, 0);
    expected.extend(b"en");
    assert_eq!(volume.read("file").unwrap(), expected);
    file.set_len(100).unwrap();
    file.set_len(700).unwrap();
    expected.truncate(100);
    expected.resize(700, 0);
    assert_eq!(volume.read("file").unwrap(), expected);
    drop(file);
    assert!(matches!(volume.open("file", &options), Err(Error::AlreadyExists)));
    volume.unmount().unwrap();
    Format::FAT32.check_all(&disk.image());
}

#[test]
fn appended_data_goes_to_the_end() {
    let (_, volume) = volume(Format::FAT16);
    let append = OpenOptions::new().read(true).append(true).create(true);
    let mut first = volume.open("log", &append).unwrap();
    let mut second = volume.open("log", &append).unwrap();
    first.write_all(b"one ").unwrap();
    second.write_all(b"two ").unwrap();
    first.write_all(b"three").unwrap();
    let mut content = Vec::new();
    first.read_to_end(&mut content).unwrap();
    assert_eq!(content, b"one two three");
}

#[test]
fn modes_are_respected() {
    let (_, volume) = volume(Format::FAT16);
    let read = OpenOptions::new().read(true);
    let write = OpenOptions::new().write(true);
    assert!(matches!(volume.open("file", &read), Err(Error::NotFound)));
    assert!(matches!(volume.open("file", &write), Err(Error::NotFound)));
    volume.write("file", b"content").unwrap();
    assert!(matches!(volume.open("file", &OpenOptions::new()), Err(Error::InvalidInput)));
    assert_eq!(volume.open("file", &read).unwrap().write(b"x"), Err(Error::WrongMode));
    assert_eq!(volume.open("file", &read).unwrap().set_len(0), Err(Error::WrongMode));

    volume.set_attributes("file", Attributes::READ_ONLY | Attributes::DIRECTORY).unwrap();
    assert_eq!(volume.metadata("file").unwrap().attributes, Attributes::READ_ONLY);
    assert!(matches!(volume.open("file", &write), Err(Error::ReadOnly)));
    assert_eq!(volume.read("file").unwrap(), b"content");
    assert_eq!(volume.set_attributes("/", Attributes::HIDDEN), Err(Error::InvalidInput));
}

#[test]
fn a_read_only_volume_is_never_written() {
    let format = Format::FAT32;
    let disk = Disk::new(format.image());
    Volume::mount(disk.clone(), &OPTIONS).unwrap().write("file", b"content").unwrap();
    disk.restrict(0..0);
    let volume = Volume::mount(disk, &MountOptions { read_only: true, ..OPTIONS }).unwrap();
    assert!(volume.is_read_only());
    assert_eq!(volume.read("file").unwrap(), b"content");
    volume.space().unwrap();
    assert_eq!(volume.write("file", b""), Err(Error::ReadOnly));
    assert_eq!(volume.write("new", b""), Err(Error::ReadOnly));
    assert_eq!(volume.create_dir("new"), Err(Error::ReadOnly));
    assert_eq!(volume.remove_file("file"), Err(Error::ReadOnly));
    assert_eq!(volume.rename("file", "new"), Err(Error::ReadOnly));
    assert_eq!(volume.set_attributes("file", Attributes::HIDDEN), Err(Error::ReadOnly));
    volume.unmount().unwrap();
}

#[test]
fn renamed_files_and_directories_keep_their_content() {
    for format in ALL {
        let (disk, volume) = volume(format);
        volume.create_dir("a").unwrap();
        volume.create_dir("a/b").unwrap();
        volume.create_dir("c").unwrap();
        volume.write("a/b/file", b"content").unwrap();
        assert_eq!(volume.rename("a", "a/b/a"), Err(Error::InvalidInput));
        assert_eq!(volume.rename("a", "C"), Err(Error::AlreadyExists));
        assert_eq!(volume.rename("nothing", "d"), Err(Error::NotFound));
        assert_eq!(volume.rename("/", "d"), Err(Error::InvalidInput));

        // Open files and the current directory move along.
        let mut file = volume.open("a/b/file", &OpenOptions::new().append(true)).unwrap();
        volume.set_current_dir("a/b").unwrap();
        volume.rename("/a/b", "/c/the moved directory").unwrap();
        volume.rename("file", "../renamed").unwrap();
        file.write_all(b" and more").unwrap();
        file.close().unwrap();
        assert_eq!(names(&volume, ".."), ["the moved directory", "renamed"]);
        assert_eq!(volume.read("../../c/renamed").unwrap(), b"content and more");
        assert_eq!(names(&volume, "/a"), [""; 0]);
        volume.unmount().unwrap();
        format.check_all(&disk.image());
    }
}

#[test]
fn what_is_in_use_stays() {
    let (_, volume) = volume(Format::FAT12);
    volume.create_dir("dir").unwrap();
    volume.write("dir/file", b"").unwrap();
    let file = volume.open("dir/file", &OpenOptions::new().read(true)).unwrap();
    assert_eq!(volume.remove_file("dir/file"), Err(Error::InUse));
    drop(file);
    volume.remove_file("dir/file").unwrap();
    let mut listing = volume.read_dir("dir").unwrap();
    assert_eq!(volume.remove_dir("dir"), Err(Error::InUse));
    assert!(listing.next().is_none());
    drop(listing);
    volume.set_current_dir("dir").unwrap();
    assert_eq!(volume.remove_dir("/dir"), Err(Error::InUse));
    assert_eq!(volume.remove_dir("."), Err(Error::InvalidInput));
    volume.set_current_dir("..").unwrap();
    volume.remove_dir("dir").unwrap();
    assert_eq!(volume.remove_dir("/"), Err(Error::InvalidInput));
}

#[test]
fn names_are_checked() {
    let (_, volume) = volume(Format::FAT32);
    for name in ["a:b", "a*", "?", "a\\b", "a\"", "<", ">", "|", "a\u{7}", "...", " "] {
        assert_eq!(volume.write(name, b""), Err(Error::InvalidName), "{name:?}");
    }
    assert_eq!(volume.write(&"x".repeat(256), b""), Err(Error::InvalidName));
    volume.write(&"x".repeat(255), b"").unwrap();
    volume.write("dots and spaces . .", b"").unwrap();
    volume.metadata("dots and spaces.").unwrap();
    assert_eq!(names(&volume, "/"), ["x".repeat(255), "dots and spaces".into()]);
    assert_eq!(volume.write("missing/file", b""), Err(Error::NotFound));
    assert_eq!(volume.write("dots and spaces/file", b""), Err(Error::NotADirectory));
    assert_eq!(volume.write("file/", b""), Err(Error::IsADirectory));
}

#[test]
fn all_tables_and_reserved_bits_are_kept() {
    let format = Format { tables: 3, ..Format::FAT32 };
    let mut image = format.image();
    let table = 32 * SECTOR;
    let size = (902 * 4_usize).div_ceil(SECTOR) * SECTOR;
    for copy in 0..3 {
        for cluster in 3..902 {
            image[table + copy * size + cluster * 4 + 3] = 0xa0;
        }
    }
    let disk = Disk::new(image);
    let volume = Volume::mount(disk.clone(), &OPTIONS).unwrap();
    volume.write("file", &pattern(5000)).unwrap();
    volume.remove_file("file").unwrap();
    volume.write("file", &pattern(900)).unwrap();
    volume.unmount().unwrap();
    format.check_all(&disk.image());
    let image = disk.image();
    assert!((3..902).all(|cluster| image[table + cluster * 4 + 3] & 0xf0 == 0xa0));
}

#[test]
fn only_the_active_table_changes() {
    let format = Format::FAT32;
    let mut image = format.image();
    image[0x28] = 0x81;
    let disk = Disk::new(image.clone());
    let volume = Volume::mount(disk.clone(), &OPTIONS).unwrap();
    volume.write("file", &pattern(5000)).unwrap();
    volume.unmount().unwrap();
    let first = 32 * SECTOR..32 * SECTOR + 902 * 4;
    assert!(disk.image()[first.clone()] == image[first]);
    let volume = Volume::mount(disk, &OPTIONS).unwrap();
    assert_eq!(volume.read("file").unwrap(), pattern(5000));
}

#[test]
fn labels_are_read() {
    let format = Format::FAT16;
    let mut image = format.image();
    let volume = Volume::mount(image.clone(), &OPTIONS).unwrap();
    assert_eq!(volume.label().unwrap(), "BOOT LABEL");
    let root = (format.sectors() - format.clusters - format.root_entries / 16) as usize * SECTOR;
    image[root..][..12].copy_from_slice(b"MY CARD    \x08");
    let volume = Volume::mount(image, &OPTIONS).unwrap();
    assert_eq!(volume.label().unwrap(), "MY CARD");
    assert!(volume.read_dir("/").unwrap().next().is_none());
}

#[test]
fn several_volumes_have_names() {
    let mut volumes = Volumes::new();
    assert_eq!(volumes.read("file"), Err(Error::NoVolume));
    for (name, format) in [("sd", Format::FAT32), ("usb", Format::FAT16), ("fat", Format::FAT12)] {
        volumes.mount(name, Disk::new(format.image()), &OPTIONS).unwrap();
    }
    let again = volumes.mount("sd", Disk::new(Format::FAT12.image()), &OPTIONS);
    assert_eq!(again, Err(Error::AlreadyExists));
    assert_eq!(volumes.iter().map(|(name, _)| name).collect::<Vec<_>>(), ["sd", "usb", "fat"]);
    volumes.write("file", b"on sd").unwrap();
    volumes.create_dir("usb:/dir").unwrap();
    volumes.write("usb:/dir/file", b"on usb").unwrap();
    assert_eq!(volumes.rename("usb:/dir/file", "sd:/other"), Err(Error::CrossesVolumes));
    volumes.set_current_dir("usb:/dir").unwrap();
    assert_eq!(volumes.read("file").unwrap(), b"on usb");
    assert_eq!(volumes.read("sd:file").unwrap(), b"on sd");
    assert_eq!(volumes.get("usb").unwrap().kind(), FatKind::Fat16);
    volumes.unmount("sd").unwrap();
    assert_eq!(volumes.read("file").unwrap(), b"on usb");
    assert_eq!(volumes.unmount("sd"), Err(Error::NoVolume));
    volumes.unmount("usb").unwrap();
    assert_eq!(volumes.read("file"), Err(Error::NotFound));
}
