# Architecture

For contributors: how the crates fit together, in which order they write, and how they are tested.

## Crates

| Crate | Contents | Depends on |
|---|---|---|
| `libfat` | The file system, for any block device | |
| `libfat-ogc` | Storage of the GameCube and Wii, and `FatFs`, which `ogc::fs` can mount | `libfat`, libogc-oxide |
| `libfat-nds` | Storage and clock of the DS and DSi | `libfat`, calico-oxide |

libogc-oxide and calico-oxide do not know this repository. A program that needs no files does not build it.

All three crates forbid `unsafe` code. `libfat-nds` is empty on other processors than the ARM9.

## Inside of `libfat`

| Module | Task |
|---|---|
| `device`, `partition`, `layout` | The trait for devices, partition tables, boot sectors |
| `cache` | Pages of sectors, read-ahead, direct transfers, copies of the table |
| `table` | Chains of clusters, free clusters |
| `name`, `directory` | Long and short names, entries, paths |
| `files`, `system` | `FileSystem`: everything that changes a volume, with handles for files |
| `volume`, `volumes` | `Volume`, `File`, `Directory` and `Volumes` on top, with a lock |

`FileSystem` takes `&mut self` and handles, which suits connections to another interface. `Volume` puts it behind a `Lock`, so that files can be values that close themselves.

Two rules hold everywhere:

- The cache refuses every sector outside of the volume. No other code reaches the device after mounting.
- Every cluster number from the device is checked before use, and every loop over a chain has an end.

## Order of writes

A cache writes sectors in any order, so the code flushes it between steps that depend on each other. After an interruption the volume can have clusters that belong to no file. It never has a file that leads to clusters of another one.

| Operation | Order |
|---|---|
| Write a file | Content and chain, then the size in the entry |
| Make a chain longer | The end mark of the new cluster, then the link to it |
| Create a directory | Its content, then its entry |
| Remove | The entry, then the chain |
| Truncate | The size in the entry, then the chain |
| Rename | The new entry, then the old one is removed. In between, the file has two names |

A size is written when a file is closed or synchronized. Until then the device has the old one.

## Tests

`cargo test` runs on the host and needs no console:

| File in `crates/libfat/tests` | What it does |
|---|---|
| `files.rs` | Checks each function |
| `random.rs` | Compares long random sequences of operations with a model in memory |
| `damage.rs` | Stops after each write, breaks the device, changes random bytes |
| `mounting.rs` | Partition tables, boot sectors, sector sizes |

`tests/common` has a formatter, and a checker that reads an image with code of its own. Expect a test to fail if you leave out one of the flushes above.

`crates/libfat-ogc/tests` uses a disk in memory through `ogc::fs`. The drivers of the consoles need the [examples](getting-started.md#examples) in an emulator.
