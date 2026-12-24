// SPDX-License-Identifier: BSD-3-Clause

//! Writes, lists, reads and deletes files on the first card. The last line is "files: ok" if all is
//! well.

#![no_std]
#![no_main]

extern crate alloc;

use alloc::format;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use core::fmt;

use libfat_nds::Volumes;
use libfat_nds::libfat::{OpenOptions, Result};
use nds::calico::{pm, thread};
use nds::console::{self, Console, DebugDevice};
use nds::vram::Banks;
use nds::{eprintln, println};

nds::entry!(main);

/// Prints a line on the screen and in the log.
fn show(line: fmt::Arguments<'_>) {
    println!("{line}");
    eprintln!("{line}");
}

fn use_files(volumes: &Volumes, name: &str) -> Result<bool> {
    let directory = format!("{name}:/libfat example");
    let (first, second) = (format!("{directory}/greeting.txt"), format!("{directory}/numbers.bin"));
    let numbers: Vec<u8> = (0..20_000u32).map(|i| (i ^ i >> 8) as u8).collect();

    volumes.create_dir(&directory)?;
    volumes.write(&first, b"Hello")?;
    volumes.write(&second, &numbers)?;
    let mut file = volumes.open(&first, &OpenOptions::new().append(true))?;
    file.write_all(b" from Rust")?;
    file.close()?;
    volumes.rename(&first, &format!("{directory}/A greeting from Rust.txt"))?;

    let mut names = Vec::new();
    for entry in volumes.read_dir(&directory)? {
        let entry = entry?;
        show(format_args!("{:>6} {}", entry.metadata.size, entry.name));
        names.push(entry.name);
    }
    let text = volumes.read(&format!("{directory}/A greeting from Rust.txt"))?;
    show(format_args!("{}", String::from_utf8_lossy(&text)));
    let is_same = text == b"Hello from Rust" && volumes.read(&second)? == numbers;

    for name in &names {
        volumes.remove_file(&format!("{directory}/{name}"))?;
    }
    let is_empty = volumes.read_dir(&directory)?.next().is_none();
    volumes.remove_dir(&directory)?;
    let (volume, _) = volumes.resolve(&directory)?;
    let space = volume.space()?;
    show(format_args!("{} of {} MB free", space.free() >> 20, space.total() >> 20));
    volume.sync()?;
    Ok(is_same && is_empty && names.len() == 2)
}

fn main() {
    let banks = Banks::take().unwrap();
    console::select(Some(Console::demo(banks.c.sub_background().leak())));
    console::set_debug_device(DebugDevice::Emulator);

    let volumes = libfat_nds::mount_all();
    let first = volumes.iter().next().map(|(name, _)| name.to_string());
    let result = first.map(|name| {
        show(format_args!("volume: {name}"));
        use_files(&volumes, &name)
    });
    match result {
        Some(Ok(true)) => show(format_args!("files: ok")),
        Some(Ok(false)) => show(format_args!("files: the content is wrong")),
        Some(Err(error)) => show(format_args!("files: {error}")),
        None => show(format_args!("files: there is no card")),
    }

    while pm::main_loop() {
        thread::wait_vblank();
    }
}
