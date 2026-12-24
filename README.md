# libfat-oxide

[![Sponsor](https://img.shields.io/badge/Sponsor-DevYukine-EA4AAA?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/DevYukine)

libfat-oxide reads and writes files on FAT volumes in GameCube, Wii, Nintendo DS and Game Boy Advance homebrew, a Rust rewrite of [libfat](https://github.com/devkitPro/libfat) and not a binding to it.

[Features](#supported-features) · [Install](#install) · [Quick start](#quick-start) · [Documentation](#documentation)

## Supported features

| Area | What is there |
|---|---|
| Volumes | FAT12, FAT16 and FAT32, with sectors of 512 to 4096 bytes |
| Disks | With a partition table, also logical partitions, or without one |
| Files | Create, read, write, append, truncate, rename, remove, synchronize |
| Directories | Create, list, rename, move, remove, current directory |
| Names | Long names with all of Unicode, and short names |
| Details | Attributes, dates, free space, volume label |
| Cache | Least recently used pages with read-ahead. Large transfers go directly to the device |
| Damage | An interrupted write wastes space at most. A damaged volume gives errors |
| GameCube and Wii | `libfat-ogc`: the SD slot and USB disks of the Wii, and SD cards in memory card slots and serial port 2 |
| DS and DSi | `libfat-nds`: flash cards with a DLDI driver and the SD card of the DSi |
| Other devices | `libfat`: every type that implements the trait `BlockDevice` |

The crates are `no_std`, need a heap and have no `unsafe` code.

## Install

You need:

- [rustup](https://rustup.rs/). It reads `rust-toolchain.toml` and installs the nightly toolchain that the project names.
- `elf2dol` from [gamecube-tools-oxide](https://github.com/homebrew-oxide/gamecube-tools-oxide), for the GameCube and Wii.
- `ndstool` from [ndstool-oxide](https://github.com/homebrew-oxide/ndstool-oxide), for the DS. devkitPro is not needed.

```sh
# elf2dol and ndstool, into ~/.cargo/bin
cargo install --locked --git https://github.com/homebrew-oxide/gamecube-tools-oxide elf2dol
cargo install --locked --git https://github.com/homebrew-oxide/ndstool-oxide ndstool
```

The crates are not on crates.io. A program takes them from GitHub. [Getting started](docs/getting-started.md) shows the lines for each console.

## Quick start

This program for the Wii counts how often it was started. Set up `my-app` as [Files on the GameCube and Wii](docs/getting-started.md#files-on-the-gamecube-and-wii) shows, with this `src/main.rs`:

```rust
#![no_std]
#![no_main]

use ogc::video::{self, Framebuffer};
use ogc::{console, fs, println, system};

ogc::entry!(main);

fn count_starts() -> fs::Result {
    let path = "sd:/starts.bin";
    let starts = match fs::read(path) {
        Ok(data) => data[0].wrapping_add(1),
        Err(fs::Error::NotFound) => 1,
        Err(error) => return Err(error),
    };
    fs::write(path, &[starts])?;
    println!("Start number {starts}. The card has:");
    for entry in fs::read_dir("sd:/")? {
        println!("{:>10} {}", entry.metadata.size, entry.name);
    }
    libfat_ogc::unmount("sd")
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

    println!("\n\n\n\nVolumes: {:?}", libfat_ogc::mount_all());
    if let Err(error) = count_starts() {
        println!("Failed: {error}");
    }
    while system::main_loop() {
        video::wait_vsync();
    }
}
```

Build and pack it in `my-app`:

```sh
# Build for the Wii. Leave the feature out to build for the GameCube.
cargo build-ppc --release --features wii

# Pack it for loaders and emulators
elf2dol target/powerpc-nintendo-eabi/release/my-app my-app.dol
```

Open `my-app.dol` in [Dolphin](https://dolphin-emu.org/) with an SD card inserted. The number grows with every start. The DS has [a guide of its own](docs/getting-started.md#files-on-the-ds).

The library is tested with the SD card of the Wii in Dolphin and with a flash card in melonDS. It has not run on a real console. USB disks, SD cards in memory card slots or serial port 2, and the SD card of the DSi are untested. There is no driver for GBA flash cards, so a GBA program brings [its own device](docs/getting-started.md#files-on-other-devices).

## Options

| Option | Use it to |
|---|---|
| Feature `wii` of `libfat-ogc` | Build for the Wii. Without it the target is the GameCube |
| `MountOptions` | Choose the volume, the size of the cache, the clock, or read-only access |

## Documentation

| Guide | Contents |
|---|---|
| [Docs index](docs/README.md) | Every guide |
| [Getting started](docs/getting-started.md) | Files on the GameCube, Wii, DS and other devices |
| [Differences from libfat](docs/differences.md) | What to write instead of the C calls, what behaves differently |
| [Architecture](docs/architecture.md) | Crates, order of writes, tests |

## Development

```sh
cargo test
```

The tests run on your computer and need no console.

To build against local checkouts of libogc-oxide, libnds-oxide or calico-oxide, pass `cargo --config <file>` with a `[patch."https://github.com/homebrew-oxide/<name>"]` table for each that names the paths of its crates, and do not commit the resulting `Cargo.lock`.

## Built with

- **Rust** nightly with `build-std` for the console targets.
- **libogc-oxide** and **calico-oxide** for the storage of the consoles.
- **bitflags** for the attributes.

## Contributing

Issues are welcome, and so are changes with a test. Run `cargo test` first. Commit subjects follow [Conventional Commits](https://www.conventionalcommits.org/).

## License

[BSD-3-Clause](LICENSE), the license of libfat. [NOTICE](NOTICE) names the upstream version.

## Acknowledgments

The design and behavior come from [libfat](https://github.com/devkitPro/libfat) by Michael "Chishm" Chisholm, Dave "WinterMute" Murphy and devkitPro.
