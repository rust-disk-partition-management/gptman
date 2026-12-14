![Rust](https://github.com/rust-disk-partition-management/gptman/actions/workflows/rust.yml/badge.svg)
[![Latest Version](https://img.shields.io/crates/v/gptman.svg)](https://crates.io/crates/gptman)
![Rust 1.75+](https://img.shields.io/badge/rust-1.75%2B-orange.svg)
![License](https://img.shields.io/crates/l/gptman)
[![Docs.rs](https://docs.rs/gptman/badge.svg)](https://docs.rs/gptman)
[![Changelog](https://img.shields.io/badge/changelog-CHANGELOG.md-blue)](CHANGELOG.md)
[![Dependency Status](https://deps.rs/repo/github/rust-disk-partition-management/gptman/status.svg)](https://deps.rs/repo/github/rust-disk-partition-management/gptman)

# gptman

Pure Rust library to read and modify GUID partition tables.

## Things you can do

- Read/Write GPT from 512 and 4096 bytes sector size disks
- Create a new GPT on a disk
- Insert/delete a partition in the table
- Align partitions automatically (to sector size)
- Resize a partition
- Copy/clone a partition from one disk and insert it into another
- Change partition type
- Fix partitions order
- Change disk GUID
- Change partition name
- Change partition GUID
- Toggle legacy BIOS bootable
- Toggle no block IO protocol
- Toggle required partition flag
- Toggle attributes
- Swap partition indexes
- Copy/clone all partitions from one disk and insert it to another
- Write protective MBR

## Platforms

gptman reads from any `Read + Seek` and writes to any `Write + Seek`, so it works on every
platform the standard library supports. The protective MBR also reads the first sector before
writing it back, so it needs a `Read + Write + Seek`. CI tests it on Linux, macOS and Windows,
and on FreeBSD, whose disk devices refuse any read or write that is not whole sectors on a sector
boundary: the `GPT` methods that read and write a disk only ever read and write whole sectors.

The `nix` feature adds helpers for disk devices on two of them:

- `gptman::linux`: get the sector size of a disk (`BLKSSZGET`) and make the kernel re-read its
  partition table (`BLKRRPART`).
- `gptman::freebsd`: get the sector size of a disk (`DIOCGSECTORSIZE`). FreeBSD needs no
  re-read: GEOM reads the partition table again when the last writer closes the disk, so drop
  the `File` once the table is written. FreeBSD refuses to open a disk for writing while one of its partitions is in use (mounted, for example) unless `sysctl kern.geom.debugflags=16` is set, as for `dd` or `gpart`; opening the disk then fails with an I/O error, before gptman runs.

On other platforms the caller gives the sector size.

## Installation

Cargo.toml:

```toml
[dependencies]
gptman = "3"
```

## Feature Flags

| Feature | Default | Description                                                                                                                                                                                                                                                     |
| ------- | ------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `nix`   | enabled | Linux and FreeBSD only. Uses ioctl to auto-detect sector size from a disk device and, on Linux, to ask the kernel to re-read the partition table after writing. Disable if you are cross-compiling from another host or if you do not need disk device support. |

To disable default features:

```toml
[dependencies]
gptman = { version = "3", default-features = false }
```

## Dependencies

gptman has no dependencies besides the optional `nix` feature: with `default-features = false`
it builds from the standard library alone. The GPT structures are encoded and decoded by hand,
the error types implement `Display` and `Error` by hand, and the two CRC-32 checksums the
specification requires are computed by a small private module whose table is a single `const`
in read-only data, so a checksum needs no stack and no heap.

This is deliberate. A partition table gets written when a system is installed or an image is
built, often by a small program on a machine nobody will look at again, and each crate in the
graph is something to audit and something that can change underneath you. Without the `nix`
feature, the dependency list is empty, so no third-party release can raise the MSRV of that
build or bring in code gptman does not use. The on-disk format is the one the UEFI
specification defines, so a table gptman writes stays readable by other tools.

## Usage

Reading all the partitions of a disk:

```rust
let mut f = std::fs::File::open("tests/fixtures/disk1.img")
    .expect("could not open disk");
let gpt = gptman::GPT::find_from(&mut f)
    .expect("could not find GPT");

println!("Disk GUID: {:?}", gpt.header.disk_guid);

for (i, p) in gpt.iter() {
    if p.is_used() {
        println!("Partition #{}: type = {:?}, size = {} bytes, starting lba = {}",
            i,
            p.partition_type_guid,
            p.size().unwrap() * gpt.sector_size,
            p.starting_lba);
    }
}
```

Creating new partitions:

```rust
let mut f = std::fs::File::open("tests/fixtures/disk1.img")
    .expect("could not open disk");
let mut gpt = gptman::GPT::find_from(&mut f)
    .expect("could not find GPT");

let free_partition_number = gpt.iter().find(|(i, p)| p.is_unused()).map(|(i, _)| i)
    .expect("no more places available");
let size = gpt.get_maximum_partition_size()
    .expect("no more space available");
let starting_lba = gpt.find_optimal_place(size)
    .expect("could not find a place to put the partition");
let ending_lba = starting_lba + size - 1;

gpt[free_partition_number] = gptman::GPTPartitionEntry {
    partition_type_guid: [0xff; 16],
    unique_partition_guid: [0xff; 16],
    starting_lba,
    ending_lba,
    attribute_bits: 0,
    partition_name: "A Robot Named Fight!".into(),
};
```

Creating a new partition table with one entry that fills the entire disk:

```rust
let ss = 512;
let data = vec![0; 100 * ss as usize];
let mut cur = std::io::Cursor::new(data);
let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    .expect("could not create partition table");

gpt[1] = gptman::GPTPartitionEntry {
    partition_type_guid: [0xff; 16],
    unique_partition_guid: [0xff; 16],
    starting_lba: gpt.header.first_usable_lba,
    ending_lba: gpt.header.last_usable_lba,
    attribute_bits: 0,
    partition_name: "A Robot Named Fight!".into(),
};
```
