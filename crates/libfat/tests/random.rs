// SPDX-License-Identifier: BSD-3-Clause

//! Compares long sequences of operations with a model in memory.

mod common;

use std::collections::BTreeMap;

use common::{Disk, Format, OPTIONS, Random};
use libfat::{Error, MountOptions, OpenOptions, Volume};

const NAMES: [&str; 12] = [
    "A.TXT",
    "b.txt",
    "a file with a long name.text",
    "a file with another long name.text",
    "Mixed.Case",
    "höhe",
    "日本語の名前.データ",
    "no extension at all, but long",
    ".hidden",
    "x+y.z",
    "ALONGN~1.TEX",
    "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef.0123456789abcdef",
];

/// What should be on the volume. Directories have no content.
type Model = BTreeMap<String, Option<Vec<u8>>>;

fn random_path(random: &mut Random, model: &Model) -> String {
    let mut directories = vec![""];
    directories.extend(model.iter().filter(|(_, c)| c.is_none()).map(|(path, _)| path.as_str()));
    let parent = directories[random.below(directories.len() as u32) as usize];
    format!("{parent}/{}", NAMES[random.below(NAMES.len() as u32) as usize])
}

fn random_data(random: &mut Random, max: u32) -> Vec<u8> {
    let len = random.below(max);
    let start = random.next();
    (0..len).map(|i| (start.wrapping_add(i * 7) >> 3) as u8).collect()
}

fn is_inside(path: &str, directory: &str) -> bool {
    path.strip_prefix(directory).is_some_and(|rest| rest.starts_with('/'))
}

fn children<'m>(model: &'m Model, directory: &str) -> Vec<&'m str> {
    let inside = model.keys().filter(|path| is_inside(path, directory));
    inside.map(|path| &path[directory.len() + 1..]).filter(|rest| !rest.contains('/')).collect()
}

/// Changes a file at a random place, both on the volume and in the model.
fn change(volume: &Volume<Disk>, model: &mut Model, path: &str, random: &mut Random, max: u32) {
    let options = OpenOptions::new().read(true).write(true).create(true);
    let mut file = match (volume.open(path, &options), model.get(path)) {
        (Ok(file), _) => file,
        (Err(error), Some(None)) => return assert_eq!(error, Error::IsADirectory),
        (Err(error), _) => return assert_eq!(error, Error::NoSpace),
    };
    let content = model.entry(path.into()).or_insert(Some(Vec::new())).as_mut().unwrap();
    for _ in 0..1 + random.below(4) {
        if random.below(4) == 0 {
            let len = random.below(max);
            match file.set_len(len) {
                Ok(()) => content.resize(len as usize, 0),
                Err(error) => assert_eq!(error, Error::NoSpace),
            }
        } else {
            let offset = match random.below(3) {
                0 => content.len() as u32,
                1 => random.below(content.len() as u32 + 1),
                _ => random.below(max),
            };
            let data = random_data(random, max);
            file.seek(libfat::SeekFrom::Start(offset)).unwrap();
            match file.write(&data) {
                Ok(count) => {
                    let end = offset as usize + count;
                    if count > 0 {
                        content.resize(content.len().max(end), 0);
                        content[offset as usize..end].copy_from_slice(&data[..count]);
                    }
                    if count < data.len() {
                        assert_eq!(volume.space().unwrap().free_clusters, 0);
                    }
                }
                Err(error) => assert_eq!(error, Error::NoSpace),
            }
        }
        assert_eq!(file.len(), Ok(content.len() as u32));
    }
    if random.below(2) == 0 {
        file.sync().unwrap();
    }
    file.close().unwrap();
}

