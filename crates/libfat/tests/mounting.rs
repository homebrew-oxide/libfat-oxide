// SPDX-License-Identifier: BSD-3-Clause

mod common;

use common::{Format, OPTIONS, SECTOR};
use libfat::{BlockDevice, DeviceError, Error, FatKind, MountOptions, Volume, partitions};

/// Writes an entry of a partition table.
fn put(image: &mut [u8], sector: u32, index: usize, kind: u8, start: u32, sectors: u32) {
    let table = &mut image[sector as usize * SECTOR..][..SECTOR];
    let entry = &mut table[0x1be + index * 16..][..16];
    entry[4] = kind;
    entry[8..12].copy_from_slice(&start.to_le_bytes());
    entry[12..].copy_from_slice(&sectors.to_le_bytes());
    table[0x1fe..].copy_from_slice(&[0x55, 0xaa]);
}

/// A primary partition without a file system, and two logical ones.
fn disk_with_logical_partitions() -> (Vec<u8>, [u32; 3]) {
    let (first, second) = (Format::FAT12, Format::FAT16);
    let starts = [100, 210, 210 + first.sectors() + 20];
    let mut image = vec![0; starts[2] as usize * SECTOR];
    image[starts[1] as usize * SECTOR..][..first.sectors() as usize * SECTOR]
        .copy_from_slice(&first.image());
    image.extend(second.image());
    put(&mut image, 0, 0, 0x83, starts[0], 50);
    put(&mut image, 0, 1, 0x0f, 200, 10_000);
    put(&mut image, 200, 0, 0x01, 10, first.sectors());
    put(&mut image, 200, 1, 0x05, starts[2] - 201, second.sectors() + 1);
    put(&mut image, starts[2] - 1, 0, 0x06, 1, second.sectors());
    (image, starts)
}

#[test]
fn logical_partitions_are_found() {
    let (mut image, starts) = disk_with_logical_partitions();
    let found = partitions(&mut image).unwrap();
    assert_eq!(found.iter().map(|p| p.start).collect::<Vec<_>>(), starts);
    assert_eq!(found.iter().map(|p| p.kind).collect::<Vec<_>>(), [0x83, 0x01, 0x06]);
    assert_eq!(Volume::mount(image.clone(), &OPTIONS).unwrap().kind(), FatKind::Fat12);
    let kinds = starts.map(|start| {
        let options = MountOptions { start_sector: Some(start), ..OPTIONS };
        Volume::mount(image.clone(), &options).map(|volume| volume.kind())
    });
    assert_eq!(kinds, [Err(Error::NoFileSystem), Ok(FatKind::Fat12), Ok(FatKind::Fat16)]);
}

#[test]
fn a_list_of_partitions_that_leads_back_ends() {
    let (mut image, _) = disk_with_logical_partitions();
    put(&mut image, 200, 1, 0x05, 0, 100);
    assert_eq!(partitions(&mut image).unwrap().len(), 65);
}

#[test]
fn devices_without_a_volume_are_refused() {
    let mount = |image: Vec<u8>| Volume::mount(image, &OPTIONS).map(drop);
    assert_eq!(mount(vec![]), Err(Error::Device));
    assert_eq!(mount(vec![0; 100 * SECTOR]), Err(Error::NoFileSystem));
    assert_eq!(mount(vec![0xff; 100 * SECTOR]), Err(Error::NoFileSystem));
}

#[test]
fn boot_sectors_that_make_no_sense_are_refused() {
    let format = Format::FAT32;
    let good = format.image();
    assert!(Volume::mount(good.clone(), &OPTIONS).is_ok());
    let changes: [(usize, &[u8]); 9] = [
        (0x0b, &[1, 2]),
        (0x0b, &[0, 0x20]),
        (0x0d, &[0]),
        (0x0d, &[3]),
        (0x0e, &[0, 0]),
        (0x10, &[0]),
        (0x20, &[0, 0, 0, 0]),
        (0x24, &[0xff, 0xff, 0xff, 0xff]),
        (0x2c, &[1, 0, 0, 0]),
    ];
    for (at, bytes) in changes {
        let mut image = good.clone();
        image[at..at + bytes.len()].copy_from_slice(bytes);
        let result = Volume::mount(image, &OPTIONS).map(drop);
        assert_eq!(result, Err(Error::NoFileSystem), "{at:#x}");
    }
}

#[test]
fn wrong_free_space_information_is_not_used() {
    let format = Format::FAT32;
    for (at, value) in [(0x1e8, 0_u32), (0x1e8, 5000), (0x1e8, u32::MAX), (0, 0)] {
        let mut image = format.image();
        image[SECTOR + at..][..4].copy_from_slice(&value.to_le_bytes());
        let volume = Volume::mount(image, &OPTIONS).unwrap();
        assert_eq!(volume.space().unwrap().free_clusters, format.clusters - 1);
    }
}

/// An image on a device with other sectors than 512 bytes.
struct Sectors(usize, Vec<u8>);

impl BlockDevice for &mut Sectors {
    fn sector_size(&self) -> usize {
        self.0
    }

    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), DeviceError> {
        assert_eq!(buffer.len() % self.0, 0);
        let start = sector as usize * self.0;
        buffer.copy_from_slice(self.1.get(start..start + buffer.len()).ok_or(DeviceError)?);
        Ok(())
    }

    fn write(&mut self, sector: u32, data: &[u8]) -> Result<(), DeviceError> {
        assert_eq!(data.len() % self.0, 0);
        self.1[sector as usize * self.0..][..data.len()].copy_from_slice(data);
        Ok(())
    }
}

#[test]
fn sectors_have_up_to_4096_bytes() {
    // One table, 128 root entries and 97 clusters of one sector.
    let mut empty = vec![0; 100 * 4096];
    empty[11..17].copy_from_slice(&[0, 16, 1, 1, 0, 1]);
    empty[17..24].copy_from_slice(&[128, 0, 100, 0, 0xf8, 1, 0]);
    empty[54..62].copy_from_slice(b"FAT12   ");
    empty[510..512].copy_from_slice(&[0x55, 0xaa]);
    empty[4096..4099].copy_from_slice(&[0xf8, 0xff, 0xff]);

    let content: Vec<u8> = (0..50_000u32).map(|i| (i ^ i >> 8) as u8).collect();
    let images = [512, 1024, 2048, 4096].map(|size| {
        let mut disk = Sectors(size, empty.clone());
        let volume = Volume::mount(&mut disk, &OPTIONS).unwrap();
        volume.create_dir("dir").unwrap();
        volume.write("dir/A long name", &content).unwrap();
        volume.write("small", b"text").unwrap();
        volume.unmount().unwrap();
        let volume = Volume::mount(&mut disk, &OPTIONS).unwrap();
        assert_eq!(volume.read("dir/A long name").unwrap(), content);
        assert_eq!(volume.read("small").unwrap(), b"text");
        assert_eq!(volume.space().unwrap().free_clusters, 97 - 1 - 13 - 1);
        drop(volume);
        disk.1
    });
    assert!(images.iter().all(|image| *image == images[0]));

    for size in [0, 100, 256, 768, 8192] {
        let result = Volume::mount(&mut Sectors(size, empty.clone()), &OPTIONS).map(drop);
        assert_eq!(result, Err(Error::Device), "{size}");
    }
}
