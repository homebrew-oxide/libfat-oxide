// SPDX-License-Identifier: BSD-3-Clause

//! Interruptions, broken devices and broken volumes.

mod common;

use common::{Disk, Format, OPTIONS, Random, SECTOR};
use libfat::{Attributes, BlockDevice, DirEntry, Error, MountOptions, OpenOptions, Result, Volume};

const FORMATS: [Format; 4] = [
    Format { clusters: 120, start: 2, ..Format::FAT12 },
    Format { clusters: 4085, start: 2, ..Format::FAT16 },
    Format { clusters: 300, start: 2, ..Format::FAT32 },
    Format { clusters: 40, sectors_per_cluster: 4, start: 2, ..Format::FAT32 },
];

fn everything(volume: &Volume<Disk>) -> Result {
    volume.create_dir("directory")?;
    for i in 0..12 {
        volume.write(&format!("directory/file number {i}"), &[i; 700])?;
    }
    let mut file = volume.open("file", &OpenOptions::new().write(true).create(true))?;
    file.write_all(&[1; 5000])?;
    file.sync()?;
    volume.remove_file("directory/file number 3")?;
    file.write_all(&[2; 5000])?;
    file.set_len(600)?;
    file.set_len(9000)?;
    file.close()?;
    volume.create_dir("directory/another")?;
    volume.write("directory/another/one", &[3; 2000])?;
    volume.remove_file("directory/another/one")?;
    volume.remove_dir("directory/another")?;
    volume.set_attributes("file", Attributes::HIDDEN)?;
    volume.write("file", &[4; 4000])?;
    volume.sync()
}

/// Calls a function with the image after every sector that the operations write.
fn interrupt(
    mut image: Vec<u8>,
    operations: impl FnOnce(&Volume<Disk>) -> Result,
    mut look: impl FnMut(&Vec<u8>),
) {
    let disk = Disk::new(image.clone());
    operations(&Volume::mount(disk.clone(), &OPTIONS).unwrap()).unwrap();
    for write in &disk.0.borrow().writes {
        for (sector, data) in (write.sector..).zip(write.data.as_chunks::<SECTOR>().0) {
            image.write(sector, data).unwrap();
            look(&image);
        }
    }
}

#[test]
fn an_interruption_only_wastes_space() {
    for format in FORMATS {
        interrupt(format.image(), everything, |image| {
            format.check(image).unwrap();
        });
    }
}

#[test]
fn chains_grow_from_their_end() {
    let format = FORMATS[1];
    let mut image = format.image();
    // Entries of the table that follow each other are in different sectors.
    let volume = Volume::mount(&mut image, &OPTIONS).unwrap();
    volume.write("filler", &[1; 250 * SECTOR]).unwrap();
    volume.write("file", &[2; SECTOR]).unwrap();
    volume.unmount().unwrap();
    let extend = |volume: &Volume<Disk>| {
        volume.open("file", &OpenOptions::new().append(true))?.write_all(&[2; 20 * SECTOR])
    };
    interrupt(image, extend, |image| {
        format.check(image).unwrap();
    });
}

#[test]
fn a_file_has_its_content_before_its_size() {
    let format = FORMATS[0];
    let mut image = format.image();
    let volume = Volume::mount(&mut image, &OPTIONS).unwrap();
    volume.create_dir("directory").unwrap();
    volume.unmount().unwrap();
    let write = |volume: &Volume<Disk>| volume.write("directory/file", b"content");
    interrupt(image, write, |image| {
        let volume = Volume::mount(image.clone(), &OPTIONS).unwrap();
        let content = volume.read("directory/file").unwrap_or_default();
        assert!([&b""[..], b"content"].contains(&&content[..]), "{content:?}");
    });
}

#[test]
fn an_interrupted_rename_keeps_the_file() {
    let mut image = FORMATS[0].image();
    let volume = Volume::mount(&mut image, &OPTIONS).unwrap();
    volume.create_dir("from here").unwrap();
    volume.create_dir("to there").unwrap();
    volume.write("from here/the file", b"content").unwrap();
    volume.unmount().unwrap();
    let paths = ["from here/the file", "to there/the file"];
    let rename = |volume: &Volume<Disk>| volume.rename(paths[0], paths[1]);
    interrupt(image, rename, |image| {
        let volume = Volume::mount(image.clone(), &OPTIONS).unwrap();
        assert!(paths.iter().any(|path| volume.read(path).is_ok_and(|c| c == b"content")));
    });
}

