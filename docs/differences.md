# Differences from libfat

For people who know libfat: what to write instead of the C calls, what is missing and what behaves differently.

## In C, and here

The middle column is for the GameCube and Wii, where the functions are in `ogc::fs`. The right one is for the DS, where `mount_all` returns the `Volumes`. The type `libfat::Volume` has the same methods for a single volume.

| In C | GameCube and Wii | DS |
|---|---|---|
| `fatInitDefault`, `fatInit` | `libfat_ogc::mount_all` | `libfat_nds::mount_all` |
| `fatMount`, `fatMountSimple` | `libfat_ogc::mount` | `Volumes::mount` |
| `fatUnmount` | `libfat_ogc::unmount` | `Volumes::unmount` |
| `fopen`, `fread`, `fwrite`, `fseek`, `ftell` | `fs::File` | `Volumes::open`, `libfat::File` |
| A whole file at once | `fs::read`, `fs::write` | `Volumes::read`, `Volumes::write` |
| `fclose`, `fsync`, `ftruncate` | `File::close`, `File::sync`, `File::set_len` | The same |
| `opendir`, `readdir` | `fs::read_dir` | `Volumes::read_dir` |
| `mkdir`, `rmdir`, `unlink`, `rename` | `fs::create_dir`, `remove_dir`, `remove_file`, `rename` | The same methods of `Volumes` |
| `stat` | `fs::metadata` | `Volumes::metadata` |
| `statvfs` | `fs::space` | `Volume::space` |
| `chdir` | `fs::set_current_dir` | `Volumes::set_current_dir` |
| `FAT_getAttr`, `FAT_setAttr` | `metadata` and `set_attributes` of the volume, through `fs::with` | `Volumes::metadata`, `Volumes::set_attributes` |
| `fatGetVolumeLabel` | `label` of the volume, through `fs::with` | `Volume::label` |
| `DISC_INTERFACE` | `libfat_ogc::DiscDevice`, `SdGeckoDevice` | `libfat_nds::Storage` |

The Rust documentation also finds these C names, and those of the functions inside of libfat.

## How it is built differently

- **No device table of newlib.** There is no `FILE` and no `errno`. Errors are values.
- **Volumes are values.** A dropped volume writes what is in memory. `unmount` does the same and reports errors.
- **The device is a trait.** `BlockDevice` replaces the table of functions. It has to be ready before you mount it, and nothing shuts it down.
- **Your lock.** libfat uses the mutex of the console. The core crate takes any type that implements `Lock`, and the crates for the consoles bring one.

## Missing

| libfat | Why |
|---|---|
| `link` | FAT has no hard links. libfat only returns an error |
| `d_ino`, `st_dev` | There are no device numbers. `Metadata::first_cluster` tells files apart |
| `.` and `..` in lists of directories | They are left out. Paths can use them |

## Behaves differently

- A write to a full volume gives the error `NoSpace`. libfat returns 0.
- Open files and directories that are listed cannot be removed. The same is true for the current directory.
- All handles of one file share its size and content. In libfat each one has its own size.
- Names lose periods and spaces at their end, as on Windows.
- Names can have characters outside of the first 65,536 of Unicode, such as emoji.
- A name that is no valid Unicode text shows its short name. In libfat it ends the list.
- The volume label has no spaces at the end.
- Mounting does not count the free clusters. The first call of `space` does, if the volume does not know the number. That can take some seconds on a large volume.
- Mounting a name that is in use is an error.
- The cache writes only sectors that changed, not whole pages.

These things are as in libfat, but may surprise you:

- `rename` never replaces a file. It also fails if only the case of a name changes.
- The attribute for read-only files stops writing, but not removing or renaming.
- Without a clock, new files have no dates.

## Problems of libfat that are not here

| libfat | Problem there |
|---|---|
| A volume that was full once | Can take a cluster behind the end of the volume, and then hangs or writes there |
| Damaged chains of clusters | Endless loops |
| Second copy of the table | Never written, so it is out of date |
| Upper 4 bits of FAT32 entries | Read as a part of the number and overwritten |
| FAT32 volumes with few clusters | Mounted as FAT16 |
| Volumes without a sector for free space information | It writes one anyway, over other data |
| Interrupted removal | Frees the clusters before the entry is gone, so two files can share them |
| Attributes of the root directory | Change the first entry in it |
| `rmdir` on `.` or the root | Frees a directory that is in use |
| Moving a directory | Keeps the old parent, and can move it into itself |
| Reading after the file grew | Can return data of another file |
| Seeking behind the end twice | Can return wrong data or an error |
| Failed `ftruncate` or gap | Leaves a wrong size |
