# Getting started

This page shows how a program gets to the files on a card or disk. Pick the section for your console.

- [Files on the GameCube and Wii](#files-on-the-gamecube-and-wii)
- [Files on the DS](#files-on-the-ds)
- [Files on other devices](#files-on-other-devices)
- [Keep files safe](#keep-files-safe)

## Files on the GameCube and Wii

1. Set up a project as the [guide of libogc-oxide](https://github.com/homebrew-oxide/libogc-oxide/blob/main/docs/getting-started.md) shows.
2. Clone this repository next to it.
3. Change these parts of `my-app/Cargo.toml`:

   ```toml
   [features]
   # Builds for the Wii. Without it the program targets the GameCube.
   wii = ["ogc/wii", "libfat-ogc/wii"]

   [dependencies]
   libfat-ogc = { path = "../libfat-oxide/crates/libfat-ogc" }
   ogc = { path = "../libogc-oxide/crates/ogc" }
   ```

4. Take `src/main.rs` from the [quick start](../README.md#quick-start), build it and pack it.

`libfat_ogc::mount_all` mounts every volume that it finds and returns their names:

| Name | GameCube | Wii |
|---|---|---|
| `sd` | SD card in serial port 2 | SD card in the slot at the front |
| `usb` | | USB disk or stick |
| `carda`, `cardb` | SD card in a memory card slot | The same |

After that all functions of `ogc::fs` work with paths such as `sd:/saves/game.sav`.

A USB disk needs some seconds after the console starts. Call `mount_all` again to look for it. Volumes that are mounted stay as they are.

To mount one device with your own options, use `libfat_ogc::mount`. The functions that only FAT has are reachable with `ogc::fs::with`:

```rust
use libfat_ogc::FatFs;
use libfat_ogc::libfat::Attributes;

let result = ogc::fs::with("sd", |volume: &mut FatFs| {
    volume.0.set_attributes("/saves", Attributes::HIDDEN)
});
```

In Dolphin, turn on **Insert SD Card** in the settings of the Wii. A GameCube program finds no card there.

## Files on the DS

1. Set up a project as the [guide of libnds-oxide](https://github.com/homebrew-oxide/libnds-oxide/blob/main/docs/getting-started.md) shows. Its ARM7 program serves the cards.
2. Clone this repository next to it.
3. Add the crate to `my-game/arm9/Cargo.toml`:

   ```toml
   [dependencies]
   libfat-nds = { path = "../../libfat-oxide/crates/libfat-nds" }
   nds = { path = "../../libnds-oxide/crates/nds" }
   ```

4. Use this `my-game/arm9/src/main.rs`, build it and pack it. It counts how often it was started:

```rust
#![no_std]
#![no_main]

use libfat_nds::Volumes;
use libfat_nds::libfat::{Error, Result};
use nds::calico::{pm, thread};
use nds::console::{self, Console};
use nds::println;
use nds::vram::Banks;

nds::entry!(main);

fn count_starts(volumes: &Volumes) -> Result {
    let starts = match volumes.read("starts.bin") {
        Ok(data) => data[0].wrapping_add(1),
        Err(Error::NotFound) => 1,
        Err(error) => return Err(error),
    };
    volumes.write("starts.bin", &[starts])?;
    println!("Start number {starts}. The card has:");
    for entry in volumes.read_dir(".")? {
        let entry = entry?;
        println!("{:>10} {}", entry.metadata.size, entry.name);
    }
    Ok(())
}

fn main() {
    let banks = Banks::take().unwrap();
    console::select(Some(Console::demo(banks.c.sub_background().leak())));

    let volumes = libfat_nds::mount_all();
    if let Err(error) = count_starts(&volumes) {
        println!("Failed: {error}");
    }
    while pm::main_loop() {
        thread::wait_vblank();
    }
}
```

`libfat_nds::mount_all` mounts the volumes that it finds: `sd` for the slot of the DSi and `fat` for a flash card. Paths without a name start in the directory of the program if the loader tells where that is.

In melonDS, turn on DLDI in the emulator settings. The screen shows:

```text
Start number 1. The card has:
    262144 my-game.nds
         1 starts.bin
```

The clock of the console sets the dates of files only after the ARM7 told the time once. `nds7::run` does that.

## Files on other devices

The crate `libfat` works with every type that implements `BlockDevice`, on every processor. This is also the way for GBA flash cards.

```rust
#![no_std]

extern crate alloc;

use alloc::{format, vec::Vec};

use libfat::{BlockDevice, DeviceError, MountOptions, Volume};

/// A read-only volume that is a part of the program.
struct Image(&'static [u8]);

impl BlockDevice for Image {
    fn is_writable(&self) -> bool {
        false
    }

    fn read(&mut self, sector: u32, buffer: &mut [u8]) -> Result<(), DeviceError> {
        let start = sector as usize * 512;
        let data = self.0.get(start..start + buffer.len()).ok_or(DeviceError)?;
        buffer.copy_from_slice(data);
        Ok(())
    }

    fn write(&mut self, _sector: u32, _data: &[u8]) -> Result<(), DeviceError> {
        Err(DeviceError)
    }
}

pub fn level(number: u32) -> libfat::Result<Vec<u8>> {
    let options = MountOptions { cache_pages: 4, ..MountOptions::DEFAULT };
    let volume = Volume::mount(Image(include_bytes!("levels.img")), &options)?;
    volume.read(&format!("/level{number}.bin"))
}
```

On a device for writing, `write` returns when the data is on the device. The [order of writes](architecture.md#order-of-writes) depends on that.

More parts of the crate help here:

- `Volumes` holds several volumes with names, for paths such as `sd:/scores.txt`.
- `MountOptions::clock` gives files their dates. `MountOptions::cache_pages` and `sectors_per_page` set the memory that the cache takes, 64 KB by default.
- Threads can share a volume if you implement `Lock` for the mutex of your system and mount with `Volume::with_lock`.

## Keep files safe

- Close files with `close`, which reports errors. Dropping a file closes it too, but nobody sees the error.
- A closed file is complete on the card. Unmount before a card comes out while files are open, which writes them too.
- For files that stay open for a long time, call `sync` after important parts.
- After somebody takes a card out, transfers of its volume fail. Unmount it and mount the next card.

## Examples

| Example | Console |
|---|---|
| [`files`](../examples/files/src/main.rs) | GameCube and Wii. Without a card it uses a small disk in memory |
| [`files-arm9`](../examples/files-nds/arm9/src/main.rs) and [`files-arm7`](../examples/files-nds/arm7/src/main.rs) | DS and DSi |

They write, list, read and delete files. Building them needs [all libraries](../README.md#install) next to this repository, whatever the console. In the folder of this repository:

```sh
# GameCube. Add --features files/wii for the Wii.
cargo build-ppc --release
elf2dol target/powerpc-nintendo-eabi/release/files files.dol

# DS
cargo build-arm9 --release
cargo build-arm7 --release
ndstool -c files.nds -9 target/armv5te-none-eabi/release/files-arm9 -7 target/thumbv4t-none-eabi/release/files-arm7
```