#[test]
fn a_broken_device_gives_errors() {
    for format in FORMATS {
        let disk = Disk::new(format.image());
        everything(&Volume::mount(disk.clone(), &OPTIONS).unwrap()).unwrap();
        let transfers = disk.0.borrow().writes.len() + disk.0.borrow().reads;
        for left in 0..transfers {
            let disk = Disk::new(format.image());
            disk.restrict(format.start..format.start + format.sectors());
            disk.fail_after(Some(left));
            let result = Volume::mount(disk.clone(), &OPTIONS).and_then(|volume| {
                let result = everything(&volume);
                // The device works again before the volume writes the rest.
                disk.fail_after(None);
                volume.sync()?;
                result
            });
            assert!(matches!(result, Err(Error::Device) | Ok(())), "{result:?}");
            format.check(&disk.image()).unwrap();
        }
    }
}

/// Uses everything that can be found, whatever the result is.
fn explore(volume: &Volume<Disk>, path: &str, depth: u32) {
    let _ = volume.label();
    let _ = volume.space();
    let Ok(listing) = volume.read_dir(path) else { return };
    let entries: Vec<DirEntry> = listing.take(40).filter_map(Result::ok).collect();
    for (i, entry) in entries.iter().enumerate() {
        let path = format!("{path}/{}", entry.name);
        if entry.metadata.is_dir() && depth < 3 {
            explore(volume, &path, depth + 1);
            let _ = volume.write(&format!("{path}/a new file"), &[5; 1500]);
            let _ = volume.rename(&path, &format!("/moved {i}"));
            let _ = volume.remove_dir(&path);
            continue;
        }
        let options = OpenOptions::new().read(true).write(true);
        if let Ok(mut file) = volume.open(&path, &options) {
            let _ = file.read(&mut vec![0; 20_000]);
            let _ = file.set_len(1000);
            let _ = file.write(&[6; 3000]);
        }
        let _ = match i % 3 {
            0 => volume.remove_file(&path),
            1 => volume.rename(&path, &format!("{path} renamed")),
            _ => volume.write(&path, &[7; 100]),
        };
    }
}

#[test]
fn a_damaged_volume_never_does_harm() {
    let mut random = Random(0x1234_5678_9abc_def1);
    for format in FORMATS {
        let disk = Disk::new(format.image());
        everything(&Volume::mount(disk.clone(), &OPTIONS).unwrap()).unwrap();
        let good = disk.image();
        // Everything that is not the content of a file.
        let end = (format.start + format.sectors()) as usize * SECTOR;
        let end = end.min((format.start as usize + 80) * SECTOR);
        for _ in 0..400 {
            let mut image = good.clone();
            for _ in 0..1 + random.below(20) {
                let start = format.start as usize * SECTOR;
                let at = start + random.below((end - start) as u32) as usize;
                image[at] = random.next() as u8;
            }
            let disk = Disk::new(image);
            let options = MountOptions { start_sector: Some(format.start), ..OPTIONS };
            if let Ok(volume) = Volume::mount(disk.clone(), &options) {
                explore(&volume, "", 0);
            }
            let state = disk.0.borrow();
            let first = state.writes.iter().map(|write| write.sector).min();
            assert!(first.is_none_or(|first| first >= format.start));
            assert!(state.reads < 200_000);
        }
    }
}

#[test]
fn chains_that_lead_back_end() {
    let format = Format::FAT32;
    let disk = Disk::new(format.image());
    let volume = Volume::mount(disk.clone(), &OPTIONS).unwrap();
    volume.create_dir("directory").unwrap();
    volume.write("file", &[1; 2000]).unwrap();
    let directory = volume.metadata("directory").unwrap().first_cluster;
    let file = volume.metadata("file").unwrap().first_cluster;
    volume.unmount().unwrap();

    let mut image = disk.image();
    let entry = |cluster: u32| 32 * SECTOR + cluster as usize * 4;
    image[entry(directory)..][..4].copy_from_slice(&directory.to_le_bytes());
    image[entry(file + 1)..][..4].copy_from_slice(&file.to_le_bytes());
    // The directory has no entry that ends it.
    let data = (format.sectors() - format.clusters + directory - 2) as usize * SECTOR;
    for i in 2..16 {
        let name = format!("FILE{i:02}     ");
        image[data + i * 32..][..11].copy_from_slice(name.as_bytes());
    }
    let volume = Volume::mount(Disk::new(image), &OPTIONS).unwrap();
    assert_eq!(volume.metadata("directory/missing"), Err(Error::Corrupted));
    assert_eq!(volume.write("directory/new", b""), Err(Error::Corrupted));
    let mut listing = volume.read_dir("directory").unwrap();
    assert_eq!(listing.find_map(Result::err), Some(Error::Corrupted));
    assert!(listing.next().is_none());
    volume.remove_file("file").unwrap();
}
