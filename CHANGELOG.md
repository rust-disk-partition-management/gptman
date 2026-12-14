# Changelog

## Unreleased (v4.0.0)

Breaking changes:

- gptman is `#![no_std]`, with two new default features: `std` for the functions that read or write `std::io` types and `Error::Io`, and `alloc` for the `GPT` type. `nix` now enables `std`. With `default-features = false`, add `features = ["std"]` to keep the API of v3 (#165)
- Remove `Error::ReadError`: when neither the primary nor the backup GPT can be read, `GPT::read_from` and `GPT::find_from` now return the one error that describes the disk: a damaged GPT over an I/O error, an I/O error over `Error::InvalidSignature`, and the primary copy's error over the backup's when the two are of the same kind (#155)
- Remove the `wincode` dependency (#149)
- `GPTHeader`, `GPTPartitionEntry` and `PartitionName` no longer implement wincode's `SchemaRead`/`SchemaWrite`. Use the new `from_bytes`/`to_bytes` methods to encode them in memory (#149)
- `GPTHeader::generate_partition_entry_array_crc32` and `GPTHeader::update_partition_entry_array_crc32` now return a `Result`: the array must hold as many entries as the header describes (#149)
- Remove `Error::Deserialize` and `Error::Seserialize`, which can no longer happen (#149)
- A truncated header or partition entry now returns `Error::Io` with `UnexpectedEof` (#149)
- Remove `PartitionName::as_str`, which has no replacement: a `&str` cannot borrow into `[u16; 36]`, so use `Display`, `to_string` or `format!` to print a name (#150)
- `PartitionName` no longer holds a `String`; it keeps the 36 UTF-16LE code units of the name alone (#150)
- Sector sizes that are not a power of two of at least 512 bytes are now rejected with `Error::InvalidSectorSize` by every function that takes one, and by the `GPT` methods that use its `sector_size` field. A zero sector size used to panic, and a sector smaller than the 92-byte header silently wrote a truncated one (#137)
- `GPT::write_protective_mbr_into` and `GPT::write_bootable_protective_mbr_into` are now methods on `&self` and no longer take a `sector_size` parameter: they take the sector size and the disk size from the GPT instead of the length of the writer. They also require `Read + Write + Seek` instead of `Write + Seek`, because they read the first sector before writing it back: a file must be opened for reading as well as writing, and a file opened with `File::create` now fails with `Error::Io` (#152)
- `BlockError::RereadTable` and `BlockError::GetSectorSize` of the `linux` module now hold an `io::Error` instead of a `nix::Error`, so that `nix` is no longer part of the public API, and `BlockError` no longer implements `From<nix::Error>`. `nix` is bumped from 0.31 to 0.32 (#159)
- `GPTHeader::write_into`, `GPT::write_into`, `GPT::write_into_file` and `GPT::write_into_with_barrier` return `Error::InvalidPartitionEntryArrayLayout` before writing anything when the partition entry array of a copy would overlap the protective MBR, a header or the usable sectors or end past the last header, or when the usable sectors are empty or hold a header. Growing `number_of_partition_entries` by hand used to make the array overwrite the backup header and the first usable sector; use `GPT::resize_partition_entry_array` instead (#157)
- `GPTHeader::update_from` keeps the partition entry array of a primary copy where it is, even when it does not start at LBA 2, and never moves the first usable LBA down, so the sectors `sgdisk -j` leaves for a bootloader are neither overwritten nor made free for partitions. It used to take such a copy for a backup one and move its array to the end of the disk (#157)

Changed:

- Lower the MSRV to 1.75 (#166)
- `GPT::read_from` and `GPT::probe` now always seek to the end of the reader, to find the backup copy, even when the primary copy is valid, and a GPT whose used partitions all start at LBA 0 is read with an alignment of 1 instead of panicking (#165)
- On a disk shorter than two sectors, which has no room for a primary header, `GPT::read_from` returns `Error::InvalidSignature` and `GPT::probe` reports it for the primary copy instead of the `Error::Io` of a short read (#165)
- `GPT::read_from`, `GPT::probe`, `GPT::write_into`, `GPT::write_into_file`, `GPT::write_into_with_barrier`, `GPTHeader::read_partitions`, `GPTHeader::update_from` and the protective MBR writers are now loops over the sans-IO core, with the same signatures and errors. `GPT::check_partition_guids` sorts the GUIDs instead of using a `HashSet`, which `alloc` does not have (#165)
- `GPTHeader::read_partitions` seeks once and reads the partition entry array a sector at a time, instead of seeking and reading once per entry as it did in v3.1.1. Peak heap is 19 984 bytes for `GPT::read_from` on a 128-entry table, against 19 624 in v3.1.1 (#149)
- `GPTHeader::read_from` rejects a partition entry size other than 128 and an array larger than 16 MiB (#149)
- Remove the `thiserror` dependency; `Error` and `BlockError` implement `core::fmt::Display` and `std::error::Error` by hand, with the same messages and sources (#149)
- Remove the `crc` dependency; the CRC-32 the specification requires is computed by a private module. Other than the optional `nix` feature, `gptman` has no dependencies left (#149)
- `PartitionName` is 72 bytes, the size of the name field of a partition entry, and `GPTPartitionEntry` is 128 bytes, the size the specification gives it, against 96 and 152 before: a 128-entry table takes 16 KiB instead of 19 KiB (#150)
- Remove the `homepage` field of `Cargo.toml`, which held the same URL as `repository`, where cargo warns about it since 1.101 (#150)
- Write whole sectors only: the partition entry array is written in a single write and the reserved bytes that follow the GPT header in its sector are now zeroed, as required by UEFI (#137)
- `GPT::read_from` and `GPT::find_from` check that each header was read at the LBA it gives as its own, as UEFI requires: a primary header that fails the check is rejected with `Error::InvalidHeaderLocation` and the backup is read instead (#158)
- `GPT::write_protective_mbr_into` and `GPT::write_bootable_protective_mbr_into` set the disk signature, the 2 bytes after it and the rest of a sector larger than 512 bytes to zero, as UEFI requires, instead of leaving them as they were (#152)
- `GPTHeader::update_from` and the `new_from` functions return `Error::DiskTooSmall` on a disk too small to hold the sectors before the first usable LBA, the backup copy of the GPT and one usable sector, and leave the header unchanged, instead of panicking on an empty or tiny disk or giving a first usable LBA past the last one. `update_from` no longer panics on a header with no partition entries (#157)

Added:

- Support for `no_std` with `alloc`, and for async code, through a sans-IO core in which the caller does the I/O: `GPT::reader` and `GPT::probe_reader` ask for the sectors to read one at a time and fall back to the backup copy when the caller reports a sector it could not read with `fail`, and `GPT::write_steps` validates both copies then yields the sectors to write and a `Step::Barrier` after each copy (#165)
- `GPT::new` and `GPTHeader::new` make a GPT for a disk of a given size, `GPTHeader::update_from_disk_size` lays a header out for one, and `GPT::patch_protective_mbr` and `GPT::patch_bootable_protective_mbr` patch the first sector in memory, all without I/O (#165)
- `Error::Unreadable`, `Error::OutOfMemory`, `Error::InvalidBufferLength` and `Error::OutOfSequence`. A partition entry array that cannot be allocated now returns `Error::OutOfMemory` instead of aborting (#165)
- Build for `thumbv7em-none-eabihf` without `std`, with and without `alloc`, in CI (#165)
- `GPTHeader::from_bytes`/`to_bytes` over `&[u8; 92]`, `GPTPartitionEntry::from_bytes`/`to_bytes` over `&[u8; 128]` and `PartitionName::from_bytes`/`to_bytes` over `&[u8; 72]` (#149)
- `Error::InvalidPartitionEntrySize`, `Error::InvalidPartitionEntryArraySize` and `Error::InvalidPartitionEntryCount` (#149)
- `Error::InvalidSectorSize` (#137)
- Add `GPT::probe`, which reads both copies of the GPT and returns the outcome of each one in a `GPTProbe`, so a repair tool can tell which copy is damaged and rewrite it from the other one (#158)
- `Error::InvalidHeaderLocation`, returned for a header that was not read at the LBA it gives as its own (#158)
- `Error::DiskTooSmall` and `Error::InvalidPartitionEntryArrayLayout` (#157)
- Add `GPT::resize_partition_entry_array` to change the number of partition entries of a GPT, from 128 (the 16 KiB UEFI requires) up to 131 072 (16 MiB). It lays the GPT out again for the new array size, keeps the primary array where it is and every partition number, and changes nothing when a used entry would be dropped, the disk is too small or a partition would overlap the new arrays (#162)
- `PartitionName` and `GPTPartitionEntry` are `Copy`, and `Debug` for `PartitionName` prints the name rather than its 36 code units (#150)
- Add `GPT::write_into_file` to write to a `std::fs::File` and call `sync_data()` after each copy (#137)
- Add `GPT::write_into_with_barrier` to write to any writer with a custom durability barrier (#137)
- Test reading and writing a GPT on FreeBSD memory disks with 512- and 4096-byte sectors in CI (#156)
- Add the `freebsd` module, with `freebsd::get_sector_size` to get the sector size of a FreeBSD disk device; the `nix` feature now builds on FreeBSD too (#160)
- Document that `GPTHeader::read_from` and `GPTPartitionEntry::read_from` read part of a sector, so they fail with `Error::Io` on a FreeBSD disk device, and test on FreeBSD memory disks that the device refuses partial reads, a partition entry array whose last sector is partly filled, a GPT created on a blank disk, `GPT::probe`, and a build without default features (#164)
- Document the supported platforms in the README (#160)

Fixed:

- `linux::reread_partition_table` often failed with `EBUSY` while udev probed the partitions of the disk: it now takes an exclusive `flock` on the device, which waits for udev as sfdisk does but gives up after 10 seconds with a `WouldBlock` error, and retries for about a second while the kernel answers `EBUSY`. An exclusive lock the caller already holds on the same file is kept, and a shared one is refused with an `InvalidInput` error since it cannot keep udev away. The error message of `BlockError::RereadTable` now gives the cause (#159)
- `GPTHeader::generate_partition_entry_array_crc32` panicked on a header describing partition entries of a size other than 128, and on a `number_of_partition_entries` whose product with the entry size overflows a `u32`. Both now return an error (#149)
- `GPTHeader::read_partitions` allocated and seeked according to `number_of_partition_entries` read straight from the disk, so a crafted header could request a multi-gigabyte allocation (#149)
- `PartitionName::from` kept a name longer than 36 UTF-16 code units whole while writing only the first 36 to disk, so `as_str` could report a name the disk never holds. The name is now truncated to the 36 code units that are written (#150)
- The test module tripped `clippy::precedence` on an expression that shifted before it masked, which the lint job reports as an error. The expression sat in a loop sampling code units that the exhaustive test below it already covers, so the loop went with it (#150)
- Test that a partition name whose bytes after the null terminator hold garbage survives a rewrite, which is the case parted and GParted produce when they rename a partition, and the one issue #142 was about (#150)
- Fix `GPT::write_into` possibly leaving the disk with no valid partition table if the write is interrupted: the copy of the GPT that was not read is now written first and the writer is flushed after each copy (#137)
- Read whole sectors only: `GPT::read_from` and `GPT::find_from` read the whole sector of the GPT header, and `GPTHeader::read_partitions` reads the last sector of the partition entry array whole even when the array ends before it, so they work on devices that refuse to read partial sectors (#148)
- `GPT::find_from` now also tries a sector size of 4096 when reading with a sector size of 512 fails only with I/O errors, as it does on a disk with 4096-byte sectors that refuses partial sector reads, and returns the error of the first attempt if the second finds no GPT or fails with I/O errors too, or the error of the second if it found a damaged GPT (#148)
- `GPT::write_protective_mbr_into` and `GPT::write_bootable_protective_mbr_into` write the first sector in a single whole-sector write instead of seven small writes from byte 446, so they work on devices that refuse partial sector writes. The boot code is still kept (#152)
- `GPT::write_protective_mbr_into` and `GPT::write_bootable_protective_mbr_into` panicked on a writer shorter than one sector, such as a new empty file; they now work on one, before or after the GPT is written (#151, #152)
- Test that `GPT::write_into` on a new empty file writes a GPT that reads back whole, with a valid backup copy (#151, #152)
- `GPT::find_free_sectors`, and the `find_*_place` and `get_maximum_partition_size` methods that use it, panicked in debug builds and wrapped in release builds on a header whose `first_usable_lba` is 0 or whose bounds reach the end of the `u64` range, as a corrupt disk can give. They no longer overflow (#161)
- `GPT::find_free_sectors`, and the methods that use it, reported free space inside a partition or outside the usable range when a corrupt table held partitions that reach past the usable range, overlap or end before they start. They now clamp each partition to the usable range, ignore the empty ones and merge those that overlap (#161)
- `GPT::write_into`, `GPT::write_into_file` and `GPT::write_into_with_barrier` panicked in debug builds on a partition whose `ending_lba` is `u64::MAX`, and in release builds wrapped and accepted it, so a corrupt table could be written. They now return `Error::InvalidPartitionBoundaries` (#161)
- `GPTPartitionEntry::size` panicked or returned 0 on a partition covering every LBA from 0 to `u64::MAX`, whose size a `u64` cannot hold; it now returns `Error::Overflow` (#161)
- `GPT::remove` and `GPT::get_partition_byte_range` panicked on a partition number past the partition entries but not past `number_of_partition_entries`, which a caller can set by hand. They now return `Error::InvalidPartitionNumber` (#157)
- `GPT::write_into`, `GPT::write_into_file` and `GPT::write_into_with_barrier` told the primary copy from the backup one by whether its partition entry array started at LBA 2. When the primary array started elsewhere, as `sgdisk -j` makes it, the backup array was written at LBA 2, at the start of the disk, or under the primary array, which then overwrote it and left the backup copy with a bad checksum (#157)
- The write functions panicked on a header whose last usable LBA is `u64::MAX`; they now return `Error::InvalidPartitionEntryArrayLayout` (#157)

## v3.1.1 (2026-04-28)

- Add release workflow with OIDC trusted publishing
- Add CONTRIBUTING.md
- Document `nix` feature flag in README
- Use README as crate-level documentation via `include_str!`
- Add dates to all changelog entries
- Replace broken LOC badge with CHANGELOG badge

## v3.1.0 (2026-04-14)

- Fix fallback to backup GPT header when primary partition entry array CRC fails (#145)
- Add `GPTHeader::read_partitions` to read and validate the partition entry array for a given header (#145)

## v3.0.0 (2026-01-19)

- Replace unmaintained `bincode` dependency with `wincode` (#144)
- Remove `serde` dependency (#144)

## v2.0.2 (2025-12-23)

- Properly perform checksums on partition table arrays when partition names contains garbage data after the null terminator (#142)

## v2.0.1 (2025-06-16)

- Fix underflow when input is shorter than one sector (#141)

## v2.0.0 (2025-05-14)

- Bump versions of bincode, thiserror nix

## v1.1.4 (2025-02-12)

- Fix get sector size on mips64 (#138)

## v1.1.3 (2025-02-11)

- Document that pmbr shouldn't be used unless needed (#136)
- Update library MSRV to 1.65 because of crc 3.2.1 (#139)

## v1.1.2 (2024-02-12)

- Remove leftover Cargo.lock file
- Allow a wider version range for nix (up to 0.27) (#135)

## v1.1.1 (2024-02-07)

- [CLI] Remove CLI (#127)

## v1.1.0 (2024-01-15)

- Add function write_bootable_protective_mbr_into (#132)
- [CLI] Update MSRV to 1.70 for clap 4.4

## v1.0.2 (2023-08-21)

- Update library MSRV to 1.63 and edition to 2021 (#120)
- Turn off nix's default features (#123)

## v1.0.1 (2023-07-22)

- Allow a wider version range for nix (#116)

## v1.0.0 (2022-06-04)

- [BREAKING] Disable `cli` feature by default (#81)
- [BREAKING] Make `Error` type `non_exhaustive` so the API can be stabilized better (#94)
- [BREAKING CLI]: Have `--output` take lowercase field names as arguments (#77)
- [CLI] Replace structopt with clap 3.1 (#77)
- Define library MSRV of 1.46 and CLI MSRV of 1.54 (#79)
- Remove useless allocation (#93)
- Update repository URL (#82)
- Update dependencies

## v0.8.4 (2022-05-10)

- Add GPTPartitionEntry::range and GPT::get_partition_byte_range (#76)

## v0.8.3 (2021-12-10)

- Remove count-zeroes from library's dependency (only used by CLI)
- Fix licensing missing author and date

## v0.8.2 (2021-11-07)

- Change release build to provide MUSL build for Linux by default
- Add download script on http://gptman.cecton.com
- [CLI] Add feature to check a partition for zeroes (useful to check if you accidentally trimmed it)

## v0.8.1 (2021-11-07)

- Fix some rustc and clippy warnings (does **not** break API of gptman's lib)
- Update dependencies: crc from 1.0.0 to 2.0.0 and nix from 0.18 to 0.22
- Fix spacing in doc
- [CLI] Fix invalid maximum size calculation in `resize` command

## v0.8.0 (2021-03-13)

- [BREAKING] Switch to `thiserror`: it is possible that the type `Error` has changed a tad bit because of this change. I did not investigated so I considered this a breaking change.
- Update all dependencies (most notable: rand from version 0.7 to version 0.8)

## v0.7.3 (2020-12-23)

- Update license badge
- Include test fixtures in packaged crate

## v0.7.2 (2020-12-12) (yanked)

- [CLI] Automatic binary release on GitHub

## v0.7.1 (2020-12-12) (yanked)

- Remove rustfmt and clippy checks for branch master and tags
- Clippy fixes
- Get serde's `derive` dependency from feature instead of crate
- Replace Travis CI by GitHub Actions
- Add FUNDING.yml
- Change license to MIT OR Apache-2.0

## v0.7.0 (2020-08-11)

- The dependencies have been upgraded to the latest
- [BREAKING] A typo in the API has been fixed `gptman::GPTPartitionEntry::unique_parition_guid` is now `gptman::GPTPartitionEntry::unique_partition_guid`
- All structs now implement PartialEq and Eq
- A lot of improvement in the documentation
- [CLI] Now capable to also display the partitions in the order on the disk
- [CLI] Fix missing doc like how to quit the program
- Fix calculation of `first_usable_lba` for backup GPT
- Partitions boundaries are now check ( partitions must have positive size, must not overlap, and must fit within the disk)
- [BREAKING] `partition_entry_lba`'s update has been moved to `update_from` (was in `write_into`)
- New helpers: `is_primary`, `is_backup`
- [BREAKING] `write_into` does not update the GPT's first/last LBAs according to disk anymore

## v0.6.5 (2020-07-20)

- Bump version of serde

## v0.6.4 (2020-07-20)

- Exclude tool metadata from crate
- Bump versions of serde, structopt, unicode-width, bincode

## v0.6.3 (2020-05-16)

- Update dependencies
- Fix path for NVMe disks in the table in the CLI
- Fix wrong command description

## v0.6.2 (2020-03-08)

- Bump version of dependencies

## v0.6.1 (2020-01-04)

- [CLI] Correct path for disks on NVMe disks

## v0.6.0 (2020-01-03)

- Bump version of dependencies

## v0.5.0 (2019-07-14)

- Added ioctls to the library for Linux.
- Updated dependencies
- Added `find_at_sector()` and `remove_at_sector()` to the library
- Added `write_protective_mbr_into()` to the library
- Fixed: check partition index to be in range (CLI)
- Impl Error for gptman::Error
- Fixed wrong Error type in the API

## v0.4.0 (2019-07-14)

- Added ioctls to the library for Linux.
- Updated dependencies
- Added `find_at_sector()` and `remove_at_sector()` to the library
- Added `write_protective_mbr_into()` to the library
- Fixed: check partition index to be in range (CLI)
- Impl Error for gptman::Error

## v0.3.0 (2019-05-01)

- Allow the user to give size and starting LBA in bytes (#2)

## v0.2.0 (2019-01-10)

- Reorganize: make a library, add documentation... (#1)

## v0.1.0 (2019-01-07)

Initial release