fn step(volume: &Volume<Disk>, model: &mut Model, random: &mut Random, max: u32) {
    let path = random_path(random, model);
    let known = model.get(&path).cloned();
    match random.below(12) {
        0..5 => change(volume, model, &path, random, max),
        5 => match (volume.create_dir(&path), known) {
            (Ok(()), None) => drop(model.insert(path, None)),
            (result, Some(_)) => assert_eq!(result, Err(Error::AlreadyExists)),
            (result, None) => assert_eq!(result, Err(Error::NoSpace)),
        },
        6 | 7 => match known {
            None => assert_eq!(volume.remove_file(&path), Err(Error::NotFound)),
            Some(None) => {
                let expected = match children(model, &path).is_empty() {
                    true => Ok(()),
                    false => Err(Error::DirectoryNotEmpty),
                };
                assert_eq!(volume.remove_dir(&path), expected);
                if expected.is_ok() {
                    model.remove(&path);
                }
            }
            Some(Some(_)) => {
                volume.remove_file(&path).unwrap();
                model.remove(&path);
            }
        },
        8 | 9 => {
            let to = random_path(random, model);
            let result = volume.rename(&path, &to);
            if known.is_none() {
                return assert_eq!(result, Err(Error::NotFound));
            }
            if model.contains_key(&to) {
                return assert_eq!(result, Err(Error::AlreadyExists));
            }
            if is_inside(&to, &path) {
                return assert_eq!(result, Err(Error::InvalidInput));
            }
            if result.is_err() {
                return assert_eq!(result, Err(Error::NoSpace));
            }
            let moved = model.keys().filter(|p| **p == path || is_inside(p, &path));
            for old in moved.cloned().collect::<Vec<_>>() {
                let content = model.remove(&old).unwrap();
                model.insert(format!("{to}{}", &old[path.len()..]), content);
            }
        }
        10 => match known {
            Some(Some(content)) => assert!(volume.read(&path).unwrap() == content),
            Some(None) => compare_dir(volume, model, &path),
            None => assert_eq!(volume.metadata(&path), Err(Error::NotFound)),
        },
        _ => volume.sync().unwrap(),
    }
}

fn compare_dir(volume: &Volume<Disk>, model: &Model, path: &str) {
    let listing = volume.read_dir(&format!("{path}/")).unwrap();
    let mut names: Vec<_> = listing.map(|entry| entry.unwrap().name).collect();
    names.sort_unstable();
    let mut expected = children(model, path);
    expected.sort_unstable();
    assert_eq!(names, expected);
}

fn compare(volume: &Volume<Disk>, model: &Model) {
    compare_dir(volume, model, "");
    for (path, content) in model {
        match content {
            Some(content) => assert!(volume.read(path).unwrap() == *content, "{path}"),
            None => compare_dir(volume, model, path),
        }
    }
}

fn run(format: Format, options: &MountOptions, steps: u32, max: u32) {
    let disk = Disk::new(format.image());
    disk.restrict(format.start..format.start + format.sectors());
    let mut model = Model::new();
    let mut random = Random(0x9e37_79b9_7f4a_7c15 ^ u64::from(format.clusters));
    for _ in 0..8 {
        let volume = Volume::mount(disk.clone(), options).unwrap();
        compare(&volume, &model);
        for _ in 0..steps {
            step(&volume, &mut model, &mut random, max);
        }
        compare(&volume, &model);
        volume.unmount().unwrap();
        format.check_all(&disk.image());
        disk.0.borrow_mut().writes.clear();
    }
}

const SMALL_CACHE: MountOptions = MountOptions { cache_pages: 2, sectors_per_page: 1, ..OPTIONS };
const LARGE_CACHE: MountOptions = MountOptions { cache_pages: 4, sectors_per_page: 64, ..OPTIONS };

#[test]
fn small_clusters() {
    run(Format::FAT12, &OPTIONS, 250, 20_000);
    run(Format::FAT16, &SMALL_CACHE, 250, 60_000);
    run(Format::FAT32, &LARGE_CACHE, 250, 20_000);
}

#[test]
fn large_clusters() {
    let fat12 = Format { sectors_per_cluster: 128, clusters: 40, start: 63, ..Format::FAT12 };
    run(fat12, &OPTIONS, 150, 300_000);
    let fat16 = Format { sectors_per_cluster: 16, start: 3, ..Format::FAT16 };
    run(fat16, &LARGE_CACHE, 150, 200_000);
    let fat32 = Format { sectors_per_cluster: 64, clusters: 60, start: 8192, ..Format::FAT32 };
    run(fat32, &SMALL_CACHE, 150, 100_000);
}
