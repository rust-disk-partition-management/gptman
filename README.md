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
- Read/Write GPT without `std`, or from async code, doing the I/O yourself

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

Without the `std` feature, gptman is `#![no_std]` and does no I/O: you read and write the sectors
with whatever your block device offers, synchronously or in async code. See
[Without std, and in async code](#without-std-and-in-async-code).

## Installation

Cargo.toml:

```toml
[dependencies]
gptman = "4"
```

## Feature Flags

| Feature | Default | Description                                                                                                                                                                                                                                                                    |
| ------- | ------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `std`   | enabled | Read and write GPTs on `std::io` types (`GPT::read_from`, `GPT::write_into`, ...), and `Error::Io`. Enables `alloc`.                                                                                                                                                           |
| `alloc` | enabled | The `GPT` type, to edit a partition table, and the sans-IO reader and writer (`GPT::reader`, `GPT::write_steps`) to do the I/O yourself.                                                                                                                                       |
| `nix`   | enabled | Linux and FreeBSD only. Uses ioctl to auto-detect sector size from a disk device and, on Linux, to ask the kernel to re-read the partition table after writing. Disable if you are cross-compiling from another host or if you do not need disk device support. Enables `std`. |

To disable the `nix` feature and keep the `std` API:

```toml
[dependencies]
gptman = { version = "4", default-features = false, features = ["std"] }
```

With `default-features = false` alone, gptman is `#![no_std]` and keeps only what needs neither
`std` nor a heap: `GPTHeader`, `GPTPartitionEntry`, `PartitionName`, their `from_bytes` and
`to_bytes`, and `Error`. Add `features = ["alloc"]` for the `GPT` type. A build without `std`
needs Rust 1.81, where `core::error::Error` was stabilized.

## Dependencies

gptman has no dependencies besides the optional `nix` feature: with `default-features = false`
it builds from `core` alone, and from `core` and `alloc` with the `alloc` feature. The GPT structures are encoded and decoded by hand,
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

## Without std, and in async code

gptman's core does no I/O: it turns sectors into a GPT and back, and tells you which sectors to
read and where to write. With the default `std` feature, `GPT::read_from`, `GPT::probe` and
`GPT::write_into` do the I/O for you on any `std::io` type. Without `std`, or in async code, you
do it with whatever your block device offers:

- To read, `GPT::reader(sector_size, disk_size_bytes)` asks for one sector at a time: call
  `next_lba`, read that whole sector and `feed` it, or call `fail` when it cannot be read, until
  `next_lba` returns `None`. Then `finish` returns the `GPT`. When the primary copy is damaged or
  cannot be read, the reader asks for the backup copy at the end of the disk, as `read_from` does.
  `GPT::probe_reader` reads both copies, as `GPT::probe` does.
- To write, `GPT::write_steps` validates both copies, then yields `Step::Write` with the sectors to
  write at an LBA, and a `Step::Barrier` after each copy. At a barrier, make everything written so
  far durable (flush the write cache of the device): the copy that was not read is written first,
  so an interrupted write always leaves a valid copy on the disk. `Step` is not
  `#[non_exhaustive]`, so a `match` that forgets the barrier does not compile.
- `GPT::new(sector_size, disk_size_bytes, disk_guid)` makes a new GPT, and
  `GPT::patch_protective_mbr` turns the first sector of the disk, which you read, into a
  protective MBR that you write back.

LBAs count sectors of the size given to `GPT::reader` or `GPT::new`, so a block device takes them
as they are. The I/O errors stay yours: gptman reports a sector you could not read as
`Error::Unreadable`, and an array of partition entries it cannot allocate as `Error::OutOfMemory`
rather than aborting.

### With `alloc`

Make a GPT on a block device, then read it back:

```rust
use gptman::{GPTPartitionEntry, Step, GPT};

// a disk in memory, standing in for your block device
let ss = 512;
let mut disk = vec![0_u8; 200 * ss];

let mut gpt = GPT::new(ss as u64, disk.len() as u64, [0xff; 16])
    .expect("could not make a partition table");
gpt[1] = GPTPartitionEntry {
    partition_type_guid: [0xff; 16],
    unique_partition_guid: [0xff; 16],
    starting_lba: gpt.header.first_usable_lba,
    ending_lba: gpt.header.last_usable_lba,
    attribute_bits: 0,
    partition_name: "A Robot Named Fight!".into(),
};

// write it: both copies are validated first, then each run of sectors comes with its LBA
for step in gpt.write_steps().expect("invalid partition table") {
    match step {
        Step::Write(chunk) => {
            let start = chunk.lba as usize * ss;
            disk[start..start + chunk.data.len()].copy_from_slice(&chunk.data);
        }
        // flush the write cache of your device here
        Step::Barrier => {}
    }
}
gpt.patch_protective_mbr(&mut disk[..ss])
    .expect("could not write the protective MBR");

// read it back: the reader asks for one sector at a time
let mut reader = GPT::reader(ss as u64, disk.len() as u64).expect("invalid sector size");
while let Some(lba) = reader.next_lba() {
    let start = lba as usize * ss;
    match disk.get(start..start + ss) {
        Some(sector) => reader.feed(sector).expect("not the sector asked for"),
        // the sector cannot be read: the reader moves on to the backup copy
        None => reader.fail().expect("not the sector asked for"),
    }
}
let read = reader.finish().expect("could not read the partition table");
assert_eq!(read[1].partition_name.to_string(), "A Robot Named Fight!");
```

### Async

The same loops work with any async runtime: only the I/O calls change. `dev` is your async block
device.

```rust
use gptman::{Step, GPT};

const SS: u64 = 512;

/// An async block device, standing in for a tokio, embassy or other driver.
struct Device(Vec<u8>);

impl Device {
    fn size(&self) -> u64 {
        self.0.len() as u64
    }

    async fn read_block(&mut self, lba: u64, buf: &mut [u8]) -> Result<(), Error> {
        let start = lba as usize * SS as usize;
        buf.copy_from_slice(self.0.get(start..start + buf.len()).ok_or(Error::Device)?);
        Ok(())
    }

    async fn write_blocks(&mut self, lba: u64, buf: &[u8]) -> Result<(), Error> {
        let start = lba as usize * SS as usize;
        self.0.get_mut(start..start + buf.len()).ok_or(Error::Device)?.copy_from_slice(buf);
        Ok(())
    }

    async fn flush(&mut self) -> Result<(), Error> {
        Ok(())
    }
}

/// The errors of your application: the device's and gptman's.
#[derive(Debug)]
enum Error {
    Device,
    Gpt(gptman::Error),
}

impl From<gptman::Error> for Error {
    fn from(err: gptman::Error) -> Error {
        Error::Gpt(err)
    }
}

async fn read_gpt(dev: &mut Device) -> Result<GPT, Error> {
    let mut reader = GPT::reader(SS, dev.size())?;
    let mut buf = vec![0; SS as usize];
    while let Some(lba) = reader.next_lba() {
        match dev.read_block(lba, &mut buf).await {
            Ok(()) => reader.feed(&buf)?,
            // the reader moves on to the backup copy
            Err(_) => reader.fail()?,
        }
    }
    Ok(reader.finish()?)
}

async fn write_gpt(dev: &mut Device, gpt: &mut GPT) -> Result<(), Error> {
    for step in gpt.write_steps()? {
        match step {
            Step::Write(chunk) => dev.write_blocks(chunk.lba, &chunk.data).await?,
            Step::Barrier => dev.flush().await?,
        }
    }
    Ok(())
}

async fn run() -> Result<(), Error> {
    let mut dev = Device(vec![0; 200 * SS as usize]);
    let mut gpt = GPT::new(SS, dev.size(), [0xff; 16])?;
    write_gpt(&mut dev, &mut gpt).await?;
    assert_eq!(read_gpt(&mut dev).await?.header.disk_guid, [0xff; 16]);
    Ok(())
}

// use your runtime's executor instead; this one only polls until the future is ready
use core::{
    future::Future,
    pin::pin,
    task::{Context, Poll, RawWaker, RawWakerVTable, Waker},
};

fn block_on<F: Future>(fut: F) -> F::Output {
    const VTABLE: RawWakerVTable = RawWakerVTable::new(|_| RAW, |_| {}, |_| {}, |_| {});
    const RAW: RawWaker = RawWaker::new(core::ptr::null(), &VTABLE);
    // SAFETY: no function of the vtable uses the data pointer.
    let waker = unsafe { Waker::from_raw(RAW) };
    let mut cx = Context::from_waker(&waker);
    let mut fut = pin!(fut);
    loop {
        if let Poll::Ready(out) = fut.as_mut().poll(&mut cx) {
            return out;
        }
    }
}

block_on(run()).expect("could not write and read the partition table");
```
