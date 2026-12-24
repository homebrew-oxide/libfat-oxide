// SPDX-License-Identifier: BSD-3-Clause

//! Writes, lists, reads and deletes files on the first card or disk. Without one it uses a small
//! disk in memory. The last line is "files: ok" if all is well.

#![cfg_attr(target_arch = "powerpc", no_std, no_main)]

extern crate alloc;

use alloc::string::String;
use alloc::vec::Vec;
use alloc::{format, vec};
use core::fmt;

use ogc::console;
use ogc::fs::{self, File, OpenOptions};
use ogc::video::{self, Framebuffer};
use ogc::{println, reportln, system};

#[cfg(target_arch = "powerpc")]
ogc::entry!(main);

/// Prints a line on the screen and in the log.
fn show(line: fmt::Arguments<'_>) {
    println!("{line}");
    reportln!("{line}");
}

/// An empty FAT12 volume with 61 KB of space.
fn memory_disk() -> Vec<u8> {
    let mut disk = vec![0; 128 * 512];
    // 512 bytes per sector and cluster, 1 reserved sector, 2 tables.
    disk[11..17].copy_from_slice(&[0, 2, 1, 1, 0, 2]);
    // 32 root entries, 128 sectors, a fixed disk, 1 sector per table.
    disk[17..24].copy_from_slice(&[32, 0, 128, 0, 0xf8, 1, 0]);
    disk[54..62].copy_from_slice(b"FAT12   ");
    disk[510..512].copy_from_slice(&[0x55, 0xaa]);
    for table in [512, 1024] {
        disk[table..table + 3].copy_from_slice(&[0xf8, 0xff, 0xff]);
    }
    disk
}

fn use_files(volume: &str) -> fs::Result<bool> {
    let directory = format!("{volume}:/libfat example");
    let (first, second) = (format!("{directory}/greeting.txt"), format!("{directory}/numbers.bin"));
    let numbers: Vec<u8> = (0..20_000u32).map(|i| (i ^ i >> 8) as u8).collect();

    fs::create_dir(&directory)?;
    fs::write(&first, b"Hello")?;
    fs::write(&second, &numbers)?;
    let mut file = File::open_with(&first, OpenOptions { append: true, ..OpenOptions::default() })?;
    file.write_all(b" from Rust")?;
    file.close()?;
    fs::rename(&first, &format!("{directory}/A greeting from Rust.txt"))?;

    let entries = fs::read_dir(&directory)?;
    for entry in &entries {
        show(format_args!("{:>6} {}", entry.metadata.size, entry.name));
    }
    let text = fs::read(&format!("{directory}/A greeting from Rust.txt"))?;
    show(format_args!("{}", String::from_utf8_lossy(&text)));
    let is_same = text == b"Hello from Rust" && fs::read(&second)? == numbers;

    for entry in &entries {
        fs::remove_file(&format!("{directory}/{}", entry.name))?;
    }
    let is_empty = fs::read_dir(&directory)?.is_empty();
    fs::remove_dir(&directory)?;
    let space = fs::space(&format!("{volume}:/"))?;
    show(format_args!("{} of {} KB free", space.free / 1024, space.total / 1024));
    libfat_ogc::unmount(volume)?;
    Ok(is_same && is_empty && entries.len() == 2)
}

fn main() {
    video::init();
    let mode = video::preferred_mode();
    let framebuffer = Framebuffer::new(&mode);
    video::configure(&mode);
    video::set_next_framebuffer(&framebuffer);
    console::init(framebuffer, 20, 20);
    video::set_black(false);
    video::flush();
    video::wait_vsync();
    // Televisions hide the first lines.
    println!("\n\n");

    let volumes = libfat_ogc::mount_all();
    show(format_args!("volumes: {volumes:?}"));
    let result = match volumes.first() {
        Some(name) => use_files(name),
        None => libfat_ogc::mount("ram", memory_disk(), &libfat_ogc::OPTIONS)
            .and_then(|()| use_files("ram")),
    };
    match result {
        Ok(true) => show(format_args!("files: ok")),
        Ok(false) => show(format_args!("files: the content is wrong")),
        Err(error) => show(format_args!("files: {error}")),
    }

    while system::main_loop() {
        video::wait_vsync();
    }
}
