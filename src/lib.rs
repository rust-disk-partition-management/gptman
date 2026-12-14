#![cfg_attr(feature = "std", doc = include_str!("../README.md"))]
#![cfg_attr(
    not(feature = "std"),
    doc = "Pure Rust library to read and modify GUID partition tables.\n\n\
           Without the `std` feature, this page does not include the README: see \
           <https://docs.rs/gptman> for the full documentation."
)]
#![no_std]
#![deny(missing_docs)]
#![warn(clippy::undocumented_unsafe_blocks)]

#[cfg(feature = "alloc")]
extern crate alloc;
#[cfg(feature = "std")]
extern crate std;

#[cfg(feature = "alloc")]
use alloc::{vec, vec::Vec};
#[cfg(feature = "alloc")]
use core::cmp::Ordering;
#[cfg(feature = "alloc")]
use core::iter::FusedIterator;
use core::ops::RangeInclusive;
#[cfg(feature = "alloc")]
use core::ops::{Index, IndexMut};
#[cfg(feature = "std")]
use std::io;
#[cfg(feature = "std")]
use std::io::{Read, Seek, SeekFrom, Write};

/// Linux specific helpers
#[cfg(all(target_os = "linux", feature = "nix"))]
pub mod linux;

/// FreeBSD specific helpers
#[cfg(all(target_os = "freebsd", feature = "nix"))]
pub mod freebsd;

mod crc32;

#[cfg(feature = "alloc")]
const DEFAULT_ALIGN: u64 = 2048;
#[cfg(feature = "alloc")]
const MAX_ALIGN: u64 = 16384;
/// Maximum size (in bytes) of the partition entry array that is accepted on read or write.
///
/// The UEFI specification requires the array to fit between the header and the first usable LBA,
/// so the array of a disk that any system would boot from is far below this. It keeps a header
/// read from an untrusted image from requesting an unreasonable allocation.
const MAX_PARTITION_ENTRY_ARRAY_SIZE: u64 = 16 * 1024 * 1024;

/// UEFI requires a GPT to reserve at least 16 KiB for the partition entry array. Smaller arrays
/// written by other tools are still read, but gptman does not make new ones.
#[cfg(feature = "alloc")]
const MIN_PARTITION_ENTRY_ARRAY_SIZE: u64 = 16 * 1024;

/// An error that can be produced while reading, writing or managing a GPT.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// I/O errors.
    ///
    /// Only with the `std` feature: without it, gptman does no I/O.
    #[cfg(feature = "std")]
    Io(io::Error),
    /// An error that occurs when the signature of the GPT isn't what would be expected ("EFI
    /// PART").
    InvalidSignature,
    /// An error that occurs when the revision of the GPT isn't what would be expected (00 00 01
    /// 00).
    InvalidRevision,
    /// An error that occurs when the header's size (in bytes) isn't what would be expected (92).
    InvalidHeaderSize,
    /// An error that occurs when the size (in bytes) of a partition entry isn't the one gptman
    /// supports (128).
    InvalidPartitionEntrySize(u32),
    /// An error that occurs when the partition entry array is larger than gptman accepts, or
    /// smaller than the 16 KiB UEFI requires when [`GPT::resize_partition_entry_array`] is asked
    /// for it.
    ///
    /// Above 16 MiB, it is also returned by [`GPTHeader::from_bytes`], [`GPTHeader::read_from`],
    /// [`GPTHeader::read_partitions`], [`GPTHeader::generate_partition_entry_array_crc32`],
    /// [`GPTHeader::update_partition_entry_array_crc32`], [`GPTHeader::write_into`],
    /// [`GPT::read_from`], [`GPT::find_from`], [`GPT::resize_partition_entry_array`],
    /// [`GPT::write_into`], [`GPT::write_into_file`] and [`GPT::write_into_with_barrier`].
    ///
    /// The argument is the size (in bytes) of the array.
    InvalidPartitionEntryArraySize(u64),
    /// An error that occurs when the number of partition entries given does not match the number
    /// the header describes.
    ///
    /// The first argument is the number of entries given, the second the number of entries the
    /// header describes.
    InvalidPartitionEntryCount(u64, u64),
    /// An error that occurs when the CRC32 checksum of the header doesn't match the expected
    /// checksum for the actual header.
    InvalidChecksum(u32, u32),
    /// An error that occurs when the CRC32 checksum of the partition entries array doesn't match
    /// the expected checksum for the actual partition entries array.
    InvalidPartitionEntryArrayChecksum(u32, u32),
    /// An error that occurs when there is not enough space left on the table to continue.
    NoSpaceLeft,
    /// An error that occurs when there are partitions with the same GUID in the same array.
    ConflictPartitionGUID,
    /// An error that occurs when a partition has an invalid boundary.
    ///
    /// The end sector must be greater or equal to the start sector of the partition.
    ///
    /// Partitions must fit within the disk and must not overlap.
    InvalidPartitionBoundaries,
    /// An error that occurs when the user provide an invalid partition number.
    ///
    /// The partition number must be between 1 and the number of partition entries in the GPT
    /// (usually 128) included.
    InvalidPartitionNumber(u32),
    /// An error that occurs when the user attempts to access information for an unused partition.
    UnusedPartition,
    /// An operation that required to find a partition, was unable to find that partition.
    PartitionNotFound,
    /// An arithmetic operation overflowed.
    Overflow,
    /// The sector size is not a power of two of at least 512 bytes.
    ///
    /// The argument is the sector size (in bytes) that was given.
    InvalidSectorSize(u64),
    /// An error that occurs when a header was not read at the LBA it gives as its own.
    ///
    /// The first argument is the LBA the header gives (`primary_lba`), the second the LBA it was
    /// read at.
    InvalidHeaderLocation(u64, u64),
    /// The disk is too small to hold a GPT: the sectors before the first usable LBA, the backup
    /// partition entry array and header, and at least one usable sector.
    DiskTooSmall,
    /// The partition entry array of a header overlaps the protective MBR, one of the two headers,
    /// or the usable sectors, ends past the last header, the usable sectors are an empty range, or
    /// a header sits inside them.
    ///
    /// Use [`GPT::resize_partition_entry_array`] to change the number of partition entries rather
    /// than `number_of_partition_entries`: it lays the GPT out again.
    InvalidPartitionEntryArrayLayout,
    /// A sector could not be read: the caller of a sans-IO reader such as [`GPTReader`] said so
    /// with [`GPTReader::fail`].
    ///
    /// The argument is the LBA of the sector.
    Unreadable(u64),
    /// The memory for the partition entries could not be allocated.
    ///
    /// The argument is the number of entries the header describes, which comes from the disk.
    OutOfMemory(u64),
    /// A buffer given for a sector is not one sector long.
    ///
    /// The first argument is the length of the buffer, the second the sector size (in bytes).
    InvalidBufferLength(usize, u64),
    /// A sans-IO reader was fed or told of a failure after it asked for nothing more, or finished
    /// before it was done.
    OutOfSequence,
}

impl core::fmt::Display for Error {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            #[cfg(feature = "std")]
            Error::Io(_) => f.write_str("generic I/O error"),
            Error::InvalidSignature => f.write_str("invalid signature"),
            Error::InvalidRevision => f.write_str("invalid revision"),
            Error::InvalidHeaderSize => f.write_str("invalid header size"),
            Error::InvalidPartitionEntrySize(size) => {
                write!(f, "invalid partition entry size: {size}")
            }
            Error::InvalidPartitionEntryArraySize(size) => {
                write!(f, "invalid partition entry array size: {size} bytes")
            }
            Error::InvalidPartitionEntryCount(given, described) => {
                write!(
                    f,
                    "invalid number of partition entries ({given} != {described})"
                )
            }
            Error::InvalidChecksum(found, expected) => {
                write!(f, "corrupted CRC32 checksum ({found} != {expected})")
            }
            Error::InvalidPartitionEntryArrayChecksum(found, expected) => write!(
                f,
                "corrupted partition entry array CRC32 checksum ({found} != {expected})"
            ),
            Error::NoSpaceLeft => f.write_str("no space left"),
            Error::ConflictPartitionGUID => f.write_str("conflict of partition GUIDs"),
            Error::InvalidPartitionBoundaries => f.write_str(
                "invalid partition boundaries: partitions must have positive size, must not \
                overlap, and must fit within the disk",
            ),
            Error::InvalidPartitionNumber(number) => {
                write!(f, "invalid partition number: {number}")
            }
            Error::UnusedPartition => f.write_str("unused partition"),
            Error::PartitionNotFound => f.write_str("partition not found"),
            Error::Overflow => f.write_str("an arithmetic operation overflowed"),
            Error::InvalidSectorSize(size) => write!(f, "invalid sector size: {size}"),
            Error::InvalidHeaderLocation(found, expected) => write!(
                f,
                "the header says it is at LBA {found} but was read at LBA {expected}"
            ),
            Error::DiskTooSmall => f.write_str("the disk is too small to hold a GPT"),
            Error::InvalidPartitionEntryArrayLayout => f.write_str(
                "invalid partition entry array layout: the array must not overlap the protective \
                MBR, the headers or the usable sectors, nor end past the last header, and the \
                usable sectors must not be empty or hold a header",
            ),
            Error::Unreadable(lba) => write!(f, "the sector at LBA {lba} could not be read"),
            Error::OutOfMemory(count) => {
                write!(f, "out of memory for an array of {count} partition entries")
            }
            Error::InvalidBufferLength(len, sector_size) => write!(
                f,
                "the buffer is {len} bytes long, not one sector of {sector_size} bytes"
            ),
            Error::OutOfSequence => f.write_str("sector fed out of sequence or read not finished"),
        }
    }
}

// NOTE: `core::error::Error` is stable only since Rust 1.81, and the MSRV is 1.75. std re-exports
//       the same trait, so a std build implements it through std on any supported compiler, and
//       only a build without std needs 1.81.
#[cfg(feature = "std")]
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(err) => Some(err),
            _ => None,
        }
    }
}

#[cfg(not(feature = "std"))]
impl core::error::Error for Error {}

#[cfg(feature = "std")]
impl From<io::Error> for Error {
    fn from(err: io::Error) -> Error {
        Error::Io(err)
    }
}

/// The result of reading, writing or managing a GPT.
pub type Result<T> = core::result::Result<T, Error>;

/// A GUID Partition Table header as described on
/// [Wikipedia's page](https://en.wikipedia.org/wiki/GUID_Partition_Table#Partition_table_header_(LBA_1)).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GPTHeader {
    /// GPT signature (must be "EFI PART").
    pub signature: [u8; 8],
    /// GPT revision (must be 00 00 01 00).
    pub revision: [u8; 4],
    /// GPT header size (must be 92).
    pub header_size: u32,
    /// CRC32 checksum of the header.
    pub crc32_checksum: u32,
    /// Reserved bytes of the header.
    pub reserved: [u8; 4],
    /// Location (in sectors) of the primary header.
    pub primary_lba: u64,
    /// Location (in sectors) of the backup header.
    pub backup_lba: u64,
    /// Location (in sectors) of the first usable sector.
    pub first_usable_lba: u64,
    /// Location (in sectors) of the last usable sector.
    pub last_usable_lba: u64,
    /// 16 bytes representing the UUID of the GPT.
    pub disk_guid: [u8; 16],
    /// Location (in sectors) of the partition entries array.
    pub partition_entry_lba: u64,
    /// Number of partition entries in the array.
    ///
    /// The layout of the GPT and the partition entries of [`GPT`] depend on it: use
    /// [`GPT::resize_partition_entry_array`] to change it. Setting it by hand only makes the next
    /// write fail.
    pub number_of_partition_entries: u32,
    /// Size (in bytes) of a partition entry.
    pub size_of_partition_entry: u32,
    /// CRC32 checksum of the partition array.
    pub partition_entry_array_crc32: u32,
}

impl GPTHeader {
    #[cfg(feature = "std")]
    /// Make a new GPT header based on a reader. (This operation does not write anything to disk!)
    ///
    /// # Errors
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned.
    ///
    /// The disk has to be large enough for a GPT, or [`Error::DiskTooSmall`] is returned.
    pub fn new_from<R>(reader: &mut R, sector_size: u64, disk_guid: [u8; 16]) -> Result<GPTHeader>
    where
        R: Read + Seek,
    {
        let mut gpt = GPTHeader::blank(disk_guid);
        gpt.update_from(reader, sector_size)?;

        Ok(gpt)
    }

    /// Make a new GPT header for a disk of `disk_size_bytes` bytes, without doing any I/O.
    ///
    /// With `std`, [`GPTHeader::new_from`] takes the disk size from the disk.
    ///
    /// # Errors
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned.
    ///
    /// The disk has to be large enough for a GPT, or [`Error::DiskTooSmall`] is returned.
    ///
    /// # Examples
    ///
    /// ```
    /// let header = gptman::GPTHeader::new(512, 100 * 512, [0xff; 16])
    ///     .expect("could not make a GPT header");
    /// assert_eq!(header.backup_lba, 99);
    /// ```
    pub fn new(sector_size: u64, disk_size_bytes: u64, disk_guid: [u8; 16]) -> Result<GPTHeader> {
        let mut gpt = GPTHeader::blank(disk_guid);
        gpt.update_from_disk_size(disk_size_bytes, sector_size)?;

        Ok(gpt)
    }

    fn blank(disk_guid: [u8; 16]) -> GPTHeader {
        GPTHeader {
            signature: [0x45, 0x46, 0x49, 0x20, 0x50, 0x41, 0x52, 0x54],
            revision: [0x00, 0x00, 0x01, 0x00],
            header_size: 92,
            crc32_checksum: 0,
            reserved: [0; 4],
            primary_lba: 1,
            backup_lba: 0,
            first_usable_lba: 0,
            last_usable_lba: 0,
            disk_guid,
            partition_entry_lba: 2,
            number_of_partition_entries: 128,
            size_of_partition_entry: 128,
            partition_entry_array_crc32: 0,
        }
    }

    #[cfg(feature = "std")]
    /// Read a GPT header from a reader.
    ///
    /// The header is decoded and validated like [`GPTHeader::from_bytes`] does.
    ///
    /// # Implementation notes
    ///
    /// The field `last_usable_lba` is not updated to reflect the actual size of the disk. You must
    /// do this yourself by calling `update_from`.
    ///
    /// Only the 92 bytes of the header are read, which is part of a sector: a disk device that
    /// refuses partial reads, like those of FreeBSD, returns [`Error::Io`]. Read the whole sector
    /// and decode its first 92 bytes with [`GPTHeader::from_bytes`] instead, or read the whole GPT
    /// with [`GPT::read_from`].
    pub fn read_from<R>(reader: &mut R) -> Result<GPTHeader>
    where
        R: Read + Seek + ?Sized,
    {
        let mut bytes = [0; 92];
        reader.read_exact(&mut bytes)?;
        GPTHeader::from_bytes(&bytes)
    }

    /// Decode a GPT header from its on-disk representation.
    ///
    /// The signature, the revision, the header size and the CRC32 checksum must be the ones the
    /// specification requires. The partition entry size must be 128 bytes, the only size gptman
    /// reads and writes, and the partition entry array must not exceed
    /// `MAX_PARTITION_ENTRY_ARRAY_SIZE` bytes, so that a header read from an untrusted image
    /// cannot request an unreasonable allocation.
    pub fn from_bytes(bytes: &[u8; 92]) -> Result<GPTHeader> {
        let gpt = GPTHeader {
            signature: bytes[0..8].try_into().unwrap(),
            revision: bytes[8..12].try_into().unwrap(),
            header_size: u32::from_le_bytes(bytes[12..16].try_into().unwrap()),
            crc32_checksum: u32::from_le_bytes(bytes[16..20].try_into().unwrap()),
            reserved: bytes[20..24].try_into().unwrap(),
            primary_lba: u64::from_le_bytes(bytes[24..32].try_into().unwrap()),
            backup_lba: u64::from_le_bytes(bytes[32..40].try_into().unwrap()),
            first_usable_lba: u64::from_le_bytes(bytes[40..48].try_into().unwrap()),
            last_usable_lba: u64::from_le_bytes(bytes[48..56].try_into().unwrap()),
            disk_guid: bytes[56..72].try_into().unwrap(),
            partition_entry_lba: u64::from_le_bytes(bytes[72..80].try_into().unwrap()),
            number_of_partition_entries: u32::from_le_bytes(bytes[80..84].try_into().unwrap()),
            size_of_partition_entry: u32::from_le_bytes(bytes[84..88].try_into().unwrap()),
            partition_entry_array_crc32: u32::from_le_bytes(bytes[88..92].try_into().unwrap()),
        };

        if &gpt.signature != b"EFI PART" {
            return Err(Error::InvalidSignature);
        }

        if gpt.revision != [0x00, 0x00, 0x01, 0x00] {
            return Err(Error::InvalidRevision);
        }

        if gpt.header_size != 92 {
            return Err(Error::InvalidHeaderSize);
        }

        let sum = gpt.generate_crc32_checksum();
        if gpt.crc32_checksum != sum {
            return Err(Error::InvalidChecksum(gpt.crc32_checksum, sum));
        }

        gpt.check_partition_entry_array()?;

        Ok(gpt)
    }

    /// Encode the GPT header to its on-disk representation.
    pub fn to_bytes(&self) -> [u8; 92] {
        let mut bytes = [0; 92];
        bytes[0..8].copy_from_slice(&self.signature);
        bytes[8..12].copy_from_slice(&self.revision);
        bytes[12..16].copy_from_slice(&self.header_size.to_le_bytes());
        bytes[16..20].copy_from_slice(&self.crc32_checksum.to_le_bytes());
        bytes[20..24].copy_from_slice(&self.reserved);
        bytes[24..32].copy_from_slice(&self.primary_lba.to_le_bytes());
        bytes[32..40].copy_from_slice(&self.backup_lba.to_le_bytes());
        bytes[40..48].copy_from_slice(&self.first_usable_lba.to_le_bytes());
        bytes[48..56].copy_from_slice(&self.last_usable_lba.to_le_bytes());
        bytes[56..72].copy_from_slice(&self.disk_guid);
        bytes[72..80].copy_from_slice(&self.partition_entry_lba.to_le_bytes());
        bytes[80..84].copy_from_slice(&self.number_of_partition_entries.to_le_bytes());
        bytes[84..88].copy_from_slice(&self.size_of_partition_entry.to_le_bytes());
        bytes[88..92].copy_from_slice(&self.partition_entry_array_crc32.to_le_bytes());
        bytes
    }

    /// Check that the partition entry array of this header is one gptman can read and write.
    fn check_partition_entry_array(&self) -> Result<()> {
        if self.size_of_partition_entry != 128 {
            return Err(Error::InvalidPartitionEntrySize(
                self.size_of_partition_entry,
            ));
        }

        let size =
            u64::from(self.number_of_partition_entries) * u64::from(self.size_of_partition_entry);
        if size > MAX_PARTITION_ENTRY_ARRAY_SIZE {
            return Err(Error::InvalidPartitionEntryArraySize(size));
        }

        Ok(())
    }

    #[cfg(feature = "std")]
    /// Read and validate the partition entry array that belongs to this header.
    ///
    /// Seeks the reader to the array with `partition_entry_lba` and `sector_size`, reads the
    /// sectors it spans one whole sector at a time, then verifies `partition_entry_array_crc32`
    /// against the bytes of the entries.
    ///
    /// # Errors
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned.
    pub fn read_partitions<R>(
        &self,
        reader: &mut R,
        sector_size: u64,
    ) -> Result<Vec<GPTPartitionEntry>>
    where
        R: Read + Seek + ?Sized,
    {
        let mut array = ArrayReader::new(self.clone(), sector_size)?;
        let mut sectors = SectorReader::new(reader, sector_size);
        while let Some(lba) = array.next_lba() {
            array.feed(sectors.read(lba)?);
        }

        array.finish()
    }

    #[cfg(feature = "std")]
    /// Write the GPT header into a writer. This operation will update the CRC32 checksums of the
    /// current struct and seek to the location `primary_lba` before trying to write to disk.
    ///
    /// # Implementation notes
    ///
    /// Only whole sectors are written: the partition entry array first (in a single write), then
    /// the sector of the header. The bytes that follow the header in its sector and the ones that
    /// follow the partition entry array in its last sector are reserved by UEFI and are zeroed.
    ///
    /// This function writes only one copy of the GPT and does not flush the writer. See
    /// [`GPT::write_into`] to write both copies in a way that survives an interruption.
    ///
    /// # Errors
    ///
    /// The header has to be one gptman can read back: a size of 92 bytes, a partition entry size
    /// of 128 bytes, and as many partition entries as `number_of_partition_entries`. The partition
    /// entry array must not overlap the protective MBR, either header or the usable sectors, nor
    /// end past the last header, and the usable sectors must not be empty or hold either header,
    /// or [`Error::InvalidPartitionEntryArrayLayout`] is returned.
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned.
    pub fn write_into<W>(
        &mut self,
        writer: &mut W,
        sector_size: u64,
        partitions: &[GPTPartitionEntry],
    ) -> Result<()>
    where
        W: Write + Seek + ?Sized,
    {
        let chunks = self.prepare(sector_size, partitions)?;
        write_chunks(writer, sector_size, chunks)
    }

    #[cfg(feature = "alloc")]
    // Checks that this copy of the GPT can be written, updates its CRC32 checksums and returns the
    // chunks to write (see `chunks`). Nothing is written, so a caller writing several copies can
    // prepare all of them before touching the disk.
    fn prepare(
        &mut self,
        sector_size: u64,
        partitions: &[GPTPartitionEntry],
    ) -> Result<[Chunk; 2]> {
        if self.header_size != 92 {
            return Err(Error::InvalidHeaderSize);
        }
        self.check_partition_entry_array()?;
        self.check_layout(sector_size)?;
        self.update_partition_entry_array_crc32(partitions)?;
        self.update_crc32_checksum();

        self.chunks(sector_size, partitions)
    }

    // Nothing else checks the layout: `number_of_partition_entries` is a public field, and a header
    // read from a disk written by another tool can describe any layout, so writing such a copy
    // would overwrite a header or the start of the usable sectors.
    #[cfg(feature = "alloc")]
    fn check_layout(&self, sector_size: u64) -> Result<()> {
        check_sector_size(sector_size)?;

        let usable = self.first_usable_lba..=self.last_usable_lba;
        if usable.is_empty()
            || usable.contains(&self.primary_lba)
            || usable.contains(&self.backup_lba)
        {
            return Err(Error::InvalidPartitionEntryArrayLayout);
        }

        let array_sectors = (u64::from(self.number_of_partition_entries)
            * u64::from(self.size_of_partition_entry))
        .div_ceil(sector_size);
        let start = self.partition_entry_lba;
        let end = start
            .checked_add(array_sectors)
            .ok_or(Error::InvalidPartitionEntryArrayLayout)?;
        let array = start..end;

        if array.contains(&0)
            || array.contains(&self.primary_lba)
            || array.contains(&self.backup_lba)
            || (start < end && start <= *usable.end() && *usable.start() < end)
            || (start < end && end > self.primary_lba.max(self.backup_lba))
        {
            return Err(Error::InvalidPartitionEntryArrayLayout);
        }

        Ok(())
    }

    #[cfg(feature = "alloc")]
    // Returns the data to write for this copy of the GPT, in the order it must be written: the
    // partition entry array first, the header last. A copy is valid only once its header matches
    // its partition entry array, so the header is what commits it.
    //
    // Every chunk starts at a byte offset that fits in a `u64`, so a std writer can seek to it.
    fn chunks(&self, sector_size: u64, partitions: &[GPTPartitionEntry]) -> Result<[Chunk; 2]> {
        // NOTE: a sector size of zero would divide by zero in `next_multiple_of` below, and one
        //       smaller than the header would truncate it, and the caller of a raw
        //       `GPTHeader::write_into` is free to pass either.
        let sector_size_bytes = check_sector_size(sector_size)?;

        let mut entries = Vec::with_capacity(
            self.number_of_partition_entries as usize * self.size_of_partition_entry as usize,
        );
        for partition in &partitions[..self.number_of_partition_entries as usize] {
            entries.extend_from_slice(&partition.to_bytes());
        }
        entries.resize(entries.len().next_multiple_of(sector_size_bytes), 0);

        let mut header = self.to_bytes().to_vec();
        header.resize(sector_size_bytes, 0);

        for lba in [self.partition_entry_lba, self.primary_lba] {
            lba.checked_mul(sector_size).ok_or(Error::Overflow)?;
        }

        Ok([
            Chunk {
                lba: self.partition_entry_lba,
                data: entries,
            },
            Chunk {
                lba: self.primary_lba,
                data: header,
            },
        ])
    }

    /// Generate the CRC32 checksum of the partition header only.
    pub fn generate_crc32_checksum(&self) -> u32 {
        let mut bytes = self.to_bytes();
        bytes[16..20].copy_from_slice(&0u32.to_le_bytes());
        crc32::checksum(&bytes)
    }

    /// Update the CRC32 checksum of this header.
    pub fn update_crc32_checksum(&mut self) {
        self.crc32_checksum = self.generate_crc32_checksum();
    }

    /// Generate the CRC32 checksum of the partition entry array.
    ///
    /// # Errors
    ///
    /// The array has to be the one this header describes: as many entries as
    /// `number_of_partition_entries`.
    pub fn generate_partition_entry_array_crc32(
        &self,
        partitions: &[GPTPartitionEntry],
    ) -> Result<u32> {
        self.check_partition_entry_array()?;
        self.check_partitions_len(partitions)?;

        let mut crc = crc32::Crc32::new();
        for x in partitions {
            crc.update(&x.to_bytes());
        }

        Ok(crc.finalize())
    }

    /// Update the CRC32 checksum of the partition entry array.
    ///
    /// # Errors
    ///
    /// The array has to be the one this header describes: as many entries as
    /// `number_of_partition_entries`.
    pub fn update_partition_entry_array_crc32(
        &mut self,
        partitions: &[GPTPartitionEntry],
    ) -> Result<()> {
        self.partition_entry_array_crc32 = self.generate_partition_entry_array_crc32(partitions)?;
        Ok(())
    }

    /// Check that `partitions` holds exactly the entries this header describes.
    fn check_partitions_len(&self, partitions: &[GPTPartitionEntry]) -> Result<()> {
        if partitions.len() != self.number_of_partition_entries as usize {
            return Err(Error::InvalidPartitionEntryCount(
                partitions.len() as u64,
                u64::from(self.number_of_partition_entries),
            ));
        }

        Ok(())
    }

    #[cfg(feature = "std")]
    /// Updates the header to match the disk the seeker is on, reading its size from the end of it.
    /// `first_usable_lba`, `last_usable_lba`, `primary_lba`, `backup_lba`, `partition_entry_lba`
    /// will be updated after this operation. The partition entry array of a primary copy stays
    /// where it is, and so does a first usable LBA past the end of that array, so the sectors
    /// before them (where `sgdisk -j` leaves room for a bootloader) are never written over.
    ///
    /// # Errors
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned.
    ///
    /// The disk has to hold everything up to the first usable LBA, at least one usable sector, the
    /// backup partition entry array and the backup header, or [`Error::DiskTooSmall`] is returned
    /// and the header is left unchanged.
    pub fn update_from<S>(&mut self, seeker: &mut S, sector_size: u64) -> Result<()>
    where
        S: Seek + ?Sized,
    {
        check_sector_size(sector_size)?;
        let len = seeker.seek(SeekFrom::End(0))?;

        self.update_from_disk_size(len, sector_size)
    }

    /// Updates the header to match a disk of `disk_size_bytes` bytes, like
    /// [`GPTHeader::update_from`] does but without doing any I/O.
    ///
    /// # Errors
    ///
    /// The errors of [`GPTHeader::update_from`], and the header is left unchanged on error.
    pub fn update_from_disk_size(&mut self, disk_size_bytes: u64, sector_size: u64) -> Result<()> {
        check_sector_size(sector_size)?;
        let array_sectors = (u64::from(self.number_of_partition_entries)
            * u64::from(self.size_of_partition_entry))
        .div_ceil(sector_size);

        let layout = self.layout(disk_size_bytes / sector_size, array_sectors)?;
        self.apply_layout(layout);

        Ok(())
    }

    // Returns `(last_lba, first_usable_lba, last_usable_lba)` for a disk of `len` sectors and
    // partition entry arrays of `array_sectors` sectors. It changes nothing, so a caller that
    // checks everything before applying the layout leaves the header as it was on error.
    //
    // The first usable LBA only ever grows: a larger one than the array needs can keep a
    // bootloader out of the partitions, and the backup copy has no other way to know how far the
    // primary array goes.
    fn layout(&self, len: u64, array_sectors: u64) -> Result<(u64, u64, u64)> {
        let first_usable_lba = self
            .primary_array_lba()
            .checked_add(array_sectors)
            .ok_or(Error::DiskTooSmall)?
            .max(self.first_usable_lba);
        let min_len = first_usable_lba
            .checked_add(array_sectors)
            .and_then(|x| x.checked_add(2))
            .ok_or(Error::DiskTooSmall)?;
        if len < min_len {
            return Err(Error::DiskTooSmall);
        }

        let last_lba = len - 1;
        Ok((last_lba, first_usable_lba, last_lba - array_sectors - 1))
    }

    // A backup copy does not know where the primary array is, so it takes LBA 2, where UEFI puts
    // it. A primary copy whose array would start in the protective MBR or its own header does too.
    fn primary_array_lba(&self) -> u64 {
        if self.is_primary() && self.partition_entry_lba >= 2 {
            self.partition_entry_lba
        } else {
            2
        }
    }

    fn apply_layout(&mut self, (last_lba, first_usable_lba, last_usable_lba): (u64, u64, u64)) {
        if self.primary_lba == 1 {
            self.backup_lba = last_lba;
        } else {
            self.primary_lba = last_lba;
        }
        self.last_usable_lba = last_usable_lba;
        self.first_usable_lba = first_usable_lba;
        self.partition_entry_lba = if self.is_primary() {
            self.primary_array_lba()
        } else {
            last_usable_lba + 1
        };
    }

    /// Returns `true` if the `GPTHeader` is a primary copy (the header is located at the beginning
    /// of the disk).
    pub fn is_primary(&self) -> bool {
        self.primary_lba == 1
    }

    /// Returns `true` if the `GPTHeader` is a backup copy (the header is located at the end of the
    /// disk).
    ///
    /// Note that when the header is a backup copy, the `primary_lba` is the LBA of the backup copy
    /// and the `backup_lba` is the LBA of the primary copy.
    pub fn is_backup(&self) -> bool {
        !self.is_primary()
    }
}

// Checks that a sector size is one gptman supports, a power of two of at least 512 bytes, and
// returns it as a `usize`. Every logical block size in use is one, and it guarantees that a sector
// holds the 92 bytes of a header and a whole number of 128-byte partition entries.
fn check_sector_size(sector_size: u64) -> Result<usize> {
    if sector_size < 512 || !sector_size.is_power_of_two() {
        return Err(Error::InvalidSectorSize(sector_size));
    }

    usize::try_from(sector_size).map_err(|_| Error::InvalidSectorSize(sector_size))
}

#[cfg(feature = "std")]
fn write_chunks<W>(
    writer: &mut W,
    sector_size: u64,
    chunks: impl IntoIterator<Item = Chunk>,
) -> Result<()>
where
    W: Write + Seek + ?Sized,
{
    for chunk in chunks {
        write_chunk(writer, sector_size, &chunk)?;
    }

    Ok(())
}

#[cfg(feature = "std")]
fn write_chunk<W>(writer: &mut W, sector_size: u64, chunk: &Chunk) -> Result<()>
where
    W: Write + Seek + ?Sized,
{
    let offset = chunk.lba.checked_mul(sector_size).ok_or(Error::Overflow)?;
    writer.seek(SeekFrom::Start(offset))?;
    writer.write_all(&chunk.data)?;

    Ok(())
}

// Reads whole sectors for a sans-IO reader, seeking only when the sector asked for is not the one
// that follows the last one read.
#[cfg(feature = "std")]
struct SectorReader<'a, R: ?Sized> {
    reader: &'a mut R,
    sector_size: u64,
    buf: Vec<u8>,
    next: Option<u64>,
}

#[cfg(feature = "std")]
impl<'a, R> SectorReader<'a, R>
where
    R: Read + Seek + ?Sized,
{
    // The callers have checked the sector size with `check_sector_size`, so it fits in a `usize`.
    fn new(reader: &'a mut R, sector_size: u64) -> SectorReader<'a, R> {
        SectorReader {
            reader,
            sector_size,
            buf: vec![0; sector_size as usize],
            next: None,
        }
    }

    fn read(&mut self, lba: u64) -> Result<&[u8]> {
        // NOTE: after an error, the position of the reader is unknown.
        let next = self.next.take();
        if next != Some(lba) {
            let offset = lba.checked_mul(self.sector_size).ok_or(Error::Overflow)?;
            self.reader.seek(SeekFrom::Start(offset))?;
        }
        self.reader.read_exact(&mut self.buf)?;
        self.next = lba.checked_add(1);

        Ok(&self.buf)
    }
}

/// A partition's name.
///
/// The name is kept as the 36 UTF-16LE code units the specification gives it, exactly as they
/// are on disk, and decoded only when it is displayed. A name read from a disk that holds
/// garbage after its null terminator therefore survives a write unchanged, and the value stays
/// 72 bytes, the size of a partition entry's name field.
///
/// # Examples
///
/// Basic usage:
/// ```
/// let name: gptman::PartitionName = "A Robot Named Fight!".into();
///
/// assert_eq!(name.to_string(), "A Robot Named Fight!");
/// ```
///
/// A name that does not fit in 36 UTF-16 code units is truncated:
/// ```
/// let name: gptman::PartitionName = "0123456789012345678901234567890123456789".into();
///
/// assert_eq!(name.to_string(), "012345678901234567890123456789012345");
/// ```
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PartitionName {
    raw_buf: [u16; 36],
}

impl PartitionName {
    /// The code units of the name, up to the first null one.
    fn units(&self) -> &[u16] {
        let end = self
            .raw_buf
            .iter()
            .position(|x| *x == 0)
            .unwrap_or(self.raw_buf.len());
        &self.raw_buf[..end]
    }

    /// Decode a partition name from its on-disk representation: 36 UTF-16LE code units.
    ///
    /// The name stops at the first null code unit; anything after it is kept so that a name
    /// encoded again, or used for a checksum, is byte-for-byte identical to what was read.
    pub fn from_bytes(bytes: &[u8; 72]) -> PartitionName {
        let mut raw_buf = [0; 36];
        for (i, x) in raw_buf.iter_mut().enumerate() {
            *x = u16::from_le_bytes(bytes[2 * i..2 * i + 2].try_into().unwrap());
        }

        PartitionName { raw_buf }
    }

    /// Encode the partition name to its on-disk representation.
    ///
    /// The bytes read from disk are used rather than the decoded name, so that garbage left after
    /// the null terminator of a name read from disk is written back unchanged.
    pub fn to_bytes(&self) -> [u8; 72] {
        let mut bytes = [0; 72];
        for (i, x) in self.raw_buf.iter().enumerate() {
            bytes[2 * i..2 * i + 2].copy_from_slice(&x.to_le_bytes());
        }
        bytes
    }
}

impl core::fmt::Display for PartitionName {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        use core::fmt::Write;

        for x in char::decode_utf16(self.units().iter().copied()) {
            match x {
                Ok(c) => f.write_char(c)?,
                Err(_) => f.write_char(char::REPLACEMENT_CHARACTER)?,
            }
        }

        Ok(())
    }
}

impl core::fmt::Debug for PartitionName {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        use core::fmt::Write;

        // NOTE: the raw buffer is 36 numbers, which is never what a caller wants to see in a log.
        // The decoded name is written the way `str` is, quoted with its characters escaped.
        // `str` does not escape the single quote, so neither does this.
        f.write_char('"')?;
        for x in char::decode_utf16(self.units().iter().copied()) {
            let c = x.unwrap_or(char::REPLACEMENT_CHARACTER);
            if c == '\'' {
                f.write_char(c)?;
                continue;
            }
            for x in c.escape_debug() {
                f.write_char(x)?;
            }
        }
        f.write_char('"')
    }
}

impl From<&str> for PartitionName {
    fn from(value: &str) -> PartitionName {
        let mut raw_buf = [0; 36];
        for (i, x) in value.encode_utf16().take(36).enumerate() {
            raw_buf[i] = x;
        }

        PartitionName { raw_buf }
    }
}

/// A GPT partition's entry in the partition array.
///
/// # Examples
///
/// Basic usage:
/// ```
/// # #[cfg(feature = "std")] {
/// let ss = 512;
/// let data = vec![0; 100 * ss as usize];
/// let mut cur = std::io::Cursor::new(data);
/// let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
///     .expect("could not create partition table");
///
/// // NOTE: partition entries starts at 1
/// gpt[1] = gptman::GPTPartitionEntry {
///     partition_type_guid: [0xff; 16],
///     unique_partition_guid: [0xff; 16],
///     starting_lba: gpt.header.first_usable_lba,
///     ending_lba: gpt.header.last_usable_lba,
///     attribute_bits: 0,
///     partition_name: "A Robot Named Fight!".into(),
/// };
///
/// assert_eq!(gpt[1].partition_name.to_string(), "A Robot Named Fight!");
/// # }
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GPTPartitionEntry {
    /// 16 bytes representing the UUID of the partition's type.
    pub partition_type_guid: [u8; 16],
    /// 16 bytes representing the UUID of the partition.
    pub unique_partition_guid: [u8; 16],
    /// The position (in sectors) of the first sector (used) of the partition.
    pub starting_lba: u64,
    /// The position (in sectors) of the last sector (used) of the partition.
    pub ending_lba: u64,
    /// The attribute bits.
    ///
    /// See [Wikipedia's page](https://en.wikipedia.org/wiki/GUID_Partition_Table#Partition_entries_(LBA_2%E2%80%9333))
    /// for more information.
    pub attribute_bits: u64,
    /// The partition name.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// let name: gptman::PartitionName = "A Robot Named Fight!".into();
    ///
    /// assert_eq!(name.to_string(), "A Robot Named Fight!");
    /// ```
    pub partition_name: PartitionName,
}

impl GPTPartitionEntry {
    /// Creates an empty partition entry
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// let data = vec![0; 100 * ss as usize];
    /// let mut cur = std::io::Cursor::new(data);
    /// let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    ///     .expect("could not create partition table");
    ///
    /// gpt[1] = gptman::GPTPartitionEntry::empty();
    ///
    /// // NOTE: an empty partition entry is considered as not allocated
    /// assert!(gpt[1].is_unused());
    /// # }
    /// ```
    pub fn empty() -> GPTPartitionEntry {
        GPTPartitionEntry {
            partition_type_guid: [0; 16],
            unique_partition_guid: [0; 16],
            starting_lba: 0,
            ending_lba: 0,
            attribute_bits: 0,
            partition_name: "".into(),
        }
    }

    #[cfg(feature = "std")]
    /// Read a partition entry from the reader at the current position.
    ///
    /// The entry is decoded like [`GPTPartitionEntry::from_bytes`] does.
    ///
    /// Only the 128 bytes of the entry are read, which is part of a sector: a disk device that
    /// refuses partial reads, like those of FreeBSD, returns [`Error::Io`]. Read whole sectors and
    /// decode each entry with [`GPTPartitionEntry::from_bytes`] instead, or read the whole array
    /// with [`GPTHeader::read_partitions`].
    pub fn read_from<R>(reader: &mut R) -> Result<GPTPartitionEntry>
    where
        R: Read + ?Sized,
    {
        let mut bytes = [0; 128];
        reader.read_exact(&mut bytes)?;
        Ok(GPTPartitionEntry::from_bytes(&bytes))
    }

    /// Decode a partition entry from its on-disk representation.
    pub fn from_bytes(bytes: &[u8; 128]) -> GPTPartitionEntry {
        GPTPartitionEntry {
            partition_type_guid: bytes[0..16].try_into().unwrap(),
            unique_partition_guid: bytes[16..32].try_into().unwrap(),
            starting_lba: u64::from_le_bytes(bytes[32..40].try_into().unwrap()),
            ending_lba: u64::from_le_bytes(bytes[40..48].try_into().unwrap()),
            attribute_bits: u64::from_le_bytes(bytes[48..56].try_into().unwrap()),
            partition_name: PartitionName::from_bytes(bytes[56..128].try_into().unwrap()),
        }
    }

    /// Encode the partition entry to its on-disk representation.
    pub fn to_bytes(&self) -> [u8; 128] {
        let mut bytes = [0; 128];
        bytes[0..16].copy_from_slice(&self.partition_type_guid);
        bytes[16..32].copy_from_slice(&self.unique_partition_guid);
        bytes[32..40].copy_from_slice(&self.starting_lba.to_le_bytes());
        bytes[40..48].copy_from_slice(&self.ending_lba.to_le_bytes());
        bytes[48..56].copy_from_slice(&self.attribute_bits.to_le_bytes());
        bytes[56..128].copy_from_slice(&self.partition_name.to_bytes());
        bytes
    }

    /// Returns `true` if the partition entry is not used (type GUID == `[0; 16]`)
    pub fn is_unused(&self) -> bool {
        self.partition_type_guid == [0; 16]
    }

    /// Returns `true` if the partition entry is used (type GUID != `[0; 16]`)
    pub fn is_used(&self) -> bool {
        !self.is_unused()
    }

    /// Returns the number of sectors in the partition. A partition entry must always be 1 sector
    /// long at minimum.
    ///
    /// # Errors
    ///
    /// This function will return an error if the `ending_lba` is lesser than the `starting_lba`,
    /// and `Error::Overflow` if the partition covers all 2^64 sectors, a size a `u64` cannot hold.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// let data = vec![0; 100 * ss as usize];
    /// let mut cur = std::io::Cursor::new(data);
    /// let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    ///     .expect("could not create partition table");
    ///
    /// gpt[1] = gptman::GPTPartitionEntry {
    ///     partition_type_guid: [0xff; 16],
    ///     unique_partition_guid: [0xff; 16],
    ///     starting_lba: gpt.header.first_usable_lba,
    ///     ending_lba: gpt.header.last_usable_lba,
    ///     attribute_bits: 0,
    ///     partition_name: "A Robot Named Fight!".into(),
    /// };
    ///
    /// assert_eq!(
    ///     gpt[1].size().ok(),
    ///     Some(gpt.header.last_usable_lba + 1 - gpt.header.first_usable_lba)
    /// );
    /// # }
    /// ```
    pub fn size(&self) -> Result<u64> {
        if self.ending_lba < self.starting_lba {
            return Err(Error::InvalidPartitionBoundaries);
        }

        (self.ending_lba - self.starting_lba)
            .checked_add(1)
            .ok_or(Error::Overflow)
    }

    /// Get the range of sectors covered by a partition.
    ///
    /// # Errors
    ///
    /// This function will return an error if the partition is unused or if
    /// `ending_lba` is lesser than the `starting_lba`.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// let data = vec![0; 100 * ss as usize];
    /// let mut cur = std::io::Cursor::new(data);
    /// let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    ///     .expect("could not create partition table");
    /// gpt[1] = gptman::GPTPartitionEntry {
    ///     partition_type_guid: [0xff; 16],
    ///     unique_partition_guid: [0xff; 16],
    ///     starting_lba: 2048,
    ///     ending_lba: 4096,
    ///     attribute_bits: 0,
    ///     partition_name: "A Robot Named Fight!".into(),
    /// };
    ///
    /// assert_eq!(gpt[1].range().unwrap(), 2048..=4096);
    /// # }
    /// ```
    pub fn range(&self) -> Result<RangeInclusive<u64>> {
        if self.is_unused() {
            return Err(Error::UnusedPartition);
        }
        if self.ending_lba < self.starting_lba {
            return Err(Error::InvalidPartitionBoundaries);
        }

        Ok(self.starting_lba..=self.ending_lba)
    }
}

/// The outcome of reading each copy of a GPT, as returned by [`GPT::probe`].
#[cfg(feature = "alloc")]
#[derive(Debug)]
#[non_exhaustive]
pub struct GPTProbe {
    /// The GPT read from the primary copy, at the start of the disk.
    pub primary: Result<GPT>,
    /// The GPT read from the backup copy, at the end of the disk or, failing that, where the
    /// primary header says it is.
    ///
    /// Its header is the backup header, so [`GPT::is_backup`] returns `true` for it, and its
    /// `primary_lba` is the LBA it was read at.
    pub backup: Result<GPT>,
}

/// A type representing a GUID partition table including its partitions, the sector size of the
/// disk and the alignment of the partitions to the sectors.
///
/// # Examples
///
/// Read an existing GPT on a reader and list its partitions:
/// ```
/// # #[cfg(feature = "std")] {
/// let mut f = std::fs::File::open("tests/fixtures/disk1.img")
///     .expect("could not open disk");
/// let gpt = gptman::GPT::find_from(&mut f)
///     .expect("could not find GPT");
///
/// println!("Disk GUID: {:?}", gpt.header.disk_guid);
///
/// for (i, p) in gpt.iter() {
///     if p.is_used() {
///         println!("Partition #{}: type = {:?}, size = {} bytes, starting lba = {}",
///             i,
///             p.partition_type_guid,
///             p.size().unwrap() * gpt.sector_size,
///             p.starting_lba);
///     }
/// }
/// # }
/// ```
#[cfg(feature = "alloc")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GPT {
    /// Sector size of the disk.
    ///
    /// You should not change this, otherwise the starting locations of your partitions will be
    /// different in bytes.
    pub sector_size: u64,
    /// GPT partition header (disk GUID, first/last usable LBA, etc...)
    pub header: GPTHeader,
    partitions: Vec<GPTPartitionEntry>,
    /// Partitions alignment (in sectors)
    ///
    /// This field change the behavior of the methods `get_maximum_partition_size()`,
    /// `find_free_sectors()`, `find_first_place()`, `find_last_place()` and `find_optimal_place()`
    /// so they return only values aligned to the alignment.
    ///
    /// # Panics
    ///
    /// The value must be greater than 0, otherwise you will encounter divisions by zero.
    pub align: u64,
}

#[cfg(feature = "alloc")]
impl GPT {
    #[cfg(feature = "std")]
    /// Make a new GPT based on a reader. (This operation does not write anything to disk!)
    ///
    /// # Errors
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned.
    ///
    /// The disk has to be large enough for a GPT, or [`Error::DiskTooSmall`] is returned.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// let data = vec![0; 100 * ss as usize];
    /// let mut cur = std::io::Cursor::new(data);
    /// let gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    ///     .expect("could not make a partition table");
    /// # }
    /// ```
    pub fn new_from<R>(reader: &mut R, sector_size: u64, disk_guid: [u8; 16]) -> Result<GPT>
    where
        R: Read + Seek,
    {
        let header = GPTHeader::new_from(reader, sector_size, disk_guid)?;

        Ok(GPT::with_header(sector_size, header))
    }

    /// Make a new GPT for a disk of `disk_size_bytes` bytes, without doing any I/O.
    ///
    /// With `std`, [`GPT::new_from`] takes the disk size from the disk.
    ///
    /// # Errors
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned.
    ///
    /// The disk has to be large enough for a GPT, or [`Error::DiskTooSmall`] is returned.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "alloc")] {
    /// let ss = 512;
    /// let gpt = gptman::GPT::new(ss, 100 * ss, [0xff; 16])
    ///     .expect("could not make a partition table");
    /// assert_eq!(gpt.header.backup_lba, 99);
    /// # }
    /// ```
    pub fn new(sector_size: u64, disk_size_bytes: u64, disk_guid: [u8; 16]) -> Result<GPT> {
        let header = GPTHeader::new(sector_size, disk_size_bytes, disk_guid)?;

        Ok(GPT::with_header(sector_size, header))
    }

    fn with_header(sector_size: u64, header: GPTHeader) -> GPT {
        GPT {
            sector_size,
            partitions: vec![
                GPTPartitionEntry::empty();
                header.number_of_partition_entries as usize
            ],
            header,
            align: DEFAULT_ALIGN,
        }
    }

    /// Start reading the GPT of a disk of `disk_size_bytes` bytes, without doing any I/O: the
    /// returned reader asks for the sectors to read one at a time, and reads the backup copy when
    /// the primary one cannot be read, as [`GPT::read_from`] does.
    ///
    /// With `std`, [`GPT::read_from`] does the I/O for you. See [`GPTReader`] for an example.
    ///
    /// # Errors
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned.
    pub fn reader(sector_size: u64, disk_size_bytes: u64) -> Result<GPTReader> {
        check_sector_size(sector_size)?;
        Ok(GPTReader(Copies::new(
            sector_size,
            Ok(last_lba(disk_size_bytes, sector_size)),
            false,
        )?))
    }

    /// Start reading both copies of the GPT of a disk of `disk_size_bytes` bytes, without doing
    /// any I/O, as [`GPT::probe`] does. The returned reader asks for the sectors to read one at a
    /// time, like [`GPTReader`].
    ///
    /// # Errors
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned.
    pub fn probe_reader(sector_size: u64, disk_size_bytes: u64) -> Result<GPTProbeReader> {
        check_sector_size(sector_size)?;
        Ok(GPTProbeReader(Copies::new(
            sector_size,
            Ok(last_lba(disk_size_bytes, sector_size)),
            true,
        )?))
    }

    #[cfg(feature = "std")]
    /// Read the GPT on a reader. This function will try to read the backup header if the primary
    /// header could not be read.
    ///
    /// # Implementation notes
    ///
    /// The field `last_usable_lba` on the header is not updated to reflect the actual size of the
    /// disk. You must do this yourself by calling `update_from`.
    ///
    /// Only whole sectors are read, starting at a sector boundary. Do not wrap a device that
    /// refuses partial reads in a [`std::io::BufReader`]: it reads 8 KiB from wherever the last
    /// seek landed, which need not be a sector boundary.
    ///
    /// # Errors
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned.
    ///
    /// When neither the primary nor the backup GPT can be read, the error that describes the disk
    /// is returned: a damaged GPT over an I/O error, an I/O error over [`Error::InvalidSignature`],
    /// and the primary copy's error over the backup's when the two are of the same kind.
    ///
    /// A header that gives an LBA other than the one it was read at as its own is rejected with
    /// [`Error::InvalidHeaderLocation`]. For the primary header, the backup is then read, so this
    /// is also an error that can be returned when neither copy can be read.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let mut f = std::fs::File::open("tests/fixtures/disk1.img")
    ///     .expect("could not open disk");
    /// let gpt = gptman::GPT::read_from(&mut f, 512)
    ///     .expect("could not read the partition table");
    /// # }
    /// ```
    pub fn read_from<R>(reader: &mut R, sector_size: u64) -> Result<GPT>
    where
        R: Read + Seek + ?Sized,
    {
        check_sector_size(sector_size)?;
        let last_lba = GPT::last_lba(reader, sector_size);
        let mut copies = Copies::new(sector_size, last_lba, false)?;
        copies.drive(reader);

        GPTReader(copies).finish()
    }

    #[cfg(feature = "std")]
    /// Read both copies of the GPT on a reader and report the outcome of each one.
    ///
    /// Where [`GPT::read_from`] returns the first copy that can be read, this function always
    /// reads both, so that a repair tool can tell which copy is damaged and rewrite it from the
    /// other one with [`GPT::write_into`].
    ///
    /// The backup is looked for in the last sector of the disk and, when no valid backup is found
    /// there, at the `backup_lba` given by a valid primary header. A backup found at that LBA
    /// rather than in the last sector is valid but misplaced: the disk has grown since the GPT was
    /// written, and its `header.primary_lba` is not the last LBA. [`GPT::write_into`] writes the
    /// copies where the header says they are, so moving the backup to the end of the disk takes
    /// [`GPTHeader::update_from`] before [`GPT::write_into`].
    ///
    /// The two copies are not compared: two valid copies that describe different partitions or
    /// disk GUIDs are both returned as `Ok`, and comparing them is left to the caller.
    ///
    /// # Errors
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned. Any other error is reported in the
    /// [`GPTProbe`], for the copy it concerns.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let mut f = std::fs::File::open("tests/fixtures/disk1.img")
    ///     .expect("could not open disk");
    /// let probe = gptman::GPT::probe(&mut f, 512)
    ///     .expect("could not probe the disk");
    ///
    /// match (&probe.primary, &probe.backup) {
    ///     (Ok(_), Ok(_)) => println!("both copies are valid"),
    ///     (Err(err), Ok(_)) => println!("the primary GPT cannot be read ({err})"),
    ///     (Ok(_), Err(err)) => println!("the backup GPT cannot be read ({err})"),
    ///     (Err(_), Err(_)) => println!("neither copy can be read"),
    /// }
    /// # }
    /// ```
    pub fn probe<R>(reader: &mut R, sector_size: u64) -> Result<GPTProbe>
    where
        R: Read + Seek + ?Sized,
    {
        check_sector_size(sector_size)?;
        let last_lba = GPT::last_lba(reader, sector_size);
        let mut copies = Copies::new(sector_size, last_lba, true)?;
        copies.drive(reader);

        GPTProbeReader(copies).finish()
    }

    // The error of the seek is reported as the backup copy's, the only one that needs the size.
    #[cfg(feature = "std")]
    fn last_lba<R>(reader: &mut R, sector_size: u64) -> Result<Option<u64>>
    where
        R: Read + Seek + ?Sized,
    {
        let len = reader.seek(SeekFrom::End(0))?;
        Ok(last_lba(len, sector_size))
    }

    #[cfg(feature = "std")]
    /// Find the GPT on a reader. This function reads the GPT with a sector size of 512 and, if no
    /// GPT is found that way or the reader refuses to read 512-byte sectors, tries again with a
    /// sector size of 4096.
    ///
    /// # Implementation notes
    ///
    /// The second attempt is made if no GPT has been found with a sector size of 512, or if the
    /// reader returned an I/O error, because a disk with sectors of 4096 bytes may refuse to read
    /// 512 bytes. In the latter case, the error of the first attempt is returned if the second
    /// attempt found no GPT either or failed with an I/O error too, so that an I/O error is not
    /// hidden behind a guess. If the second attempt found a GPT signature and failed for another
    /// reason, such as a corrupted checksum, that error describes the disk and is returned
    /// instead, because the I/O error at 512 only said that the sector size was wrong.
    ///
    /// A blank disk with sectors of 4096 bytes that refuses partial reads therefore returns an I/O
    /// error and not [`Error::InvalidSignature`], since nothing tells it from a real I/O error.
    ///
    /// # Errors
    ///
    /// The errors of [`GPT::read_from`], including [`Error::InvalidHeaderLocation`], for the
    /// attempt whose error is returned as described above.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let mut f_512 = std::fs::File::open("tests/fixtures/disk1.img")
    ///     .expect("could not open disk");
    /// let gpt_512 = gptman::GPT::find_from(&mut f_512)
    ///     .expect("could not read the partition table");
    ///
    /// let mut f_4096 = std::fs::File::open("tests/fixtures/disk2.img")
    ///     .expect("could not open disk");
    /// let gpt_4096 = gptman::GPT::find_from(&mut f_4096)
    ///     .expect("could not read the partition table");
    /// # }
    /// ```
    pub fn find_from<R>(mut reader: &mut R) -> Result<GPT>
    where
        R: Read + Seek + ?Sized,
    {
        use self::Error::*;

        Self::read_from(&mut reader, 512).or_else(|err_at_512| match err_at_512 {
            InvalidSignature => Self::read_from(&mut reader, 4096),
            err @ Io(_) => Self::read_from(&mut reader, 4096).map_err(|err_at_4096| {
                if matches!(err_at_4096, InvalidSignature | Io(_)) {
                    err
                } else {
                    err_at_4096
                }
            }),
            err => Err(err),
        })
    }

    fn find_alignment(header: &GPTHeader, partitions: &[GPTPartitionEntry]) -> u64 {
        let lbas = partitions
            .iter()
            .filter(|x| x.is_used())
            .map(|x| x.starting_lba)
            .collect::<Vec<_>>();

        if lbas.is_empty() {
            return DEFAULT_ALIGN;
        }

        if lbas.len() == 1 && lbas[0] == header.first_usable_lba {
            return 1;
        }

        (1..=MAX_ALIGN.min(*lbas.iter().max().unwrap_or(&1)))
            .filter(|div| lbas.iter().all(|x| x % div == 0))
            .max()
            .unwrap_or(1)
    }

    fn check_partition_guids(&self) -> Result<()> {
        let mut guids: Vec<_> = self
            .partitions
            .iter()
            .filter(|x| x.is_used())
            .map(|x| x.unique_partition_guid)
            .collect();
        guids.sort_unstable();
        if guids.windows(2).any(|x| x[0] == x[1]) {
            return Err(Error::ConflictPartitionGUID);
        }

        Ok(())
    }

    fn check_partition_boundaries(&self) -> Result<()> {
        if self
            .partitions
            .iter()
            .any(|x| x.ending_lba < x.starting_lba)
        {
            return Err(Error::InvalidPartitionBoundaries);
        }

        let mut partitions: Vec<&GPTPartitionEntry> =
            self.partitions.iter().filter(|x| x.is_used()).collect();
        partitions.sort_unstable_by_key(|x| x.starting_lba);
        let first_available =
            partitions
                .iter()
                .try_fold(self.header.first_usable_lba, |first_available, x| {
                    if x.starting_lba >= first_available {
                        x.ending_lba
                            .checked_add(1)
                            .ok_or(Error::InvalidPartitionBoundaries)
                    } else {
                        Err(Error::InvalidPartitionBoundaries)
                    }
                })?;
        if self
            .header
            .last_usable_lba
            .checked_add(1)
            .is_some_and(|end| first_available > end)
        {
            return Err(Error::InvalidPartitionBoundaries);
        }

        Ok(())
    }

    #[cfg(feature = "std")]
    /// Write the GPT to a writer. This function seeks in the writer by itself to write the primary
    /// header and the backup header at their proper location.
    ///
    /// Returns the backup `GPTHeader` that was written in case of success (or the primary
    /// `GPTHeader` if `self` was using a backup header).
    ///
    /// Note that the checksums are re-calculated, thus updating the header.
    ///
    /// # Durability
    ///
    /// The copy of the GPT that was not read (the backup one, most of the time) is written first,
    /// then [`Write::flush`] is called on the writer, then the other copy is written and
    /// [`Write::flush`] is called again. An interrupted write leaves at least one valid copy on
    /// the disk, provided that flushing the writer makes everything that has been written so far
    /// durable.
    ///
    /// <div class="warning">This is not the case of <code>std::fs::File</code>: its
    /// <code>flush</code> does nothing. If the system crashes or loses power while writing to a
    /// bare <code>File</code>, both copies can be partially written and the disk is left with no
    /// valid partition table. Use <a href="#method.write_into_file"><code>write_into_file</code>
    /// </a> to write to a file or to a disk device.</div>
    ///
    /// # Errors
    ///
    /// The partitions will be checked for consistency before being wrote to disk:
    ///
    /// * the partition GUIDs must be unique,
    /// * the partitions must have positive size,
    /// * the partitions must not overlap,
    /// * the partitions must fit within the disk.
    ///
    /// The sector size (the `sector_size` field) has to be a power of two of at least 512 bytes,
    /// or [`Error::InvalidSectorSize`] is returned.
    ///
    /// The partition entry array of each copy must not overlap the protective MBR, either header or
    /// the usable sectors, nor end past the last header, and the usable sectors must not be empty
    /// or hold either header, or [`Error::InvalidPartitionEntryArrayLayout`] is returned. Use
    /// [`Self::resize_partition_entry_array`] to change the number of partition entries: it lays
    /// the GPT out again.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// let data = vec![0; 100 * ss as usize];
    /// let mut cur = std::io::Cursor::new(data);
    /// let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    ///     .expect("could not make a partition table");
    ///
    /// // actually write:
    /// gpt.write_into(&mut cur)
    ///     .expect("could not write GPT to disk");
    /// # }
    /// ```
    pub fn write_into<W>(&mut self, writer: &mut W) -> Result<GPTHeader>
    where
        W: Write + Seek + ?Sized,
    {
        self.write_into_with_barrier(writer, |writer| writer.flush())
    }

    #[cfg(feature = "std")]
    /// Write the GPT to a file or to a disk device. This function does the same as
    /// [`Self::write_into`] but calls [`std::fs::File::sync_data`] after each copy of the GPT has
    /// been written, so the first copy is on the disk before the second one is touched.
    ///
    /// # Errors
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned. The layout of each copy is checked as by
    /// [`Self::write_into`], which returns [`Error::InvalidPartitionEntryArrayLayout`] for an
    /// invalid one.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// # let mut f = tempfile::tempfile().unwrap();
    /// # f.set_len(100 * ss).unwrap();
    /// // let mut f = std::fs::OpenOptions::new().read(true).write(true).open("disk.img")?;
    /// let mut gpt = gptman::GPT::new_from(&mut f, ss, [0xff; 16])
    ///     .expect("could not make a partition table");
    ///
    /// gpt.write_into_file(&mut f)
    ///     .expect("could not write GPT to disk");
    /// # }
    /// ```
    pub fn write_into_file(&mut self, file: &mut std::fs::File) -> Result<GPTHeader> {
        self.write_into_with_barrier(file, |file| file.sync_data())
    }

    #[cfg(feature = "std")]
    /// Write the GPT to a writer, like [`Self::write_into`], but let the caller decide how the
    /// writes are made durable. This is the function to use if neither [`Self::write_into`] nor
    /// [`Self::write_into_file`] do what your writer or your operating system needs.
    ///
    /// `barrier` is called exactly twice with the writer in argument: once after the first copy
    /// of the GPT has been entirely written, and once after the second copy has been entirely
    /// written. It must return only when everything that has been written so far is durable. If
    /// it returns an error, the write is aborted and the error is returned.
    ///
    /// The copy of the GPT that was not read (the backup one, most of the time) is written first,
    /// so the copy that is known to be valid stays untouched until the barrier has been passed.
    ///
    /// <div class="warning">The <code>flush</code> of <code>std::fs::File</code> does nothing,
    /// it cannot be used as a barrier. Use <code>sync_data</code> or <code>sync_all</code>.</div>
    ///
    /// # Errors
    ///
    /// The sector size has to be a power of two of at least 512 bytes, or
    /// [`Error::InvalidSectorSize`] is returned.
    ///
    /// The partition entry array of each copy must not overlap the protective MBR, either header or
    /// the usable sectors, nor end past the last header, and the usable sectors must not be empty
    /// or hold either header, or [`Error::InvalidPartitionEntryArrayLayout`] is returned.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// # let mut f = tempfile::tempfile().unwrap();
    /// # f.set_len(100 * ss).unwrap();
    /// // let mut f = std::fs::OpenOptions::new().read(true).write(true).open("disk.img")?;
    /// let mut gpt = gptman::GPT::new_from(&mut f, ss, [0xff; 16])
    ///     .expect("could not make a partition table");
    ///
    /// gpt.write_into_with_barrier(&mut f, |f| f.sync_all())
    ///     .expect("could not write GPT to disk");
    /// # }
    /// ```
    pub fn write_into_with_barrier<W, F>(
        &mut self,
        mut writer: &mut W,
        mut barrier: F,
    ) -> Result<GPTHeader>
    where
        W: Write + Seek + ?Sized,
        F: FnMut(&mut W) -> io::Result<()>,
    {
        let steps = self.write_steps()?;
        let other = steps.header.clone();
        for step in steps {
            match step {
                Step::Write(chunk) => write_chunk(&mut writer, self.sector_size, &chunk)?,
                Step::Barrier => barrier(writer)?,
            }
        }

        Ok(other)
    }

    /// Validate both copies of the GPT, then return what to write to the disk, without doing any
    /// I/O: the chunks of the copy that was not read (the backup one, most of the time), a
    /// barrier, the chunks of the other copy and a second barrier.
    ///
    /// Each [`Chunk`] is a run of whole sectors that starts at its `lba`. At a [`Step::Barrier`],
    /// return only when everything written so far is durable (flush the write cache of the
    /// device), so that an interrupted write leaves at least one valid copy on the disk.
    ///
    /// Nothing is returned if either copy is invalid, so a disk is never left with half a GPT.
    /// With `std`, [`GPT::write_into`], [`GPT::write_into_file`] and
    /// [`GPT::write_into_with_barrier`] do the I/O for you.
    ///
    /// Note that the checksums are re-calculated, thus updating the header.
    ///
    /// # Errors
    ///
    /// The errors of [`GPT::write_into`].
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "alloc")] {
    /// let ss = 512;
    /// let mut disk = vec![0; 100 * ss];
    /// let mut gpt = gptman::GPT::new(ss as u64, disk.len() as u64, [0xff; 16])
    ///     .expect("could not make a partition table");
    ///
    /// for step in gpt.write_steps().expect("invalid partition table") {
    ///     match step {
    ///         gptman::Step::Write(chunk) => {
    ///             let start = chunk.lba as usize * ss;
    ///             disk[start..start + chunk.data.len()].copy_from_slice(&chunk.data);
    ///         }
    ///         // a disk in memory has nothing to flush
    ///         gptman::Step::Barrier => {}
    ///     }
    /// }
    /// # }
    /// ```
    pub fn write_steps(&mut self) -> Result<WriteSteps> {
        self.check_partition_guids()?;
        self.check_partition_boundaries()?;

        let mut other = self.header.clone();
        other.primary_lba = self.header.backup_lba;
        other.backup_lba = self.header.primary_lba;
        other.partition_entry_lba = if self.header.is_primary() {
            self.header
                .last_usable_lba
                .checked_add(1)
                .ok_or(Error::InvalidPartitionEntryArrayLayout)?
        } else {
            2
        };

        // NOTE: the copy that has been read is known to be valid, the other one has never been
        //       checked. The latter is written first so there is always a valid copy on the disk
        //       if the write is interrupted.
        //       Both copies are prepared before anything is written, so an error in either of
        //       them leaves the disk untouched.
        let [other_array, other_header] = other.prepare(self.sector_size, &self.partitions)?;
        let [read_array, read_header] = self.header.prepare(self.sector_size, &self.partitions)?;

        Ok(WriteSteps {
            #[cfg(feature = "std")]
            header: other,
            steps: vec![
                Step::Write(other_array),
                Step::Write(other_header),
                Step::Barrier,
                Step::Write(read_array),
                Step::Write(read_header),
                Step::Barrier,
            ]
            .into_iter(),
        })
    }

    /// Finds the partition where the given sector resides.
    pub fn find_at_sector(&self, sector: u64) -> Option<u32> {
        fn between(partition: &GPTPartitionEntry, sector: u64) -> bool {
            sector >= partition.starting_lba && sector <= partition.ending_lba
        }

        self.iter()
            .find(|(_, partition)| partition.is_used() && between(partition, sector))
            .map(|(id, _)| id)
    }

    /// Find free spots in the partition table.
    ///
    /// This function will return a vector of tuple with on the left: the starting LBA of the free
    /// spot; and on the right: the size (in sectors) of the free spot.
    ///
    /// This function will automatically align with the alignment defined in the `GPT`.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// let data = vec![0; 100 * ss as usize];
    /// let mut cur = std::io::Cursor::new(data);
    /// let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    ///     .expect("could not create partition table");
    ///
    /// gpt[1] = gptman::GPTPartitionEntry {
    ///     partition_type_guid: [0xff; 16],
    ///     unique_partition_guid: [0xff; 16],
    ///     starting_lba: gpt.header.first_usable_lba + 5,
    ///     ending_lba: gpt.header.last_usable_lba - 5,
    ///     attribute_bits: 0,
    ///     partition_name: "A Robot Named Fight!".into(),
    /// };
    ///
    /// // NOTE: align to the sectors, so we can use every last one of them
    /// // NOTE: this is only for the demonstration purpose, this is not recommended
    /// gpt.align = 1;
    ///
    /// assert_eq!(
    ///     gpt.find_free_sectors(),
    ///     vec![(gpt.header.first_usable_lba, 5), (gpt.header.last_usable_lba - 4, 5)]
    /// );
    /// # }
    /// ```
    pub fn find_free_sectors(&self) -> Vec<(u64, u64)> {
        assert!(self.align > 0, "align must be greater than 0");
        // The bounds come from a disk that may be corrupt, so entries can reach outside the usable
        // range, overlap or end before they start: they are clamped to the half-open usable range
        // and merged, and the additions on them saturate or are checked.
        let first = self.header.first_usable_lba;
        let end = self.header.last_usable_lba.saturating_add(1);
        let mut used: Vec<(u64, u64)> = self
            .partitions
            .iter()
            .filter(|x| x.is_used())
            .map(|x| {
                (
                    x.starting_lba.clamp(first, end.max(first)),
                    x.ending_lba.saturating_add(1).clamp(first, end.max(first)),
                )
            })
            .filter(|(start, stop)| start < stop)
            .collect();
        used.sort_unstable();

        let mut free = Vec::new();
        let mut cursor = first;
        for (start, stop) in used {
            if start > cursor {
                free.push((cursor, start - cursor));
            }
            cursor = cursor.max(stop);
        }
        if end > cursor {
            free.push((cursor, end - cursor));
        }

        free.into_iter()
            .filter_map(|(i, l)| {
                let start = i.checked_next_multiple_of(self.align)?;
                Some((start, l.saturating_sub(start - i)))
            })
            .filter(|(_, l)| *l > 0)
            .collect()
    }

    /// Find the first place (most on the left) where you could start a new partition of the size
    /// given in parameter.
    /// This function will automatically align with the alignment defined in the `GPT`.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// let data = vec![0; 100 * ss as usize];
    /// let mut cur = std::io::Cursor::new(data);
    /// let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    ///     .expect("could not create partition table");
    ///
    /// gpt[1] = gptman::GPTPartitionEntry {
    ///     partition_type_guid: [0xff; 16],
    ///     unique_partition_guid: [0xff; 16],
    ///     starting_lba: gpt.header.first_usable_lba + 5,
    ///     ending_lba: gpt.header.last_usable_lba - 5,
    ///     attribute_bits: 0,
    ///     partition_name: "A Robot Named Fight!".into(),
    /// };
    ///
    /// // NOTE: align to the sectors, so we can use every last one of them
    /// // NOTE: this is only for the demonstration purpose, this is not recommended
    /// gpt.align = 1;
    ///
    /// assert_eq!(gpt.find_first_place(5), Some(gpt.header.first_usable_lba));
    /// # }
    /// ```
    pub fn find_first_place(&self, size: u64) -> Option<u64> {
        self.find_free_sectors()
            .iter()
            .find(|(_, l)| *l >= size)
            .map(|(i, _)| *i)
    }

    /// Find the last place (most on the right) where you could start a new partition of the size
    /// given in parameter.
    ///
    /// This function will automatically align with the alignment defined in the `GPT`.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// let data = vec![0; 100 * ss as usize];
    /// let mut cur = std::io::Cursor::new(data);
    /// let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    ///     .expect("could not create partition table");
    ///
    /// gpt[1] = gptman::GPTPartitionEntry {
    ///     partition_type_guid: [0xff; 16],
    ///     unique_partition_guid: [0xff; 16],
    ///     starting_lba: gpt.header.first_usable_lba + 5,
    ///     ending_lba: gpt.header.last_usable_lba - 5,
    ///     attribute_bits: 0,
    ///     partition_name: "A Robot Named Fight!".into(),
    /// };
    ///
    /// // NOTE: align to the sectors, so we can use every last one of them
    /// // NOTE: this is only for the demonstration purpose, this is not recommended
    /// gpt.align = 1;
    ///
    /// assert_eq!(gpt.find_last_place(5), Some(gpt.header.last_usable_lba - 4));
    /// # }
    /// ```
    pub fn find_last_place(&self, size: u64) -> Option<u64> {
        self.find_free_sectors()
            .iter()
            .rfind(|(_, l)| *l >= size)
            .map(|(i, l)| (i + l - size) / self.align * self.align)
    }

    /// Find the most optimal place (in the smallest free space) where you could start a new
    /// partition of the size given in parameter.
    /// This function will automatically align with the alignment defined in the `GPT`.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// let data = vec![0; 100 * ss as usize];
    /// let mut cur = std::io::Cursor::new(data);
    /// let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    ///     .expect("could not create partition table");
    ///
    /// gpt[1] = gptman::GPTPartitionEntry {
    ///     partition_type_guid: [0xff; 16],
    ///     unique_partition_guid: [0xff; 16],
    ///     starting_lba: gpt.header.first_usable_lba + 10,
    ///     ending_lba: gpt.header.last_usable_lba - 5,
    ///     attribute_bits: 0,
    ///     partition_name: "A Robot Named Fight!".into(),
    /// };
    ///
    /// // NOTE: align to the sectors, so we can use every last one of them
    /// // NOTE: this is only for the demonstration purpose, this is not recommended
    /// gpt.align = 1;
    ///
    /// // NOTE: the space as the end is more optimal because it will allow you to still be able to
    /// //       insert a bigger partition later
    /// assert_eq!(gpt.find_optimal_place(5), Some(gpt.header.last_usable_lba - 4));
    /// # }
    /// ```
    pub fn find_optimal_place(&self, size: u64) -> Option<u64> {
        let mut slots = self
            .find_free_sectors()
            .into_iter()
            .filter(|(_, l)| *l >= size)
            .collect::<Vec<_>>();
        slots.sort_by_key(|(_, l)| *l);
        slots.first().map(|&(i, _)| i)
    }

    /// Get the maximum size (in sectors) of a partition you could create in the GPT.
    /// This function will automatically align with the alignment defined in the `GPT`.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// let data = vec![0; 100 * ss as usize];
    /// let mut cur = std::io::Cursor::new(data);
    /// let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    ///     .expect("could not create partition table");
    ///
    /// // NOTE: align to the sectors, so we can use every last one of them
    /// // NOTE: this is only for the demonstration purpose, this is not recommended
    /// gpt.align = 1;
    ///
    /// assert_eq!(
    ///     gpt.get_maximum_partition_size().unwrap_or(0),
    ///     gpt.header.last_usable_lba + 1 - gpt.header.first_usable_lba
    /// );
    /// # }
    /// ```
    pub fn get_maximum_partition_size(&self) -> Result<u64> {
        self.find_free_sectors()
            .into_iter()
            .map(|(_, l)| l / self.align * self.align)
            .max()
            .ok_or(Error::NoSpaceLeft)
    }

    /// Get the range of bytes covered by a partition.
    ///
    /// # Errors
    ///
    /// This function will return an error if the partition number is invalid, or if
    /// the partition is unused, or if the partition's `ending_lba` is less than its
    /// `starting_lba`.
    ///
    /// The sector size (the `sector_size` field) has to be a power of two of at least 512 bytes,
    /// or [`Error::InvalidSectorSize`] is returned.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// let data = vec![0; 100 * ss as usize];
    /// let mut cur = std::io::Cursor::new(data);
    /// let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    ///     .expect("could not create partition table");
    /// gpt[1] = gptman::GPTPartitionEntry {
    ///     partition_type_guid: [0xff; 16],
    ///     unique_partition_guid: [0xff; 16],
    ///     starting_lba: 2048,
    ///     ending_lba: 2048,
    ///     attribute_bits: 0,
    ///     partition_name: "A Robot Named Fight!".into(),
    /// };
    ///
    /// assert_eq!(gpt.get_partition_byte_range(1).unwrap(), 1048576..=1049087);
    /// # }
    /// ```
    pub fn get_partition_byte_range(&self, partition_number: u32) -> Result<RangeInclusive<u64>> {
        // NOTE: `number_of_partition_entries` is a public field that may not match the entries
        if partition_number == 0 || partition_number as usize > self.partitions.len() {
            return Err(Error::InvalidPartitionNumber(partition_number));
        }
        check_sector_size(self.sector_size)?;
        let partition = &self[partition_number];

        let sector_range = partition.range()?;

        let start_byte = sector_range
            .start()
            .checked_mul(self.sector_size)
            .ok_or(Error::Overflow)?;
        // Sector ranges are inclusive, so to get the position of the end byte we need
        // to add the size of another sector, less one byte because the byte range
        // returned from this function is also inclusive.
        let end_byte = sector_range
            .end()
            .checked_mul(self.sector_size)
            .and_then(|v| v.checked_add(self.sector_size - 1))
            .ok_or(Error::Overflow)?;
        Ok(start_byte..=end_byte)
    }

    /// Change the number of partition entries of the GPT and lay it out again: the first and last
    /// usable LBAs and, on a backup copy, the partition entry LBA follow the new size of the
    /// partition entry array. The array of a primary copy stays where it is, and the first usable
    /// LBA never moves down, so a larger one than the array needs is kept. A larger primary array
    /// is written over the sectors that follow the old one: where it reaches past the first usable
    /// LBA, that LBA moves up to follow the new array, so the usable sectors shrink. The disk
    /// keeps its size, taken from the headers. New entries are unused.
    ///
    /// Partition numbers are kept: no entry moves.
    ///
    /// # Errors
    ///
    /// Nothing is changed when an error is returned.
    ///
    /// The partition entry array (`count` entries of 128 bytes) has to be at least 16 KiB, the
    /// minimum UEFI requires, and at most 16 MiB, or [`Error::InvalidPartitionEntryArraySize`] is
    /// returned.
    ///
    /// The entries past `count` have to be unused, or [`Error::InvalidPartitionNumber`] is
    /// returned with the number of the first used one.
    ///
    /// The disk has to be large enough for both copies of the new array, the sectors before the
    /// first usable LBA and one usable sector, or [`Error::DiskTooSmall`] is returned.
    ///
    /// Every used partition has to fit in the new usable sectors, or [`Error::NoSpaceLeft`] is
    /// returned.
    ///
    /// The sector size (the `sector_size` field) has to be a power of two of at least 512 bytes,
    /// or [`Error::InvalidSectorSize`] is returned.
    ///
    /// # Examples
    ///
    /// ```
    /// # #[cfg(feature = "std")] {
    /// let ss = 512;
    /// let data = vec![0; 4096 * ss as usize];
    /// let mut cur = std::io::Cursor::new(data);
    /// let mut gpt = gptman::GPT::new_from(&mut cur, ss as u64, [0xff; 16])
    ///     .expect("could not create partition table");
    ///
    /// gpt.resize_partition_entry_array(256)
    ///     .expect("could not resize the partition entry array");
    /// assert_eq!(gpt.header.number_of_partition_entries, 256);
    /// assert_eq!(gpt.header.first_usable_lba, 2 + 64);
    ///
    /// gpt[200] = gptman::GPTPartitionEntry {
    ///     partition_type_guid: [0xff; 16],
    ///     unique_partition_guid: [0xff; 16],
    ///     starting_lba: 2048,
    ///     ending_lba: 3071,
    ///     attribute_bits: 0,
    ///     partition_name: "A Robot Named Fight!".into(),
    /// };
    /// gpt.write_into(&mut cur).expect("could not write GPT to disk");
    /// # }
    /// ```
    pub fn resize_partition_entry_array(&mut self, count: u32) -> Result<()> {
        check_sector_size(self.sector_size)?;

        let size = u64::from(count) * 128;
        if !(MIN_PARTITION_ENTRY_ARRAY_SIZE..=MAX_PARTITION_ENTRY_ARRAY_SIZE).contains(&size) {
            return Err(Error::InvalidPartitionEntryArraySize(size));
        }

        if let Some(i) = self
            .partitions
            .iter()
            .skip(count as usize)
            .position(GPTPartitionEntry::is_used)
        {
            return Err(Error::InvalidPartitionNumber(count + 1 + i as u32));
        }

        let len = self
            .header
            .primary_lba
            .max(self.header.backup_lba)
            .checked_add(1)
            .ok_or(Error::Overflow)?;
        let layout = self.header.layout(len, size.div_ceil(self.sector_size))?;
        let (_, first_usable_lba, last_usable_lba) = layout;

        if self.partitions.iter().any(|x| {
            x.is_used() && (x.starting_lba < first_usable_lba || x.ending_lba > last_usable_lba)
        }) {
            return Err(Error::NoSpaceLeft);
        }

        self.header.number_of_partition_entries = count;
        self.header.apply_layout(layout);
        self.partitions
            .resize(count as usize, GPTPartitionEntry::empty());

        Ok(())
    }

    /// Sort the partition entries in the array by the starting LBA.
    pub fn sort(&mut self) {
        self.partitions
            .sort_by(|a, b| match (a.is_used(), b.is_used()) {
                (true, true) => a.starting_lba.cmp(&b.starting_lba),
                (true, false) => Ordering::Less,
                (false, true) => Ordering::Greater,
                (false, false) => Ordering::Equal,
            });
    }

    /// Remove a partition entry in the array.
    ///
    /// This is the equivalent of:
    /// `gpt[i] = gptman::GPTPartitionEntry::empty();`
    ///
    /// # Errors
    ///
    /// This function will return an error if `i` is lesser or equal to `0` or greater than the
    /// number of partition entries in the GPT.
    pub fn remove(&mut self, i: u32) -> Result<()> {
        // NOTE: `number_of_partition_entries` is a public field that may not match the entries
        if i == 0 || i as usize > self.partitions.len() {
            return Err(Error::InvalidPartitionNumber(i));
        }

        self.partitions[i as usize - 1] = GPTPartitionEntry::empty();

        Ok(())
    }

    /// Remove a partition entry in the array that resides at a given sector.
    ///
    /// # Errors
    ///
    /// It is an error to provide a sector which does not belong to a partition.
    pub fn remove_at_sector(&mut self, sector: u64) -> Result<()> {
        self.remove(
            self.find_at_sector(sector)
                .ok_or(Error::PartitionNotFound)?,
        )
    }

    /// Get an iterator over the partition entries and their index. The index always starts at 1.
    pub fn iter(&self) -> impl Iterator<Item = (u32, &GPTPartitionEntry)> {
        self.partitions
            .iter()
            .enumerate()
            .map(|(i, x)| (i as u32 + 1, x))
    }

    /// Get a mutable iterator over the partition entries and their index. The index always starts
    /// at 1.
    pub fn iter_mut(&mut self) -> impl Iterator<Item = (u32, &mut GPTPartitionEntry)> {
        self.partitions
            .iter_mut()
            .enumerate()
            .map(|(i, x)| (i as u32 + 1, x))
    }

    #[cfg(feature = "std")]
    /// This function writes a protective MBR in the first sector of the disk: bytes 446 to 511
    /// are overwritten, and only the boot code (bytes 0 to 439) is kept as it is. The disk
    /// signature, the 2 bytes after it (440 to 445) and the rest of a sector larger than 512 bytes
    /// are set to zero, as UEFI 2.10 §5.2.3 requires.
    ///
    /// The sector is read whole, patched in memory and written back in a single write, so that
    /// it works on devices that refuse to read or write partial sectors. This is why the writer
    /// must also be readable: a file has to be opened for reading and writing, for example with
    /// [`std::fs::OpenOptions`].
    ///
    /// The size of the protective partition is taken from this GPT, not from the length of the
    /// writer: it covers the disk up to the sector of the backup GPT header, which is the last
    /// sector of the disk. So the MBR can be written before or after the GPT, and on a new empty
    /// file the boot code is left at zero. If this GPT was moved to a disk of another size, call
    /// [`GPTHeader::update_from`] on its header first. The writer is not flushed: for a file or a
    /// device, call [`std::fs::File::sync_data`] afterwards if the MBR must be on disk before
    /// going further.
    ///
    /// See also: [`Self::write_bootable_protective_mbr_into`].
    ///
    /// # Errors
    ///
    /// The sector size (the `sector_size` field) has to be a power of two of at least 512 bytes,
    /// or [`Error::InvalidSectorSize`] is returned.
    ///
    /// [`Error::Io`] is returned if the writer cannot be read, as is the case of a file opened
    /// for writing only.
    pub fn write_protective_mbr_into<W>(&self, mut writer: &mut W) -> Result<()>
    where
        W: Read + Write + Seek + ?Sized,
    {
        self.write_protective_mbr_into_impl(&mut writer, false)
    }

    #[cfg(feature = "std")]
    /// This function writes a protective MBR in the first sector of the disk, the same way
    /// [`Self::write_protective_mbr_into`] does.
    /// This function differs from [`Self::write_protective_mbr_into`] in that the partition in the
    /// MBR partition table is marked as bootable. Some legacy BIOS systems do not consider a disk
    /// to be bootable if there isn't an MBR partition marked as bootable in the MBR partition
    /// table.
    ///
    /// <div class="warning">Some systems will not consider a disk to be bootable in UEFI mode
    /// if the pMBR is marked as bootable, so this should only be used if booting on legacy BIOS
    /// systems is a requirement.</div>
    ///
    /// # Errors
    ///
    /// The sector size (the `sector_size` field) has to be a power of two of at least 512 bytes,
    /// or [`Error::InvalidSectorSize`] is returned.
    ///
    /// [`Error::Io`] is returned if the writer cannot be read, as is the case of a file opened
    /// for writing only.
    pub fn write_bootable_protective_mbr_into<W>(&self, mut writer: &mut W) -> Result<()>
    where
        W: Read + Write + Seek + ?Sized,
    {
        self.write_protective_mbr_into_impl(&mut writer, true)
    }

    #[cfg(feature = "std")]
    fn write_protective_mbr_into_impl<W>(&self, writer: &mut W, bootable: bool) -> Result<()>
    where
        W: Read + Write + Seek + ?Sized,
    {
        let sector_size_bytes = check_sector_size(self.sector_size)?;

        let mut sector = vec![0; sector_size_bytes];
        writer.seek(SeekFrom::Start(0))?;
        // NOTE: a new file has no sector 0 yet, so the read may stop short.
        let mut filled = 0;
        while filled < sector.len() {
            match writer.read(&mut sector[filled..]) {
                Ok(0) => break,
                Ok(n) => filled += n,
                Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
                Err(err) => return Err(err.into()),
            }
        }

        self.patch_protective_mbr_impl(&mut sector, bootable)?;

        writer.seek(SeekFrom::Start(0))?;
        writer.write_all(&sector)?;

        Ok(())
    }

    /// Turn the first sector of the disk into a protective MBR, without doing any I/O: read the
    /// sector, patch it with this function and write it back. It is patched the way
    /// [`Self::write_protective_mbr_into`] patches it: only the boot code (bytes 0 to 439) is
    /// kept.
    ///
    /// On a new disk, a sector of zeroes will do.
    ///
    /// # Errors
    ///
    /// The sector size (the `sector_size` field) has to be a power of two of at least 512 bytes,
    /// or [`Error::InvalidSectorSize`] is returned.
    ///
    /// `sector` has to be one sector long, or [`Error::InvalidBufferLength`] is returned.
    ///
    /// # Examples
    ///
    /// Basic usage:
    /// ```
    /// # #[cfg(feature = "alloc")] {
    /// let ss = 512;
    /// let gpt = gptman::GPT::new(ss, 100 * ss, [0xff; 16])
    ///     .expect("could not make a partition table");
    ///
    /// let mut sector = [0; 512];
    /// gpt.patch_protective_mbr(&mut sector)
    ///     .expect("could not make a protective MBR");
    /// assert_eq!(sector[450], 0xee);
    /// assert_eq!(sector[510..], [0x55, 0xaa]);
    /// # }
    /// ```
    pub fn patch_protective_mbr(&self, sector: &mut [u8]) -> Result<()> {
        self.patch_protective_mbr_impl(sector, false)
    }

    /// Turn the first sector of the disk into a protective MBR whose partition is marked as
    /// bootable, without doing any I/O. See [`Self::patch_protective_mbr`] and
    /// [`Self::write_bootable_protective_mbr_into`].
    ///
    /// # Errors
    ///
    /// The errors of [`Self::patch_protective_mbr`].
    pub fn patch_bootable_protective_mbr(&self, sector: &mut [u8]) -> Result<()> {
        self.patch_protective_mbr_impl(sector, true)
    }

    fn patch_protective_mbr_impl(&self, sector: &mut [u8], bootable: bool) -> Result<()> {
        let sector_size_bytes = check_sector_size(self.sector_size)?;
        if sector.len() != sector_size_bytes {
            return Err(Error::InvalidBufferLength(sector.len(), self.sector_size));
        }
        // NOTE: the backup header is in the last sector of the disk, and either header can be the
        //       backup one depending on which copy the GPT was read from. The protective
        //       partition covers every sector after the MBR, up to what fits in a u32.
        let n_sectors =
            u32::try_from(self.header.primary_lba.max(self.header.backup_lba)).unwrap_or(u32::MAX);

        // NOTE: UEFI requires the disk signature, the 2 bytes after it and the rest of a sector
        //       larger than 512 bytes to be zero; only the boot code is left to its owner.
        sector[440..446].fill(0);
        sector[512..].fill(0);

        // partition 1
        sector[446] = if bootable { 0x80 } else { 0x00 };
        sector[447..458].copy_from_slice(&[
            0x00, 0x02, 0x00, // CHS address of first absolute sector
            0xee, // partition type
            0xff, 0xff, 0xff, // CHS address of last absolute sector
            0x01, 0x00, 0x00, 0x00, // LBA of first absolute sector
        ]);
        sector[458..462].copy_from_slice(&n_sectors.to_le_bytes());
        sector[462..510].fill(0);
        sector[510..512].copy_from_slice(&[0x55, 0xaa]); // signature

        Ok(())
    }

    /// Returns `true` if the `GPTHeader` is a primary copy (the header is located at the beginning
    /// of the disk).
    pub fn is_primary(&self) -> bool {
        self.header.is_primary()
    }

    /// Returns `true` if the `GPTHeader` is a backup copy (the header is located at the end of the
    /// disk).
    ///
    /// Note that when the header is a backup copy, the `primary_lba` is the LBA of the backup copy
    /// and the `backup_lba` is the LBA of the primary copy.
    pub fn is_backup(&self) -> bool {
        self.header.is_backup()
    }
}

#[cfg(feature = "alloc")]
impl Index<u32> for GPT {
    type Output = GPTPartitionEntry;

    fn index(&self, i: u32) -> &GPTPartitionEntry {
        assert!(i != 0, "invalid partition index: 0");
        &self.partitions[i as usize - 1]
    }
}

#[cfg(feature = "alloc")]
impl IndexMut<u32> for GPT {
    fn index_mut(&mut self, i: u32) -> &mut GPTPartitionEntry {
        assert!(i != 0, "invalid partition index: 0");
        &mut self.partitions[i as usize - 1]
    }
}

// The LBA of the last sector of a disk, `None` on a disk shorter than a sector.
#[cfg(feature = "alloc")]
fn last_lba(disk_size_bytes: u64, sector_size: u64) -> Option<u64> {
    (disk_size_bytes / sector_size).checked_sub(1)
}

#[cfg(feature = "alloc")]
#[derive(Debug)]
struct ArrayReader {
    header: GPTHeader,
    sector_size: usize,
    partitions: Vec<GPTPartitionEntry>,
    crc: crc32::Crc32,
    next_lba: u64,
}

#[cfg(feature = "alloc")]
impl ArrayReader {
    const ENTRY_SIZE: usize = 128;

    fn new(header: GPTHeader, sector_size: u64) -> Result<ArrayReader> {
        let sector_size_bytes = check_sector_size(sector_size)?;
        header.check_partition_entry_array()?;
        // NOTE: a std reader seeks to the byte offset of the array, so the array must have one.
        header
            .partition_entry_lba
            .checked_mul(sector_size)
            .ok_or(Error::Overflow)?;

        // NOTE: the number of entries comes from the disk. `check_partition_entry_array` caps the
        //       array at 16 MiB, which a small heap still cannot always hold, and a failed
        //       allocation must not abort a kernel or a bootloader.
        let total = header.number_of_partition_entries;
        let mut partitions = Vec::new();
        partitions
            .try_reserve_exact(total as usize)
            .map_err(|_| Error::OutOfMemory(total.into()))?;

        Ok(ArrayReader {
            next_lba: header.partition_entry_lba,
            header,
            sector_size: sector_size_bytes,
            partitions,
            crc: crc32::Crc32::new(),
        })
    }

    fn next_lba(&self) -> Option<u64> {
        (self.partitions.len() < self.header.number_of_partition_entries as usize)
            .then_some(self.next_lba)
    }

    // NOTE: the array is read and hashed a sector at a time rather than in one read, so the peak
    //       memory is the entries plus one sector instead of twice the array. The last sector is
    //       read whole even when the array ends before it, because some devices refuse to read
    //       part of a sector.
    fn feed(&mut self, sector: &[u8]) {
        let total = self.header.number_of_partition_entries as usize;
        let count = (total - self.partitions.len()).min(self.sector_size / Self::ENTRY_SIZE);
        let bytes = &sector[..count * Self::ENTRY_SIZE];
        self.crc.update(bytes);
        for entry in bytes.chunks_exact(Self::ENTRY_SIZE) {
            self.partitions
                .push(GPTPartitionEntry::from_bytes(entry.try_into().unwrap()));
        }
        // NOTE: the array starts at a byte offset that fits in a `u64` and spans at most 16 MiB,
        //       so its LBAs cannot overflow.
        self.next_lba += 1;
    }

    fn finish(self) -> Result<Vec<GPTPartitionEntry>> {
        let sum = self.crc.finalize();
        if self.header.partition_entry_array_crc32 != sum {
            return Err(Error::InvalidPartitionEntryArrayChecksum(
                self.header.partition_entry_array_crc32,
                sum,
            ));
        }

        Ok(self.partitions)
    }
}

#[cfg(feature = "alloc")]
#[derive(Debug)]
enum CopyReader {
    Header(u64),
    Array(ArrayReader),
}

#[cfg(feature = "alloc")]
impl CopyReader {
    fn next_lba(&self) -> u64 {
        match self {
            CopyReader::Header(lba) => *lba,
            CopyReader::Array(array) => array
                .next_lba()
                .expect("a finished array is turned into a GPT"),
        }
    }

    fn feed(&mut self, sector: &[u8], sector_size: u64) -> Result<Option<GPT>> {
        if let CopyReader::Header(lba) = *self {
            let header = GPTHeader::from_bytes(sector[..92].try_into().unwrap())?;
            if header.primary_lba != lba {
                return Err(Error::InvalidHeaderLocation(header.primary_lba, lba));
            }
            *self = CopyReader::Array(ArrayReader::new(header, sector_size)?);
        } else if let CopyReader::Array(array) = self {
            array.feed(sector);
        }

        match self {
            CopyReader::Array(array) if array.next_lba().is_none() => {
                // NOTE: the copy is over, so the reader left behind is never asked for anything.
                let CopyReader::Array(array) = core::mem::replace(self, CopyReader::Header(0))
                else {
                    unreachable!()
                };
                let header = array.header.clone();
                let partitions = array.finish()?;
                let align = GPT::find_alignment(&header, &partitions);
                Ok(Some(GPT {
                    sector_size,
                    header,
                    partitions,
                    align,
                }))
            }
            _ => Ok(None),
        }
    }
}

#[cfg(feature = "alloc")]
#[derive(Debug)]
enum Stage {
    Primary(CopyReader),
    Backup(CopyReader),
    // The backup copy of a probe, at the `backup_lba` of a valid primary header, after the last
    // sector held no valid one.
    BackupRetry(CopyReader),
    Done,
}

// The state machine of `GPTReader` and `GPTProbeReader`: they differ only in whether the backup
// copy is read when the primary one is valid.
#[cfg(feature = "alloc")]
#[derive(Debug)]
struct Copies {
    sector_size: u64,
    // `Err` when a std reader could not find the size of the disk: it is the backup's error.
    last_lba: Option<Result<Option<u64>>>,
    probe: bool,
    stage: Stage,
    primary: Option<Result<GPT>>,
    // `None` when the disk is shorter than a sector, and has no last sector for a backup.
    backup: Option<Result<GPT>>,
    // The error of the last sector while the backup of a probe is looked for at `backup_lba`.
    retry_err: Option<Error>,
}

#[cfg(feature = "alloc")]
impl Copies {
    fn new(sector_size: u64, last_lba: Result<Option<u64>>, probe: bool) -> Result<Copies> {
        check_sector_size(sector_size)?;
        let mut copies = Copies {
            sector_size,
            last_lba: Some(last_lba),
            probe,
            stage: Stage::Done,
            primary: None,
            backup: None,
            retry_err: None,
        };
        copies.start(1, Stage::Primary);
        // NOTE: a disk shorter than two sectors has no LBA 1, so there is nothing to ask the
        //       caller for: it holds no primary GPT.
        if matches!(copies.last_lba, Some(Ok(None | Some(0)))) {
            copies.done(Err(Error::InvalidSignature));
        }

        Ok(copies)
    }

    // A header LBA without a byte offset fails at once, as a std reader cannot seek to it.
    fn start(&mut self, lba: u64, stage: fn(CopyReader) -> Stage) {
        self.stage = stage(CopyReader::Header(lba));
        if lba.checked_mul(self.sector_size).is_none() {
            self.done(Err(Error::Overflow));
        }
    }

    fn next_lba(&self) -> Option<u64> {
        match &self.stage {
            Stage::Primary(copy) | Stage::Backup(copy) | Stage::BackupRetry(copy) => {
                Some(copy.next_lba())
            }
            Stage::Done => None,
        }
    }

    fn copy(&mut self) -> Result<&mut CopyReader> {
        match &mut self.stage {
            Stage::Primary(copy) | Stage::Backup(copy) | Stage::BackupRetry(copy) => Ok(copy),
            Stage::Done => Err(Error::OutOfSequence),
        }
    }

    fn feed(&mut self, sector: &[u8]) -> Result<()> {
        let sector_size = self.sector_size;
        let copy = self.copy()?;
        if sector.len() as u64 != sector_size {
            return Err(Error::InvalidBufferLength(sector.len(), sector_size));
        }
        match copy.feed(sector, sector_size) {
            Ok(None) => {}
            Ok(Some(gpt)) => self.done(Ok(gpt)),
            Err(err) => self.done(Err(err)),
        }

        Ok(())
    }

    fn fail(&mut self, err: Error) -> Result<()> {
        self.copy()?;
        self.done(Err(err));

        Ok(())
    }

    fn done(&mut self, result: Result<GPT>) {
        match core::mem::replace(&mut self.stage, Stage::Done) {
            Stage::Primary(_) => {
                let read_backup = self.probe || result.is_err();
                self.primary = Some(result);
                if !read_backup {
                    return;
                }
                match self.last_lba.take().expect("the size is taken once") {
                    // LBAs 0 and 1 hold the protective MBR and the primary header, so a probe
                    // never takes them for a backup. `GPT::read_from` always did, and still does.
                    Ok(Some(lba)) if !self.probe || lba > 1 => {
                        self.last_lba = Some(Ok(Some(lba)));
                        self.start(lba, Stage::Backup);
                    }
                    Ok(None) if !self.probe => {}
                    Ok(_) => self.backup = Some(Err(Error::InvalidSignature)),
                    Err(err) => self.backup = Some(Err(err)),
                }
            }
            Stage::Backup(_) => {
                let last_lba = self.last_lba.take().and_then(|x| x.ok()).flatten();
                let retry = match (&self.primary, last_lba, &result) {
                    (Some(Ok(primary)), Some(last_lba), Err(_))
                        if self.probe
                            && primary.header.backup_lba > 1
                            && primary.header.backup_lba != last_lba =>
                    {
                        Some(primary.header.backup_lba)
                    }
                    _ => None,
                };
                match (retry, result) {
                    (Some(lba), Err(err)) => {
                        self.retry_err = Some(err);
                        self.start(lba, Stage::BackupRetry);
                    }
                    (_, result) => self.backup = Some(result),
                }
            }
            Stage::BackupRetry(_) => {
                let err = self
                    .retry_err
                    .take()
                    .expect("the retry keeps the first error");
                self.backup = Some(result.or(Err(err)));
            }
            Stage::Done => unreachable!("a finished read records nothing"),
        }
    }

    #[cfg(feature = "std")]
    fn drive<R>(&mut self, reader: &mut R)
    where
        R: Read + Seek + ?Sized,
    {
        let mut sectors = SectorReader::new(reader, self.sector_size);
        while let Some(lba) = self.next_lba() {
            let result = match sectors.read(lba) {
                Ok(sector) => self.feed(sector),
                Err(err) => self.fail(err),
            };
            result.expect("the reader asked for this sector");
        }
    }
}

/// A sans-IO reader of the GPT of a disk, returned by [`GPT::reader`].
///
/// It asks for one sector at a time: call [`next_lba`](Self::next_lba), read that sector whole
/// and [`feed`](Self::feed) it, or call [`fail`](Self::fail) if it cannot be read, until
/// `next_lba` returns `None`. Then [`finish`](Self::finish) returns the GPT. When the primary copy
/// cannot be read, the reader asks for the backup copy, at the end of the disk.
///
/// # Examples
///
/// Basic usage:
/// ```
/// # #[cfg(feature = "alloc")] {
/// // a disk in memory, standing in for your block device
/// let ss = 512;
/// let mut disk = vec![0; 100 * ss];
/// let mut gpt = gptman::GPT::new(ss as u64, disk.len() as u64, [0xff; 16])
///     .expect("could not make a partition table");
/// for step in gpt.write_steps().expect("invalid partition table") {
///     if let gptman::Step::Write(chunk) = step {
///         let start = chunk.lba as usize * ss;
///         disk[start..start + chunk.data.len()].copy_from_slice(&chunk.data);
///     }
/// }
///
/// let mut reader = gptman::GPT::reader(ss as u64, disk.len() as u64)
///     .expect("invalid sector size");
/// while let Some(lba) = reader.next_lba() {
///     let start = lba as usize * ss;
///     match disk.get(start..start + ss) {
///         Some(sector) => reader.feed(sector).expect("not the sector asked for"),
///         // the sector cannot be read: the reader moves on to the backup copy
///         None => reader.fail().expect("not the sector asked for"),
///     }
/// }
/// let read = reader.finish().expect("could not read the partition table");
/// assert_eq!(read, gpt);
/// # }
/// ```
#[cfg(feature = "alloc")]
#[derive(Debug)]
pub struct GPTReader(Copies);

#[cfg(feature = "alloc")]
impl GPTReader {
    /// Return the LBA of the next sector to read, or `None` when the read is over.
    pub fn next_lba(&self) -> Option<u64> {
        self.0.next_lba()
    }

    /// Give the reader the whole sector at the LBA [`next_lba`](Self::next_lba) returned.
    ///
    /// A copy of the GPT that turns out to be damaged is not an error here: the reader moves on
    /// to the backup copy, and [`finish`](Self::finish) reports the error if neither copy can be
    /// read.
    ///
    /// # Errors
    ///
    /// [`Error::OutOfSequence`] is returned if the read is over, and
    /// [`Error::InvalidBufferLength`] if `sector` is not one sector long. Nothing changes then.
    pub fn feed(&mut self, sector: &[u8]) -> Result<()> {
        self.0.feed(sector)
    }

    /// Tell the reader that the sector at the LBA [`next_lba`](Self::next_lba) returned cannot be
    /// read. The copy of the GPT it belongs to is then given up, with the error
    /// [`Error::Unreadable`]. The reader then moves on to the backup copy, unless the backup copy
    /// is the one that failed.
    ///
    /// # Errors
    ///
    /// [`Error::OutOfSequence`] is returned if the read is over.
    pub fn fail(&mut self) -> Result<()> {
        let lba = self.0.next_lba().ok_or(Error::OutOfSequence)?;
        self.0.fail(Error::Unreadable(lba))
    }

    /// Return the GPT read.
    ///
    /// # Errors
    ///
    /// [`Error::OutOfSequence`] is returned if the read is not over.
    ///
    /// When neither the primary nor the backup GPT can be read, the error that describes the disk
    /// is returned, as [`GPT::read_from`] does: a damaged GPT over a sector that could not be read
    /// ([`Error::Unreadable`]), that over [`Error::InvalidSignature`], and the primary copy's
    /// error over the backup's when the two are of the same kind.
    pub fn finish(self) -> Result<GPT> {
        use self::Error::*;

        let Copies {
            stage,
            primary,
            backup,
            ..
        } = self.0;
        if !matches!(stage, Stage::Done) {
            return Err(OutOfSequence);
        }
        let primary_err = match primary.expect("the primary copy is read first") {
            Ok(gpt) => return Ok(gpt),
            Err(err) => err,
        };
        match backup {
            Some(Ok(gpt)) => Ok(gpt),
            // The device is shorter than a sector, so there is no GPT on it.
            None => Err(InvalidSignature),
            Some(Err(backup_err)) => {
                // Neither copy could be read: a damaged GPT says more than an I/O error, and
                // an I/O error more than an absent GPT. The primary copy wins ties.
                fn rank(err: &Error) -> u8 {
                    match err {
                        InvalidSignature => 0,
                        #[cfg(feature = "std")]
                        Io(_) => 1,
                        Unreadable(_) | OutOfMemory(_) => 1,
                        // Every other error a read can meet comes from header fields or
                        // checksums that cannot be right, so a GPT is there but damaged. A
                        // variant added for a failure of the device rather than of its
                        // content belongs with `Io`.
                        _ => 2,
                    }
                }
                Err(if rank(&primary_err) >= rank(&backup_err) {
                    primary_err
                } else {
                    backup_err
                })
            }
        }
    }
}

/// A sans-IO reader of both copies of the GPT of a disk, returned by [`GPT::probe_reader`].
///
/// It is driven like a [`GPTReader`], but always reads both copies and finishes into a
/// [`GPTProbe`], as [`GPT::probe`] does.
///
/// # Examples
///
/// Basic usage:
/// ```
/// # #[cfg(feature = "alloc")] {
/// let ss = 512;
/// let disk = vec![0; 100 * ss];
///
/// let mut reader = gptman::GPT::probe_reader(ss as u64, disk.len() as u64)
///     .expect("invalid sector size");
/// while let Some(lba) = reader.next_lba() {
///     let start = lba as usize * ss;
///     reader.feed(&disk[start..start + ss]).expect("not the sector asked for");
/// }
/// let probe = reader.finish().expect("the read is not over");
/// assert!(probe.primary.is_err());
/// assert!(probe.backup.is_err());
/// # }
/// ```
#[cfg(feature = "alloc")]
#[derive(Debug)]
pub struct GPTProbeReader(Copies);

#[cfg(feature = "alloc")]
impl GPTProbeReader {
    /// Return the LBA of the next sector to read, or `None` when the read is over.
    pub fn next_lba(&self) -> Option<u64> {
        self.0.next_lba()
    }

    /// Give the reader the whole sector at the LBA [`next_lba`](Self::next_lba) returned.
    ///
    /// # Errors
    ///
    /// The errors of [`GPTReader::feed`].
    pub fn feed(&mut self, sector: &[u8]) -> Result<()> {
        self.0.feed(sector)
    }

    /// Tell the reader that the sector at the LBA [`next_lba`](Self::next_lba) returned cannot be
    /// read: the copy it belongs to gets the error [`Error::Unreadable`].
    ///
    /// # Errors
    ///
    /// [`Error::OutOfSequence`] is returned if the read is over.
    pub fn fail(&mut self) -> Result<()> {
        let lba = self.0.next_lba().ok_or(Error::OutOfSequence)?;
        self.0.fail(Error::Unreadable(lba))
    }

    /// Return the outcome of reading each copy.
    ///
    /// # Errors
    ///
    /// [`Error::OutOfSequence`] is returned if the read is not over.
    pub fn finish(self) -> Result<GPTProbe> {
        let Copies {
            stage,
            primary,
            backup,
            ..
        } = self.0;
        if !matches!(stage, Stage::Done) {
            return Err(Error::OutOfSequence);
        }

        Ok(GPTProbe {
            primary: primary.expect("the primary copy is read first"),
            backup: backup.expect("a probe always settles the backup copy"),
        })
    }
}

/// A run of whole sectors to write to the disk, produced by [`GPT::write_steps`].
#[cfg(feature = "alloc")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chunk {
    /// LBA of the first sector, in sectors of the GPT's `sector_size`.
    pub lba: u64,
    /// The bytes to write, a whole number of sectors.
    pub data: Vec<u8>,
}

/// A step of writing a GPT, produced by [`GPT::write_steps`].
///
/// This enum is deliberately not `#[non_exhaustive]`: a `match` that forgets the barrier does not
/// compile.
#[cfg(feature = "alloc")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    /// Write these sectors.
    Write(Chunk),
    /// Return only once everything written so far is durable: flush the write cache of the
    /// device.
    Barrier,
}

/// An iterator over the steps of writing a GPT, created by [`GPT::write_steps`], which validated both
/// copies.
#[cfg(feature = "alloc")]
#[derive(Debug)]
pub struct WriteSteps {
    // The header of the copy written first, which `GPT::write_into` returns.
    #[cfg(feature = "std")]
    header: GPTHeader,
    steps: vec::IntoIter<Step>,
}

#[cfg(feature = "alloc")]
impl Iterator for WriteSteps {
    type Item = Step;

    fn next(&mut self) -> Option<Step> {
        self.steps.next()
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        self.steps.size_hint()
    }
}

#[cfg(feature = "alloc")]
impl ExactSizeIterator for WriteSteps {}

#[cfg(feature = "alloc")]
impl FusedIterator for WriteSteps {}

#[cfg(all(test, feature = "std"))]
mod test {
    #![allow(clippy::disallowed_names)]

    use super::*;
    use std::format;
    use std::fs;
    use std::mem::size_of;
    use std::string::{String, ToString};
    use std::vec::Vec;

    const DISK1: &str = "tests/fixtures/disk1.img";
    const DISK2: &str = "tests/fixtures/disk2.img";
    const DISK3: &str = "tests/fixtures/disk3.img";
    const DISK4: &str = "tests/fixtures/disk4.img";
    const DISK5: &str = "tests/fixtures/disk5.img";

    #[test]
    fn read_header_and_partition_entries() {
        fn test(path: &str, ss: u64) {
            let mut f = fs::File::open(path).unwrap();

            f.seek(SeekFrom::Start(ss)).unwrap();
            let mut gpt = GPTHeader::read_from(&mut f).unwrap();

            f.seek(SeekFrom::Start(gpt.backup_lba * ss)).unwrap();
            assert!(GPTHeader::read_from(&mut f).is_ok());

            f.seek(SeekFrom::Start(gpt.partition_entry_lba * ss))
                .unwrap();
            let foo = GPTPartitionEntry::read_from(&mut f).unwrap();
            assert!(!foo.is_unused());

            f.seek(SeekFrom::Start(
                gpt.partition_entry_lba * ss + u64::from(gpt.size_of_partition_entry),
            ))
            .unwrap();
            let bar = GPTPartitionEntry::read_from(&mut f).unwrap();
            assert!(!bar.is_unused());

            let mut unused = 0;
            let mut used = 0;
            let mut partitions = Vec::new();
            for i in 0..gpt.number_of_partition_entries {
                f.seek(SeekFrom::Start(
                    gpt.partition_entry_lba * ss
                        + u64::from(i) * u64::from(gpt.size_of_partition_entry),
                ))
                .unwrap();
                let partition = GPTPartitionEntry::read_from(&mut f).unwrap();

                if partition.is_unused() {
                    unused += 1;
                } else {
                    used += 1;
                }

                // NOTE: testing that encoding the PartitionName (and the whole struct) works
                let data1 = partition.to_bytes();
                f.seek(SeekFrom::Start(
                    gpt.partition_entry_lba * ss
                        + u64::from(i) * u64::from(gpt.size_of_partition_entry),
                ))
                .unwrap();
                let mut data2 = vec![0; data1.len()];
                f.read_exact(&mut data2).unwrap();
                assert_eq!(data1, data2[..]);

                partitions.push(partition);
            }
            assert_eq!(unused, 126);
            assert_eq!(used, 2);

            let sum = gpt.crc32_checksum;
            gpt.update_crc32_checksum();
            assert_eq!(gpt.crc32_checksum, sum);
            assert_eq!(gpt.generate_crc32_checksum(), sum);
            assert_ne!(gpt.crc32_checksum, 0);

            let sum = gpt.partition_entry_array_crc32;
            gpt.update_partition_entry_array_crc32(&partitions).unwrap();
            assert_eq!(gpt.partition_entry_array_crc32, sum);
            assert_eq!(
                gpt.generate_partition_entry_array_crc32(&partitions)
                    .unwrap(),
                sum
            );
            assert_ne!(gpt.partition_entry_array_crc32, 0);
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn read_and_find_from_primary() {
        assert!(GPT::read_from(&mut fs::File::open(DISK1).unwrap(), 512).is_ok());
        assert!(GPT::read_from(&mut fs::File::open(DISK1).unwrap(), 4096).is_err());
        assert!(GPT::read_from(&mut fs::File::open(DISK2).unwrap(), 512).is_err());
        assert!(GPT::read_from(&mut fs::File::open(DISK2).unwrap(), 4096).is_ok());
        assert!(GPT::find_from(&mut fs::File::open(DISK1).unwrap()).is_ok());
        assert!(GPT::find_from(&mut fs::File::open(DISK2).unwrap()).is_ok());
    }

    #[test]
    fn input_too_short() {
        let mut empty = io::Cursor::new(vec![1; 5]);
        assert!(matches!(
            GPT::read_from(&mut empty, 512).expect_err("Should fail on short input"),
            Error::InvalidSignature
        ));
    }

    // A disk that refuses to read or write anything else than whole sectors, like the disks of
    // some operating systems do.
    struct WholeSectors {
        cur: io::Cursor<Vec<u8>>,
        sector_size: u64,
    }

    impl WholeSectors {
        fn new(data: Vec<u8>, sector_size: u64) -> WholeSectors {
            WholeSectors {
                cur: io::Cursor::new(data),
                sector_size,
            }
        }
    }

    impl Read for WholeSectors {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.cur.position() % self.sector_size != 0
                || buf.len() as u64 % self.sector_size != 0
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            self.cur.read(buf)
        }
    }

    impl Seek for WholeSectors {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.cur.seek(pos)
        }
    }

    impl Write for WholeSectors {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.cur.position() % self.sector_size != 0
                || buf.len() as u64 % self.sector_size != 0
            {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            self.cur.write(buf)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn read_whole_sectors() {
        fn test(path: &str, ss: u64) {
            let mut data = fs::read(path).unwrap();
            let gpt = GPT::read_from(&mut io::Cursor::new(&data), ss).unwrap();

            let mut reader = WholeSectors::new(data.clone(), ss);
            assert_eq!(GPT::read_from(&mut reader, ss).unwrap(), gpt);

            // from the backup header
            data[ss as usize] = 0;
            let mut reader = WholeSectors::new(data, ss);
            let backup = GPT::read_from(&mut reader, ss).unwrap();
            assert!(backup.is_backup());
            assert_eq!(backup[1], gpt[1]);
        }

        test(DISK1, 512);
        test(DISK2, 4096);

        let mut reader = WholeSectors::new(fs::read(DISK1).unwrap(), 512);
        assert_eq!(GPT::find_from(&mut reader).unwrap().sector_size, 512);
    }

    #[test]
    fn find_from_reader_refusing_sector_size_512() {
        let mut reader = WholeSectors::new(fs::read(DISK2).unwrap(), 4096);
        assert!(matches!(
            GPT::read_from(&mut reader, 512).unwrap_err(),
            Error::Io(_)
        ));
        assert_eq!(GPT::find_from(&mut reader).unwrap().sector_size, 4096);

        // the 4096 probe found nothing, which says nothing about the I/O error at 512
        let mut reader = WholeSectors::new(vec![0; 100 * 4096], 4096);
        assert!(matches!(
            GPT::read_from(&mut reader, 4096).unwrap_err(),
            Error::InvalidSignature
        ));
        assert!(matches!(
            GPT::find_from(&mut reader).unwrap_err(),
            Error::Io(_)
        ));

        // the 4096 probe found a GPT that is damaged, and its error describes the disk
        let mut data = fs::read(DISK2).unwrap();
        data[4096 + 16] ^= 0xff;
        let len = data.len();
        data[len - 4096 + 16] ^= 0xff;
        assert!(matches!(
            GPT::find_from(&mut WholeSectors::new(data, 4096)).unwrap_err(),
            Error::InvalidChecksum(..)
        ));

        // only an I/O error hints at a sector size the disk refuses, so others are returned as is
        let mut data = fs::read(DISK1).unwrap();
        data[512 + 16] ^= 0xff;
        let len = data.len();
        data[len - 512 + 16] ^= 0xff;
        assert!(matches!(
            GPT::find_from(&mut io::Cursor::new(data)).unwrap_err(),
            Error::InvalidChecksum(..)
        ));
    }

    struct Faulty {
        cur: io::Cursor<Vec<u8>>,
        refuse_seek_end: bool,
        refuse_reads: std::ops::Range<u64>,
    }

    impl Read for Faulty {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.refuse_reads.contains(&self.cur.position()) {
                return Err(io::Error::other("read refused"));
            }
            self.cur.read(buf)
        }
    }

    impl Seek for Faulty {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            if self.refuse_seek_end && matches!(pos, SeekFrom::End(_)) {
                return Err(io::Error::other("seek from the end refused"));
            }
            self.cur.seek(pos)
        }
    }

    #[test]
    fn read_from_returns_the_more_descriptive_error() {
        fn checksum_error(err: Error) -> (u32, u32) {
            match err {
                Error::InvalidChecksum(found, expected) => (found, expected),
                err => panic!("expected InvalidChecksum, got {err:?}"),
            }
        }
        fn read(data: Vec<u8>) -> Error {
            GPT::read_from(&mut io::Cursor::new(data), 512).unwrap_err()
        }

        let disk = fs::read(DISK1).unwrap();
        let len = disk.len();
        let primary = 512;
        let backup = len - 512;

        // a damaged copy over an absent one, whichever copy is damaged
        let mut data = disk.clone();
        data[primary + 16] ^= 0xff;
        data[backup..].fill(0);
        let primary_err = checksum_error(read(data));

        let mut data = disk.clone();
        data[primary..primary + 512].fill(0);
        data[backup + 16] ^= 0x0f;
        let backup_err = checksum_error(read(data));
        assert_ne!(primary_err, backup_err);

        // the primary wins a tie
        let mut data = disk.clone();
        data[primary + 16] ^= 0xff;
        data[backup + 16] ^= 0x0f;
        assert_eq!(checksum_error(read(data)), primary_err);

        // a damaged copy over an I/O error, whichever copy could not be read
        let mut data = disk.clone();
        data[primary + 16] ^= 0xff;
        let mut reader = Faulty {
            cur: io::Cursor::new(data),
            refuse_seek_end: false,
            refuse_reads: backup as u64..len as u64,
        };
        let err = GPT::read_from(&mut reader, 512).unwrap_err();
        assert_eq!(checksum_error(err), primary_err);

        let mut data = disk.clone();
        data[backup + 16] ^= 0x0f;
        let mut reader = Faulty {
            cur: io::Cursor::new(data),
            refuse_seek_end: false,
            refuse_reads: primary as u64..primary as u64 + 512,
        };
        let err = GPT::read_from(&mut reader, 512).unwrap_err();
        assert_eq!(checksum_error(err), backup_err);

        // an I/O error over an absent copy
        let mut data = disk.clone();
        data[primary..primary + 512].fill(0);
        let mut reader = Faulty {
            cur: io::Cursor::new(data),
            refuse_seek_end: false,
            refuse_reads: backup as u64..len as u64,
        };
        assert!(matches!(
            GPT::read_from(&mut reader, 512).unwrap_err(),
            Error::Io(_)
        ));

        // the seeks to the backup are ranked too
        let mut data = disk.clone();
        data[primary + 16] ^= 0xff;
        let mut reader = Faulty {
            cur: io::Cursor::new(data),
            refuse_seek_end: true,
            refuse_reads: 0..0,
        };
        let err = GPT::read_from(&mut reader, 512).unwrap_err();
        assert_eq!(checksum_error(err), primary_err);

        // a device shorter than a sector holds no GPT
        assert!(matches!(read(vec![0; 100]), Error::InvalidSignature));
    }

    #[test]
    fn probe_reports_each_copy() {
        fn test(path: &str, ss: u64) {
            let disk = fs::read(path).unwrap();
            let len = disk.len();
            let primary = ss as usize;
            let backup = len - ss as usize;
            let expected = GPT::read_from(&mut io::Cursor::new(&disk), ss).unwrap();

            let probe = GPT::probe(&mut io::Cursor::new(&disk), ss).unwrap();
            assert_eq!(probe.primary.unwrap(), expected);
            let gpt = probe.backup.unwrap();
            assert!(gpt.is_backup());
            assert_eq!(gpt.header.primary_lba, expected.header.backup_lba);
            assert_eq!(gpt.partitions, expected.partitions);
            assert_eq!(gpt.align, expected.align);

            // a damaged primary copy does not hide the backup one, and the other way around
            let mut data = disk.clone();
            data[primary + 16] ^= 0xff;
            let probe = GPT::probe(&mut io::Cursor::new(data), ss).unwrap();
            assert!(matches!(probe.primary, Err(Error::InvalidChecksum(..))));
            assert!(probe.backup.is_ok());

            let mut data = disk.clone();
            data[backup..].fill(0);
            let probe = GPT::probe(&mut io::Cursor::new(data), ss).unwrap();
            assert!(probe.primary.is_ok());
            assert!(matches!(probe.backup, Err(Error::InvalidSignature)));

            let mut data = disk.clone();
            data[primary + 16] ^= 0xff;
            data[backup + 16] ^= 0xff;
            let probe = GPT::probe(&mut io::Cursor::new(data), ss).unwrap();
            assert!(matches!(probe.primary, Err(Error::InvalidChecksum(..))));
            assert!(matches!(probe.backup, Err(Error::InvalidChecksum(..))));
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn probe_reports_the_errors_of_the_device() {
        let disk = fs::read(DISK1).unwrap();
        let len = disk.len() as u64;

        let mut reader = Faulty {
            cur: io::Cursor::new(disk.clone()),
            refuse_seek_end: true,
            refuse_reads: 0..0,
        };
        let probe = GPT::probe(&mut reader, 512).unwrap();
        assert!(probe.primary.is_ok());
        assert!(matches!(probe.backup, Err(Error::Io(_))));

        let mut reader = Faulty {
            cur: io::Cursor::new(disk),
            refuse_seek_end: false,
            refuse_reads: 512..1024,
        };
        let probe = GPT::probe(&mut reader, 512).unwrap();
        assert!(matches!(probe.primary, Err(Error::Io(_))));
        assert_eq!(probe.backup.unwrap().header.primary_lba, len / 512 - 1);

        // a device shorter than a sector has no backup copy
        let probe = GPT::probe(&mut io::Cursor::new(vec![0; 100]), 512).unwrap();
        assert!(matches!(probe.primary, Err(Error::InvalidSignature)));
        assert!(matches!(probe.backup, Err(Error::InvalidSignature)));

        // the last sector of a two-sector device holds the primary header, not a backup
        let mut data = fs::read(DISK1).unwrap()[..1024].to_vec();
        let mut header = GPTHeader::from_bytes(data[512..604].try_into().unwrap()).unwrap();
        header.number_of_partition_entries = 0;
        header.update_partition_entry_array_crc32(&[]).unwrap();
        header.update_crc32_checksum();
        data[512..604].copy_from_slice(&header.to_bytes());
        let probe = GPT::probe(&mut io::Cursor::new(data), 512).unwrap();
        assert!(probe.primary.unwrap().is_primary());
        assert!(matches!(probe.backup, Err(Error::InvalidSignature)));

        assert!(matches!(
            GPT::probe(&mut io::Cursor::new(vec![0; 1024]), 0),
            Err(Error::InvalidSectorSize(0))
        ));
    }

    #[test]
    fn probe_finds_the_backup_of_a_grown_disk() {
        fn test(path: &str, ss: u64) {
            let mut disk = fs::read(path).unwrap();
            let old_last_lba = disk.len() as u64 / ss - 1;
            let old_backup = disk.len() - ss as usize;
            disk.resize(disk.len() + 1024 * 1024, 0);

            let probe = GPT::probe(&mut io::Cursor::new(&disk), ss).unwrap();
            assert!(probe.primary.is_ok());
            let backup = probe.backup.unwrap();
            assert!(backup.is_backup());
            assert_eq!(backup.header.primary_lba, old_last_lba);

            // a damaged backup is reported with the error of the last sector
            disk[old_backup + 16] ^= 0xff;
            let probe = GPT::probe(&mut io::Cursor::new(&disk), ss).unwrap();
            assert!(probe.primary.is_ok());
            assert!(matches!(probe.backup, Err(Error::InvalidSignature)));
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn a_header_read_elsewhere_than_its_lba_is_invalid() {
        fn test(path: &str, ss: u64) {
            let mut disk = fs::read(path).unwrap();
            let ss_bytes = ss as usize;
            let backup = disk.len() - ss_bytes;
            disk.copy_within(backup.., ss_bytes);

            let probe = GPT::probe(&mut io::Cursor::new(&disk), ss).unwrap();
            assert!(matches!(
                probe.primary,
                Err(Error::InvalidHeaderLocation(found, 1)) if found == (backup / ss_bytes) as u64
            ));
            assert!(probe.backup.is_ok());

            assert!(GPT::read_from(&mut io::Cursor::new(&disk), ss)
                .unwrap()
                .is_backup());
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn find_backup() {
        fn test(path: &str, ss: u64) {
            let mut cur = io::Cursor::new(fs::read(path).unwrap());
            let mut gpt = GPT::read_from(&mut cur, ss).unwrap();
            assert_eq!(gpt.header.partition_entry_lba, 2);
            gpt.header.crc32_checksum = 1;
            cur.seek(SeekFrom::Start(gpt.sector_size)).unwrap();
            cur.write_all(&gpt.header.to_bytes()).unwrap();
            let maybe_gpt = GPT::read_from(&mut cur, gpt.sector_size);
            assert!(maybe_gpt.is_ok());
            let gpt = maybe_gpt.unwrap();
            let end = cur.seek(SeekFrom::End(0)).unwrap() / gpt.sector_size - 1;
            assert_eq!(gpt.header.primary_lba, end);
            assert_eq!(gpt.header.backup_lba, 1);
            assert_eq!(
                gpt.header.partition_entry_lba,
                gpt.header.last_usable_lba + 1
            );
            assert!(GPT::find_from(&mut cur).is_ok());
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn add_partition_left() {
        let mut gpt = GPT::find_from(&mut fs::File::open(DISK1).unwrap()).unwrap();
        gpt.align = 1;

        assert_eq!(gpt.find_first_place(10000), None);
        assert_eq!(gpt.find_first_place(4), Some(44));
        assert_eq!(gpt.find_first_place(8), Some(53));
    }

    #[test]
    fn truncated_input_returns_unexpected_eof() {
        fn test(path: &str, ss: u64) {
            let mut f = fs::File::open(path).unwrap();
            f.seek(SeekFrom::Start(ss)).unwrap();
            let header = GPTHeader::read_from(&mut f).unwrap();

            // A header that is 91 bytes long.
            let mut data = vec![0; ss as usize + 91];
            data[ss as usize..].copy_from_slice(&header.to_bytes()[..91]);
            match GPTHeader::read_from(&mut io::Cursor::new(&mut data[ss as usize..])) {
                Err(Error::Io(err)) => assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof),
                x => panic!("unexpected result: {x:?}"),
            }

            // A partition entry that is 127 bytes long.
            let mut data = [0; 127];
            data.copy_from_slice(&GPTPartitionEntry::empty().to_bytes()[..127]);
            match GPTPartitionEntry::read_from(&mut io::Cursor::new(&mut data[..])) {
                Err(Error::Io(err)) => assert_eq!(err.kind(), io::ErrorKind::UnexpectedEof),
                x => panic!("unexpected result: {x:?}"),
            }
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn add_partition_left_aligned() {
        let mut gpt = GPT::find_from(&mut fs::File::open(DISK1).unwrap()).unwrap();

        gpt.align = 10000;
        assert_eq!(gpt.find_first_place(1), None);
        gpt.align = 4;
        assert_eq!(gpt.find_first_place(4), Some(44));
        gpt.align = 6;
        assert_eq!(gpt.find_first_place(4), Some(54));
    }

    #[test]
    fn add_partition_right() {
        let mut gpt = GPT::find_from(&mut fs::File::open(DISK2).unwrap()).unwrap();
        gpt.align = 1;

        assert_eq!(gpt.find_last_place(10000), None);
        assert_eq!(gpt.find_last_place(5), Some(90));
        assert_eq!(gpt.find_last_place(20), Some(50));
    }

    #[test]
    fn add_partition_right_aligned() {
        let mut gpt = GPT::find_from(&mut fs::File::open(DISK2).unwrap()).unwrap();

        gpt.align = 10000;
        assert_eq!(gpt.find_last_place(1), None);
        gpt.align = 4;
        assert_eq!(gpt.find_last_place(5), Some(88));
        gpt.align = 8;
        assert_eq!(gpt.find_last_place(20), Some(48));

        // NOTE: special case where there is just enough space but it's not aligned
        gpt.align = 1;
        assert_eq!(gpt.find_last_place(54), Some(16));
        assert_eq!(gpt.find_last_place(55), None);
        gpt.align = 10;
        assert_eq!(gpt.find_last_place(54), None);
    }

    #[test]
    fn add_partition_optimal() {
        let mut gpt = GPT::find_from(&mut fs::File::open(DISK2).unwrap()).unwrap();
        gpt.align = 1;

        assert_eq!(gpt.find_optimal_place(10000), None);
        assert_eq!(gpt.find_optimal_place(5), Some(80));
        assert_eq!(gpt.find_optimal_place(20), Some(16));
    }

    #[test]
    fn add_partition_optimal_aligned() {
        let mut gpt = GPT::find_from(&mut fs::File::open(DISK2).unwrap()).unwrap();

        gpt.align = 10000;
        assert_eq!(gpt.find_optimal_place(1), None);
        gpt.align = 6;
        assert_eq!(gpt.find_optimal_place(5), Some(84));
        gpt.align = 9;
        assert_eq!(gpt.find_optimal_place(20), Some(18));
    }

    #[test]
    fn sort_partitions() {
        let mut gpt = GPT::find_from(&mut fs::File::open(DISK1).unwrap()).unwrap();
        gpt.align = 1;

        let starting_lba = gpt.find_first_place(4).unwrap();
        gpt[10] = GPTPartitionEntry {
            starting_lba,
            ending_lba: starting_lba + 3,
            attribute_bits: 0,
            partition_type_guid: [1; 16],
            partition_name: "Baz".into(),
            unique_partition_guid: [1; 16],
        };

        assert_eq!(
            gpt.iter()
                .filter(|(_, x)| x.is_used())
                .map(|(i, x)| (i, x.partition_name.to_string()))
                .collect::<Vec<_>>(),
            vec![
                (1, "Foo".to_string()),
                (2, "Bar".to_string()),
                (10, "Baz".to_string())
            ]
        );
        gpt.sort();
        assert_eq!(
            gpt.iter()
                .filter(|(_, x)| x.is_used())
                .map(|(i, x)| (i, x.partition_name.to_string()))
                .collect::<Vec<_>>(),
            vec![
                (1, "Foo".to_string()),
                (2, "Baz".to_string()),
                (3, "Bar".to_string())
            ]
        );
    }

    #[test]
    fn add_partition_on_unsorted_table() {
        let mut gpt = GPT::find_from(&mut fs::File::open(DISK1).unwrap()).unwrap();
        gpt.align = 1;

        let starting_lba = gpt.find_first_place(4).unwrap();
        gpt.partitions[10] = GPTPartitionEntry {
            starting_lba,
            ending_lba: starting_lba + 3,
            attribute_bits: 0,
            partition_type_guid: [1; 16],
            partition_name: "Baz".into(),
            unique_partition_guid: [1; 16],
        };

        assert_eq!(gpt.find_first_place(8), Some(53));
    }

    #[test]
    fn write_from_primary() {
        fn test(path: &str, ss: u64) {
            let mut f = fs::File::open(path).unwrap();
            let len = f.seek(SeekFrom::End(0)).unwrap();
            let data = vec![0; len as usize];
            let mut cur = io::Cursor::new(data);
            let mut gpt = GPT::read_from(&mut f, ss).unwrap();
            let backup_lba = gpt.header.backup_lba;
            gpt.write_into(&mut cur).unwrap();
            assert!(GPT::read_from(&mut cur, ss).is_ok());

            gpt.header.crc32_checksum = 1;
            cur.seek(SeekFrom::Start(ss)).unwrap();
            cur.write_all(&gpt.header.to_bytes()).unwrap();
            let maybe_gpt = GPT::read_from(&mut cur, ss);
            assert!(maybe_gpt.is_ok());
            let gpt = maybe_gpt.unwrap();
            assert_eq!(gpt.header.primary_lba, backup_lba);
            assert_eq!(gpt.header.backup_lba, 1);
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn write_from_backup() {
        fn test(path: &str, ss: u64) {
            let mut cur = io::Cursor::new(fs::read(path).unwrap());
            let mut gpt = GPT::read_from(&mut cur, ss).unwrap();
            let primary = gpt.clone();
            gpt.header.crc32_checksum = 1;
            let backup_lba = gpt.header.backup_lba;
            cur.seek(SeekFrom::Start(ss)).unwrap();
            cur.write_all(&gpt.header.to_bytes()).unwrap();
            let mut gpt = GPT::read_from(&mut cur, ss).unwrap();
            assert!(!gpt.is_primary());
            assert!(gpt.is_backup());
            let partition_entry_lba = gpt.header.partition_entry_lba;
            let first_usable_lba = gpt.header.first_usable_lba;
            let last_usable_lba = gpt.header.last_usable_lba;
            let primary_header = gpt.write_into(&mut cur).unwrap();
            assert!(primary_header.is_primary());
            assert!(!primary_header.is_backup());
            let mut gpt = GPT::read_from(&mut cur, ss).unwrap();
            assert_eq!(gpt.header.primary_lba, 1);
            assert_eq!(gpt.header.backup_lba, backup_lba);
            assert_eq!(gpt.header.partition_entry_lba, 2);
            assert_eq!(gpt.header.first_usable_lba, first_usable_lba);
            assert_eq!(gpt.header.last_usable_lba, last_usable_lba);
            assert_eq!(primary, gpt);

            gpt.header.crc32_checksum = 1;
            cur.seek(SeekFrom::Start(ss)).unwrap();
            cur.write_all(&gpt.header.to_bytes()).unwrap();
            let maybe_gpt = GPT::read_from(&mut cur, ss);
            assert!(maybe_gpt.is_ok());
            let gpt = maybe_gpt.unwrap();
            assert_eq!(gpt.header.primary_lba, backup_lba);
            assert_eq!(gpt.header.backup_lba, 1);
            assert_eq!(gpt.header.partition_entry_lba, partition_entry_lba);
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn write_with_changes() {
        fn test(path: &str, ss: u64) {
            let mut f = fs::File::open(path).unwrap();
            let len = f.seek(SeekFrom::End(0)).unwrap();
            let data = vec![0; len as usize];
            let mut cur = io::Cursor::new(data);
            let mut gpt = GPT::read_from(&mut f, ss).unwrap();
            let backup_lba = gpt.header.backup_lba;

            assert!(gpt.remove(1).is_ok());
            gpt.write_into(&mut cur).unwrap();
            let maybe_gpt = GPT::read_from(&mut cur, ss);
            assert!(maybe_gpt.is_ok(), "{:?}", maybe_gpt.err());

            gpt.header.crc32_checksum = 1;
            cur.seek(SeekFrom::Start(ss)).unwrap();
            cur.write_all(&gpt.header.to_bytes()).unwrap();
            let maybe_gpt = GPT::read_from(&mut cur, ss);
            assert!(maybe_gpt.is_ok());
            let gpt = maybe_gpt.unwrap();
            assert_eq!(gpt.header.primary_lba, backup_lba);
            assert_eq!(gpt.header.backup_lba, 1);
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    #[allow(clippy::manual_swap)]
    fn write_invalid_boundaries() {
        fn test(path: &str, ss: u64) {
            let mut cur = io::Cursor::new(fs::read(path).unwrap());
            // start before first_usable_lba
            let mut gpt = GPT::read_from(&mut cur, ss).unwrap();
            gpt[1].starting_lba = gpt.header.first_usable_lba - 1;
            gpt.write_into(&mut cur).unwrap_err();
            // end before start
            let mut gpt = GPT::read_from(&mut cur, ss).unwrap();
            let start = gpt[1].starting_lba;
            gpt[1].starting_lba = gpt[1].ending_lba;
            gpt[1].ending_lba = start;
            gpt.write_into(&mut cur).unwrap_err();
            // overlap
            let mut gpt = GPT::read_from(&mut cur, ss).unwrap();
            gpt[1].ending_lba = gpt[2].starting_lba;
            gpt.write_into(&mut cur).unwrap_err();
            // end after last_usable_lba
            let mut gpt = GPT::read_from(&mut cur, ss).unwrap();
            gpt[2].ending_lba = gpt.header.last_usable_lba + 1;
            gpt.write_into(&mut cur).unwrap_err();
            // round-trip, everything valid
            let mut gpt = GPT::read_from(&mut cur, ss).unwrap();
            gpt.write_into(&mut cur).unwrap();
        }
        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[derive(Debug, PartialEq, Eq)]
    enum Op {
        Write(u64, Vec<u8>),
        Flush,
    }

    struct Recorder {
        cur: io::Cursor<Vec<u8>>,
        ops: Vec<Op>,
    }

    impl Recorder {
        fn new(data: Vec<u8>) -> Recorder {
            Recorder {
                cur: io::Cursor::new(data),
                ops: Vec::new(),
            }
        }
    }

    impl Write for Recorder {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let offset = self.cur.position();
            let n = self.cur.write(buf)?;
            self.ops.push(Op::Write(offset, buf[..n].to_vec()));
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            self.ops.push(Op::Flush);
            Ok(())
        }
    }

    impl Seek for Recorder {
        fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
            self.cur.seek(pos)
        }
    }

    #[test]
    fn write_whole_sectors_and_flush_after_each_copy() {
        fn test(path: &str, ss: u64) {
            let mut rec = Recorder::new(fs::read(path).unwrap());
            let mut gpt = GPT::read_from(&mut rec.cur, ss).unwrap();
            assert!(gpt.is_primary());
            let backup = gpt.write_into(&mut rec).unwrap();

            let offsets = rec
                .ops
                .iter()
                .map(|op| match op {
                    Op::Write(offset, data) => {
                        assert_eq!(offset % ss, 0);
                        assert_eq!(data.len() as u64 % ss, 0);
                        Some(*offset)
                    }
                    Op::Flush => None,
                })
                .collect::<Vec<_>>();
            assert_eq!(
                offsets,
                vec![
                    Some(backup.partition_entry_lba * ss),
                    Some(backup.primary_lba * ss),
                    None,
                    Some(gpt.header.partition_entry_lba * ss),
                    Some(gpt.header.primary_lba * ss),
                    None,
                ]
            );
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn write_interrupted_leaves_a_valid_copy() {
        fn test(path: &str, ss: u64, corrupt_backup: bool) {
            let mut data = fs::read(path).unwrap();
            if corrupt_backup {
                // the backup copy is not checked when the primary copy can be read
                let offset = data.len() - ss as usize;
                data[offset] = 0;
            }
            let mut rec = Recorder::new(data.clone());
            let mut gpt = GPT::read_from(&mut rec.cur, ss).unwrap();
            assert!(gpt.is_primary());
            let name = gpt[1].partition_name.to_string();
            gpt[1].partition_name = "Bar".into();
            gpt.write_into(&mut rec).unwrap();

            let mut copies = Vec::new();
            for op in rec.ops.iter() {
                if let Op::Write(offset, buf) = op {
                    let offset = *offset as usize;
                    data[offset..offset + buf.len()].copy_from_slice(buf);
                }
                let gpt = GPT::read_from(&mut io::Cursor::new(&data), ss).unwrap();
                copies.push((gpt.is_primary(), gpt[1].partition_name.to_string()));
            }
            assert_eq!(copies.first().unwrap(), &(true, name));
            assert_eq!(copies.last().unwrap(), &(true, "Bar".to_string()));
        }

        test(DISK1, 512, false);
        test(DISK1, 512, true);
        test(DISK2, 4096, false);
        test(DISK2, 4096, true);
    }

    #[test]
    fn write_zeroes_reserved_bytes() {
        fn test(path: &str, ss: u64) {
            let len = fs::read(path).unwrap().len();
            let mut cur = io::Cursor::new(vec![0xff; len]);
            let mut gpt = GPT::read_from(&mut fs::File::open(path).unwrap(), ss).unwrap();
            let backup = gpt.write_into(&mut cur).unwrap();

            let data = cur.into_inner();
            for header in [&gpt.header, &backup] {
                let start = (header.primary_lba * ss) as usize;
                assert_eq!(&data[start..start + 8], b"EFI PART");
                assert!(data[start + 92..start + ss as usize]
                    .iter()
                    .all(|x| *x == 0));
            }
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn write_zeroes_the_padding_after_the_entry_array() {
        // NOTE: with the default 128 entries the array is 16 KiB, a whole number of sectors for
        //       every power-of-two sector size up to 16 KiB, so `write_zeroes_reserved_bytes` never
        //       sees a padded tail. With 130 entries the array has a padded tail at 512-byte
        //       sectors. UEFI reserves those bytes and does not cover them with the entry array
        //       CRC; gptman zeroes them like the reserved bytes after the header.
        let ss = 512;
        let mut cur = io::Cursor::new(vec![0xff; 200 * ss as usize]);
        let mut gpt = GPT::new_from(&mut cur, ss, [0xff; 16]).unwrap();
        gpt.resize_partition_entry_array(130).unwrap();
        let backup = gpt.write_into(&mut cur).unwrap();

        let data = cur.into_inner();
        let len: usize = 130 * 128;
        let padded = len.next_multiple_of(ss as usize);
        assert!(
            padded > len,
            "the array has to have a padded tail to test it"
        );
        for lba in [gpt.header.partition_entry_lba, backup.partition_entry_lba] {
            let start = (lba * ss) as usize;
            assert!(data[start + len..start + padded].iter().all(|x| *x == 0));
        }
        // the primary copy is read on its own: `GPT::read_from` would fall back to the backup copy
        // if the primary one were broken, and the test would pass without checking it
        let mut cur = io::Cursor::new(&data);
        cur.seek(SeekFrom::Start(ss)).unwrap();
        let primary = GPTHeader::read_from(&mut cur).unwrap();
        assert!(primary.read_partitions(&mut cur, ss).is_ok());

        // the backup copy is whole too: its array does not run into its header
        let last_lba = data.len() as u64 / ss - 1;
        assert_eq!(backup.primary_lba, last_lba);
        cur.seek(SeekFrom::Start(last_lba * ss)).unwrap();
        let header = GPTHeader::read_from(&mut cur).unwrap();
        assert_eq!(header.number_of_partition_entries, 130);
        assert_eq!(header.partition_entry_lba, backup.partition_entry_lba);
        assert!(header.read_partitions(&mut cur, ss).is_ok());
    }

    #[test]
    fn write_with_barrier() {
        fn test(path: &str, ss: u64) {
            let mut rec = Recorder::new(fs::read(path).unwrap());
            let mut gpt = GPT::read_from(&mut rec.cur, ss).unwrap();

            // the barrier is called after each copy has been written, the writer is not flushed
            let mut writes = Vec::new();
            gpt.write_into_with_barrier(&mut rec, |rec| {
                writes.push(rec.ops.len());
                Ok(())
            })
            .unwrap();
            assert_eq!(writes, vec![2, 4]);
            assert!(!rec.ops.contains(&Op::Flush));

            // the copy that has been read is not touched if the first barrier fails
            let mut rec = Recorder::new(fs::read(path).unwrap());
            let err = gpt
                .write_into_with_barrier(&mut rec, |_| Err(io::Error::other("barrier")))
                .unwrap_err();
            assert!(matches!(err, Error::Io(_)));
            assert_eq!(rec.ops.len(), 2);
            assert!(rec
                .ops
                .iter()
                .all(|op| matches!(op, Op::Write(offset, _) if *offset > 2 * ss)));
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn write_into_file() {
        fn test(path: &str, ss: u64) {
            let tmp = tempfile::NamedTempFile::new().unwrap();
            fs::copy(path, tmp.path()).unwrap();
            let mut f = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(tmp.path())
                .unwrap();
            let mut gpt = GPT::read_from(&mut f, ss).unwrap();
            gpt[1].partition_name = "Bar".into();
            let backup = gpt.write_into_file(&mut f).unwrap();
            drop(f);

            let mut f = fs::File::open(tmp.path()).unwrap();
            let primary = GPT::read_from(&mut f, ss).unwrap();
            assert_eq!(primary, gpt);
            f.seek(SeekFrom::Start(backup.primary_lba * ss)).unwrap();
            assert_eq!(GPTHeader::read_from(&mut f).unwrap(), backup);
            assert_eq!(backup.read_partitions(&mut f, ss).unwrap()[0], gpt[1]);
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn invalid_sector_sizes_are_rejected() {
        // NOTE: every logical block size in use is a power of two of at least 512 bytes. Zero
        //       used to divide by zero, and the other values are sizes no device has.
        for ss in [0u64, 256, 511, 513, 1536] {
            let mut cur = io::Cursor::new(vec![0; 100 * 512]);
            match GPT::new_from(&mut cur, ss, [0xff; 16]) {
                Err(Error::InvalidSectorSize(x)) if x == ss => {}
                x => panic!("unexpected result for new_from with {ss}: {x:?}"),
            }

            match GPTHeader::new_from(&mut cur, ss, [0xff; 16]) {
                Err(Error::InvalidSectorSize(x)) if x == ss => {}
                x => panic!("unexpected result for GPTHeader::new_from with {ss}: {x:?}"),
            }

            let mut f = fs::File::open(DISK1).unwrap();
            match GPT::read_from(&mut f, ss) {
                Err(Error::InvalidSectorSize(x)) if x == ss => {}
                x => panic!("unexpected result for read_from with {ss}: {x:?}"),
            }

            f.seek(SeekFrom::Start(512)).unwrap();
            let mut header = GPTHeader::read_from(&mut f).unwrap();
            match header.read_partitions(&mut f, ss) {
                Err(Error::InvalidSectorSize(x)) if x == ss => {}
                x => panic!("unexpected result for read_partitions with {ss}: {x:?}"),
            }

            match header.update_from(&mut f, ss) {
                Err(Error::InvalidSectorSize(x)) if x == ss => {}
                x => panic!("unexpected result for GPTHeader::update_from with {ss}: {x:?}"),
            }

            let mut gpt = GPT::read_from(&mut f, 512).unwrap();
            gpt.sector_size = ss;
            match gpt.get_partition_byte_range(1) {
                Err(Error::InvalidSectorSize(x)) if x == ss => {}
                x => panic!("unexpected result for get_partition_byte_range with {ss}: {x:?}"),
            }

            let mut gpt = GPT::new_from(&mut cur, 512, [0xff; 16]).unwrap();
            let partitions = gpt.partitions.clone();
            let before = cur.get_ref().clone();
            match gpt.header.write_into(&mut cur, ss, &partitions) {
                Err(Error::InvalidSectorSize(x)) if x == ss => {}
                x => panic!("unexpected result for GPTHeader::write_into with {ss}: {x:?}"),
            }
            assert_eq!(cur.get_ref(), &before, "the disk was written to");

            let before = cur.get_ref().clone();
            gpt.sector_size = ss;
            match gpt.write_protective_mbr_into(&mut cur) {
                Err(Error::InvalidSectorSize(x)) if x == ss => {}
                x => panic!("unexpected result for write_protective_mbr_into with {ss}: {x:?}"),
            }
            assert_eq!(cur.get_ref(), &before, "the disk was written to");

            match gpt.write_bootable_protective_mbr_into(&mut cur) {
                Err(Error::InvalidSectorSize(x)) if x == ss => {}
                x => panic!(
                    "unexpected result for write_bootable_protective_mbr_into with {ss}: {x:?}"
                ),
            }
            assert_eq!(cur.get_ref(), &before, "the disk was written to");

            match gpt.write_into(&mut cur) {
                Err(Error::InvalidSectorSize(x)) if x == ss => {}
                x => panic!("unexpected result for GPT::write_into with {ss}: {x:?}"),
            }
            assert_eq!(cur.get_ref(), &before, "the disk was written to");

            let tmp = tempfile::NamedTempFile::new().unwrap();
            fs::write(tmp.path(), &before).unwrap();
            let mut file = fs::OpenOptions::new()
                .read(true)
                .write(true)
                .open(tmp.path())
                .unwrap();
            match gpt.write_into_file(&mut file) {
                Err(Error::InvalidSectorSize(x)) if x == ss => {}
                x => panic!("unexpected result for GPT::write_into_file with {ss}: {x:?}"),
            }
            drop(file);
            assert_eq!(
                fs::read(tmp.path()).unwrap(),
                before,
                "the file was written to"
            );
        }
    }

    #[test]
    fn gpt_write_into_rejects_a_sector_size_changed_after_construction() {
        // NOTE: `sector_size` is a public field, so it has to be checked where it is used and not
        //       only when the GPT is made.
        let mut cur = io::Cursor::new(vec![0; 100 * 512]);
        let mut gpt = GPT::new_from(&mut cur, 512, [0xff; 16]).unwrap();
        gpt.sector_size = 0;

        let before = cur.get_ref().clone();
        match gpt.write_into(&mut cur) {
            Err(Error::InvalidSectorSize(0)) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        assert_eq!(cur.get_ref(), &before, "the disk was written to");
    }

    #[test]
    fn write_into_rejects_an_overflowing_lba() {
        // NOTE: the byte offsets used to be computed with a plain multiplication, which panics in
        //       debug and wraps in release: a wrapped offset silently writes the table somewhere
        //       else on the disk instead of failing. The write path must return `Err(Overflow)`
        //       before touching the disk.
        for (sector_size, lba) in [(512u64, u64::MAX / 2), (4096, 1u64 << 53)] {
            let mut cur = io::Cursor::new(vec![0; 100 * 512]);
            let mut gpt = GPT::new_from(&mut cur, 512, [0xff; 16]).unwrap();
            gpt.header.partition_entry_lba = lba;
            // the backup header is moved past the array, or the array would be rejected as past
            // the last header before its offset is computed
            gpt.header.backup_lba = lba + 64;
            gpt.header.update_crc32_checksum();

            let before = cur.get_ref().clone();
            match gpt
                .header
                .write_into(&mut cur, sector_size, &gpt.partitions.clone())
            {
                Err(Error::Overflow) => {}
                x => panic!("unexpected result for {sector_size}/{lba}: {x:?}"),
            }
            assert_eq!(cur.get_ref(), &before, "the disk was written to");
        }
    }

    #[test]
    fn gpt_write_into_validates_both_copies_before_writing() {
        // NOTE: the backup copy used to be written, and the barrier passed, before the offsets of
        //       the primary copy were computed: an overflowing primary LBA returned an error after
        //       the disk had been changed.
        let mut cur = io::Cursor::new(vec![0; 100 * 512]);
        let mut gpt = GPT::new_from(&mut cur, 512, [0xff; 16]).unwrap();
        gpt.header.primary_lba = u64::MAX / 2;

        let before = cur.get_ref().clone();
        match gpt.write_into(&mut cur) {
            Err(Error::Overflow) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        assert_eq!(cur.get_ref(), &before, "the disk was written to");
    }

    #[test]
    fn new_from_rejects_a_disk_too_small_for_a_gpt() {
        // NOTE: the layout used to be computed with plain subtractions: an empty or tiny disk
        //       panicked, and a 40-sector one gave a first usable LBA past the last one.
        for sectors in [0, 10, 40, 67] {
            let mut cur = io::Cursor::new(vec![0; sectors * 512]);
            match GPT::new_from(&mut cur, 512, [0xff; 16]) {
                Err(Error::DiskTooSmall) => {}
                x => panic!("unexpected result for {sectors} sectors: {x:?}"),
            }
        }

        // two headers, two 32-sector arrays, the protective MBR and one usable sector
        let mut cur = io::Cursor::new(vec![0; 68 * 512]);
        let gpt = GPT::new_from(&mut cur, 512, [0xff; 16]).unwrap();
        assert_eq!(gpt.header.first_usable_lba, 34);
        assert_eq!(gpt.header.last_usable_lba, 34);
    }

    #[test]
    fn update_from_leaves_the_header_unchanged_on_error() {
        let mut cur = io::Cursor::new(vec![0; 100 * 512]);
        let mut header = GPTHeader::new_from(&mut cur, 512, [0xff; 16]).unwrap();
        let before = header.clone();

        match header.update_from(&mut io::Cursor::new(vec![0; 10 * 512]), 512) {
            Err(Error::DiskTooSmall) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        assert_eq!(header, before);
    }

    #[test]
    fn update_from_without_partition_entries() {
        let mut cur = io::Cursor::new(vec![0; 100 * 512]);
        let mut header = GPTHeader::new_from(&mut cur, 512, [0xff; 16]).unwrap();
        header.number_of_partition_entries = 0;
        header.update_from(&mut cur, 512).unwrap();
        assert_eq!(header.first_usable_lba, 34);
        assert_eq!(header.last_usable_lba, 98);
        assert_eq!(header.backup_lba, 99);
    }

    #[test]
    fn write_into_rejects_an_array_that_does_not_fit_the_layout() {
        // NOTE: issue #153: growing the array without laying the GPT out again made the primary
        //       array run into the first usable LBA and the backup array into the backup header.
        let ss = 512;
        let mut cur = io::Cursor::new(vec![0; 200 * ss as usize]);
        let mut gpt = GPT::new_from(&mut cur, ss, [0xff; 16]).unwrap();
        while gpt.partitions.len() < 130 {
            gpt.partitions.push(GPTPartitionEntry::empty());
        }
        gpt.header.number_of_partition_entries = 130;

        let before = cur.get_ref().clone();
        match gpt.write_into(&mut cur) {
            Err(Error::InvalidPartitionEntryArrayLayout) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        assert_eq!(cur.get_ref(), &before, "the disk was written to");

        // each copy is checked on its own: the primary array runs into the usable sectors
        let mut header = gpt.header.clone();
        match header.write_into(&mut cur, ss, &gpt.partitions) {
            Err(Error::InvalidPartitionEntryArrayLayout) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        assert_eq!(cur.get_ref(), &before, "the disk was written to");

        gpt.resize_partition_entry_array(130).unwrap();
        gpt.write_into(&mut cur).unwrap();
    }

    fn used_partition(starting_lba: u64, ending_lba: u64) -> GPTPartitionEntry {
        GPTPartitionEntry {
            partition_type_guid: [0xff; 16],
            unique_partition_guid: [0xfe; 16],
            starting_lba,
            ending_lba,
            attribute_bits: 0,
            partition_name: "foo".into(),
        }
    }

    #[test]
    fn resize_partition_entry_array_grows_the_table() {
        let ss = 512;
        let mut cur = io::Cursor::new(vec![0; 8192 * ss as usize]);
        let mut gpt = GPT::new_from(&mut cur, ss, [0xff; 16]).unwrap();
        gpt.resize_partition_entry_array(1024).unwrap();
        assert_eq!(gpt.header.number_of_partition_entries, 1024);
        assert_eq!(gpt.partitions.len(), 1024);
        assert_eq!(gpt.header.first_usable_lba, 2 + 256);
        assert_eq!(gpt.header.last_usable_lba, 8191 - 256 - 1);
        assert_eq!(gpt.header.backup_lba, 8191);
        assert_eq!(gpt.header.partition_entry_lba, 2);

        gpt[1000] = used_partition(2048, 4095);
        gpt.write_into(&mut cur).unwrap();
        gpt.write_protective_mbr_into(&mut cur).unwrap();

        let read = GPT::read_from(&mut cur, ss).unwrap();
        assert!(read.is_primary());
        assert_eq!(read.header.number_of_partition_entries, 1024);
        assert_eq!(read[1000], gpt[1000]);
        assert_eq!(read.header, gpt.header);

        // the backup copy is whole too
        cur.seek(SeekFrom::Start(8191 * ss)).unwrap();
        let backup = GPTHeader::read_from(&mut cur).unwrap();
        assert_eq!(backup.partition_entry_lba, 8191 - 256);
        assert_eq!(
            backup.read_partitions(&mut cur, ss).unwrap()[999],
            gpt[1000]
        );
    }

    #[test]
    fn resize_partition_entry_array_rejects_an_invalid_size() {
        let mut cur = io::Cursor::new(vec![0; 8192 * 512]);
        let mut gpt = GPT::new_from(&mut cur, 512, [0xff; 16]).unwrap();
        let before = gpt.clone();
        for (count, size) in [(0, 0), (127, 127 * 128), (131_073, 131_073 * 128)] {
            match gpt.resize_partition_entry_array(count) {
                Err(Error::InvalidPartitionEntryArraySize(x)) if x == size => {}
                x => panic!("unexpected result for {count} entries: {x:?}"),
            }
        }
        assert_eq!(gpt, before);
    }

    #[test]
    fn resize_partition_entry_array_keeps_the_used_entries() {
        let mut cur = io::Cursor::new(vec![0; 8192 * 512]);
        let mut gpt = GPT::new_from(&mut cur, 512, [0xff; 16]).unwrap();
        gpt.resize_partition_entry_array(1024).unwrap();
        gpt[600] = used_partition(2048, 4095);
        gpt[1000] = used_partition(4096, 6143);
        let before = gpt.clone();

        match gpt.resize_partition_entry_array(512) {
            Err(Error::InvalidPartitionNumber(600)) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        assert_eq!(gpt, before);

        gpt.remove(600).unwrap();
        match gpt.resize_partition_entry_array(999) {
            Err(Error::InvalidPartitionNumber(1000)) => {}
            x => panic!("unexpected result: {x:?}"),
        }

        gpt.resize_partition_entry_array(1000).unwrap();
        assert_eq!(gpt.partitions.len(), 1000);
        assert_eq!(gpt[1000], before[1000]);
        // shrinking the array does not move the first usable LBA down
        assert_eq!(gpt.header.first_usable_lba, 2 + 256);
    }

    #[test]
    fn resize_partition_entry_array_does_not_run_into_a_partition() {
        let ss = 512;
        let mut cur = io::Cursor::new(vec![0; 8192 * ss as usize]);
        let mut gpt = GPT::new_from(&mut cur, ss, [0xff; 16]).unwrap();
        gpt[1] = used_partition(2048, 4095);
        gpt[2] = used_partition(6144, 8000);
        let before = gpt.clone();

        // 1024 entries take 256 sectors: the backup array starts at 8191 - 256, inside partition 2
        match gpt.resize_partition_entry_array(1024) {
            Err(Error::NoSpaceLeft) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        assert_eq!(gpt, before);

        // 16384 entries take 4096 sectors: both arrays and the headers need more than 8192
        match gpt.resize_partition_entry_array(16384) {
            Err(Error::DiskTooSmall) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        assert_eq!(gpt, before);

        // the primary array runs into the start of partition 1
        gpt.remove(2).unwrap();
        gpt[1] = used_partition(100, 4095);
        match gpt.resize_partition_entry_array(512) {
            Err(Error::NoSpaceLeft) => {}
            x => panic!("unexpected result: {x:?}"),
        }
    }

    #[test]
    fn resize_partition_entry_array_of_a_backup_copy() {
        let ss = 512;
        let mut cur = io::Cursor::new(vec![0; 8192 * ss as usize]);
        let mut gpt = GPT::new_from(&mut cur, ss, [0xff; 16]).unwrap();
        gpt[1] = used_partition(2048, 4095);
        gpt.write_into(&mut cur).unwrap();

        // break the primary header so the backup copy is read
        cur.seek(SeekFrom::Start(ss)).unwrap();
        cur.write_all(&[0; 8]).unwrap();
        let mut gpt = GPT::read_from(&mut cur, ss).unwrap();
        assert!(gpt.is_backup());

        gpt.resize_partition_entry_array(1024).unwrap();
        assert_eq!(gpt.header.primary_lba, 8191);
        assert_eq!(gpt.header.backup_lba, 1);
        assert_eq!(gpt.header.first_usable_lba, 2 + 256);
        assert_eq!(gpt.header.last_usable_lba, 8191 - 256 - 1);
        assert_eq!(gpt.header.partition_entry_lba, 8191 - 256);

        gpt.write_into(&mut cur).unwrap();
        let read = GPT::read_from(&mut cur, ss).unwrap();
        assert!(read.is_primary());
        assert_eq!(read.header.number_of_partition_entries, 1024);
        assert_eq!(read.header.first_usable_lba, 2 + 256);
        assert_eq!(read[1], gpt[1]);
    }

    // A GPT whose primary partition entry array starts at LBA 10 rather than 2, as `sgdisk -j`
    // makes for boards that keep a bootloader in the first sectors.
    fn gpt_with_a_moved_primary_array(cur: &mut io::Cursor<Vec<u8>>) -> GPT {
        let mut gpt = GPT::new_from(cur, 512, [0xff; 16]).unwrap();
        gpt.header.partition_entry_lba = 10;
        gpt.header.first_usable_lba = 2048;
        gpt[1] = used_partition(2048, 4095);
        gpt
    }

    #[test]
    fn write_into_keeps_the_backup_array_at_the_end_whatever_the_primary_array_lba() {
        // NOTE: the copies used to be told apart by `partition_entry_lba == 2`: the backup array
        //       of such a GPT was written at LBA 2, where the primary array then overwrote it.
        let ss = 512;
        let mut cur = io::Cursor::new(vec![0; 8192 * ss as usize]);
        let mut gpt = gpt_with_a_moved_primary_array(&mut cur);
        let backup = gpt.write_into(&mut cur).unwrap();
        assert_eq!(backup.partition_entry_lba, gpt.header.last_usable_lba + 1);

        cur.seek(SeekFrom::Start(8191 * ss)).unwrap();
        let header = GPTHeader::read_from(&mut cur).unwrap();
        assert_eq!(header, backup);
        assert_eq!(header.read_partitions(&mut cur, ss).unwrap()[0], gpt[1]);

        let read = GPT::read_from(&mut cur, ss).unwrap();
        assert_eq!(read.header.partition_entry_lba, 10);
        assert_eq!(read[1], gpt[1]);
    }

    #[test]
    fn re_layout_keeps_a_moved_primary_array_and_first_usable_lba() {
        let mut cur = io::Cursor::new(vec![0; 8192 * 512]);
        let mut gpt = gpt_with_a_moved_primary_array(&mut cur);
        let mut header = gpt.header.clone();
        header.update_from(&mut cur, 512).unwrap();
        assert_eq!(header.partition_entry_lba, 10);
        assert_eq!(header.first_usable_lba, 2048);

        gpt.resize_partition_entry_array(256).unwrap();
        assert_eq!(gpt.header.partition_entry_lba, 10);
        assert_eq!(gpt.header.first_usable_lba, 2048);
        gpt.write_into(&mut cur).unwrap();

        // the first usable LBA follows an array that grows past it
        gpt.remove(1).unwrap();
        gpt.resize_partition_entry_array(8192).unwrap();
        assert_eq!(gpt.header.partition_entry_lba, 10);
        assert_eq!(gpt.header.first_usable_lba, 10 + 2048);
    }

    #[test]
    fn update_from_moves_the_first_usable_lba_past_a_growing_primary_array() {
        let mut cur = io::Cursor::new(vec![0; 8192 * 512]);
        let mut gpt = gpt_with_a_moved_primary_array(&mut cur);
        gpt.remove(1).unwrap();
        while gpt.partitions.len() < 8192 {
            gpt.partitions.push(GPTPartitionEntry::empty());
        }
        gpt.header.number_of_partition_entries = 8192;
        gpt.header.update_from(&mut cur, 512).unwrap();
        assert_eq!(gpt.header.partition_entry_lba, 10);
        assert_eq!(gpt.header.first_usable_lba, 10 + 2048);
        assert_eq!(gpt.header.last_usable_lba, 8191 - 2048 - 1);

        gpt.write_into(&mut cur).unwrap();
        let read = GPT::read_from(&mut cur, 512).unwrap();
        assert_eq!(read.header.partition_entry_lba, 10);
        assert_eq!(read.header.first_usable_lba, 10 + 2048);
        assert_eq!(read.partitions.len(), 8192);
    }

    #[test]
    fn update_from_lays_out_a_backup_copy_around_its_array() {
        let ss = 512;
        let mut cur = io::Cursor::new(vec![0; 8192 * ss as usize]);
        let mut gpt = GPT::new_from(&mut cur, ss, [0xff; 16]).unwrap();
        gpt[1] = used_partition(2048, 4095);
        gpt.write_into(&mut cur).unwrap();

        // break the primary header so the backup copy is read
        cur.seek(SeekFrom::Start(ss)).unwrap();
        cur.write_all(&[0; 8]).unwrap();
        let mut gpt = GPT::read_from(&mut cur, ss).unwrap();
        assert!(gpt.is_backup());

        while gpt.partitions.len() < 1024 {
            gpt.partitions.push(GPTPartitionEntry::empty());
        }
        gpt.header.number_of_partition_entries = 1024;
        gpt.header.update_from(&mut cur, ss).unwrap();
        assert_eq!(gpt.header.primary_lba, 8191);
        assert_eq!(gpt.header.backup_lba, 1);
        assert_eq!(gpt.header.first_usable_lba, 2 + 256);
        assert_eq!(gpt.header.last_usable_lba, 8191 - 256 - 1);
        assert_eq!(gpt.header.partition_entry_lba, 8191 - 256);

        gpt.write_into(&mut cur).unwrap();
        let read = GPT::read_from(&mut cur, ss).unwrap();
        assert!(read.is_primary());
        assert_eq!(read.header.number_of_partition_entries, 1024);
        assert_eq!(read.header.first_usable_lba, 2 + 256);
        assert_eq!(read[1], gpt[1]);
    }

    #[test]
    fn update_from_after_growing_the_disk_keeps_the_bootloader() {
        // NOTE: `update_from` used to move the primary array back to LBA 2 and the first usable LBA
        //       to right after it, over the bootloader a `sgdisk -j` disk keeps in those sectors.
        let ss = 512;
        let mut cur = io::Cursor::new(vec![0; 8192 * ss as usize]);
        let mut gpt = gpt_with_a_moved_primary_array(&mut cur);
        let bootloader = [2..10, 42..2048].map(|x| x.start as usize * 512..x.end as usize * 512);
        for x in &bootloader {
            cur.get_mut()[x.clone()].fill(0xab);
        }
        gpt.write_into(&mut cur).unwrap();

        cur.get_mut().resize(16384 * ss as usize, 0);
        gpt.header.update_from(&mut cur, ss).unwrap();
        gpt.write_into(&mut cur).unwrap();

        for x in bootloader {
            assert!(cur.get_ref()[x].iter().all(|&b| b == 0xab));
        }
        let read = GPT::read_from(&mut cur, ss).unwrap();
        assert_eq!(read.header.partition_entry_lba, 10);
        assert_eq!(read.header.first_usable_lba, 2048);
        assert_eq!(read.header.backup_lba, 16383);
        assert_eq!(read[1], gpt[1]);
    }

    #[test]
    fn write_into_rejects_a_last_usable_lba_at_the_end_of_the_lba_range() {
        let mut cur = io::Cursor::new(vec![0; 100 * 512]);
        let mut gpt = GPT::new_from(&mut cur, 512, [0xff; 16]).unwrap();
        gpt.header.last_usable_lba = u64::MAX;
        let before = cur.get_ref().clone();
        match gpt.write_into(&mut cur) {
            Err(Error::InvalidPartitionEntryArrayLayout) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        assert_eq!(cur.get_ref(), &before, "the disk was written to");
    }

    #[test]
    fn write_into_rejects_a_header_inside_the_usable_sectors() {
        let ss = 512;
        let mut cur = io::Cursor::new(vec![0; 8192 * ss as usize]);
        let mut gpt = GPT::new_from(&mut cur, ss, [0xff; 16]).unwrap();
        gpt.header.last_usable_lba = 8191;
        gpt[1] = used_partition(8000, 8191);
        let before = cur.get_ref().clone();
        match gpt.write_into(&mut cur) {
            Err(Error::InvalidPartitionEntryArrayLayout) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        assert_eq!(cur.get_ref(), &before, "the disk was written to");
    }

    #[test]
    fn partition_numbers_are_checked_against_the_entries() {
        // NOTE: `number_of_partition_entries` is a public field: a number below it but past the
        //       entries used to index out of bounds.
        let mut cur = io::Cursor::new(vec![0; 200 * 512]);
        let mut gpt = GPT::new_from(&mut cur, 512, [0xff; 16]).unwrap();
        gpt.header.number_of_partition_entries = 132;
        match gpt.remove(130) {
            Err(Error::InvalidPartitionNumber(130)) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        match gpt.get_partition_byte_range(130) {
            Err(Error::InvalidPartitionNumber(130)) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        assert!(gpt.remove(128).is_ok());
    }

    #[test]
    fn check_layout_rejects_an_invalid_layout() {
        fn check(header: &GPTHeader) {
            match header.check_layout(512) {
                Err(Error::InvalidPartitionEntryArrayLayout) => {}
                x => panic!("unexpected result for {header:?}: {x:?}"),
            }
        }

        let mut cur = io::Cursor::new(vec![0; 100 * 512]);
        let header = GPTHeader::new_from(&mut cur, 512, [0xff; 16]).unwrap();
        assert!(header.check_layout(512).is_ok());

        let mut x = header.clone();
        x.first_usable_lba = x.last_usable_lba + 1;
        check(&x);

        let mut x = header.clone();
        x.partition_entry_lba = 0;
        check(&x);

        let mut x = header.clone();
        x.partition_entry_lba = 1;
        check(&x);

        let mut x = header.clone();
        x.partition_entry_lba = x.backup_lba - 31;
        check(&x);

        let mut x = header.clone();
        x.partition_entry_lba = x.last_usable_lba;
        check(&x);

        let mut x = header.clone();
        x.partition_entry_lba = u64::MAX - 1;
        check(&x);

        let mut x = header.clone();
        x.partition_entry_lba = x.backup_lba + 1;
        check(&x);

        let mut x = header.clone();
        x.last_usable_lba = x.backup_lba;
        x.partition_entry_lba = 2;
        check(&x);

        let mut x = header.clone();
        x.first_usable_lba = x.primary_lba;
        x.partition_entry_lba = 67;
        check(&x);

        // an empty array overlaps nothing, even where its start falls inside the usable sectors
        let mut x = header.clone();
        x.number_of_partition_entries = 0;
        x.partition_entry_lba = 50;
        assert!(x.check_layout(512).is_ok());
    }

    #[test]
    fn get_maximum_partition_size_on_empty_disk() {
        let mut gpt = GPT::find_from(&mut fs::File::open(DISK1).unwrap()).unwrap();
        gpt.align = 1;

        for i in 1..=gpt.header.number_of_partition_entries {
            assert!(gpt.remove(i).is_ok());
        }

        assert_eq!(gpt.get_maximum_partition_size().ok(), Some(33));
    }

    #[test]
    fn get_maximum_partition_size_on_disk_full() {
        let mut gpt = GPT::find_from(&mut fs::File::open(DISK1).unwrap()).unwrap();
        gpt.align = 1;

        for partition in gpt.partitions.iter_mut().skip(1) {
            partition.partition_type_guid = [0; 16];
        }
        gpt.partitions[0].starting_lba = gpt.header.first_usable_lba;
        gpt.partitions[0].ending_lba = gpt.header.last_usable_lba;

        assert!(gpt.get_maximum_partition_size().is_err());
    }

    #[test]
    fn get_maximum_partition_size_on_empty_disk_and_aligned() {
        let mut gpt = GPT::find_from(&mut fs::File::open(DISK1).unwrap()).unwrap();

        for i in 1..=gpt.header.number_of_partition_entries {
            assert!(gpt.remove(i).is_ok());
        }

        gpt.align = 10;
        assert_eq!(gpt.get_maximum_partition_size().ok(), Some(20));
        gpt.align = 6;
        assert_eq!(gpt.get_maximum_partition_size().ok(), Some(30));
    }

    #[test]
    fn find_free_sectors_on_corrupt_bounds() {
        let mut gpt = GPT::find_from(&mut fs::File::open(DISK1).unwrap()).unwrap();
        for i in 1..=gpt.header.number_of_partition_entries {
            assert!(gpt.remove(i).is_ok());
        }
        gpt.align = 4;

        gpt.header.first_usable_lba = 0;
        gpt.header.last_usable_lba = 9;
        assert_eq!(gpt.find_free_sectors(), vec![(0, 10)]);

        gpt.header.first_usable_lba = 1;
        assert_eq!(gpt.find_free_sectors(), vec![(4, 6)]);

        gpt.header.first_usable_lba = u64::MAX - 1;
        gpt.header.last_usable_lba = u64::MAX;
        assert_eq!(gpt.find_free_sectors(), vec![]);

        gpt.align = 1;
        gpt.header.first_usable_lba = 0;
        gpt[1] = GPTPartitionEntry {
            partition_type_guid: [1; 16],
            unique_partition_guid: [1; 16],
            starting_lba: 10,
            ending_lba: u64::MAX,
            attribute_bits: 0,
            partition_name: "".into(),
        };
        assert_eq!(gpt.find_free_sectors(), vec![(0, 10)]);

        gpt.header.first_usable_lba = 34;
        gpt.header.last_usable_lba = 100;
        gpt[1].starting_lba = 50;
        assert_eq!(gpt.find_free_sectors(), vec![(34, 16)]);
        assert_eq!(gpt.find_first_place(1000), None);

        gpt[1].starting_lba = 10;
        gpt[1].ending_lba = 20;
        assert_eq!(gpt.find_free_sectors(), vec![(34, 67)]);

        gpt[1].starting_lba = 40;
        gpt[1].ending_lba = 60;
        gpt[2] = gpt[1];
        gpt[2].starting_lba = 50;
        gpt[2].ending_lba = 70;
        assert_eq!(gpt.find_free_sectors(), vec![(34, 6), (71, 30)]);

        gpt[2].starting_lba = 80;
        gpt[2].ending_lba = 75;
        assert_eq!(gpt.find_free_sectors(), vec![(34, 6), (61, 40)]);

        gpt.header.first_usable_lba = 101;
        assert_eq!(gpt.find_free_sectors(), vec![]);
    }

    #[test]
    fn create_new_gpt() {
        fn test(path: &str, ss: u64) {
            let mut f = fs::File::open(path).unwrap();
            let gpt1 = GPT::read_from(&mut f, ss).unwrap();
            let gpt2 = GPT::new_from(&mut f, ss, [1; 16]).unwrap();
            assert_eq!(gpt2.header.backup_lba, gpt1.header.backup_lba);
            assert_eq!(gpt2.header.last_usable_lba, gpt1.header.last_usable_lba);
            assert_eq!(gpt2.header.first_usable_lba, gpt1.header.first_usable_lba);
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn determine_partition_alignment_no_partition() {
        fn test(ss: u64) {
            let data = vec![0; ss as usize * DEFAULT_ALIGN as usize * 10];
            let mut cur = io::Cursor::new(data);
            let mut gpt = GPT::new_from(&mut cur, ss, [1; 16]).unwrap();
            assert_eq!(gpt.align, DEFAULT_ALIGN);
            gpt.write_into(&mut cur).unwrap();
            let gpt = GPT::read_from(&mut cur, ss).unwrap();
            assert_eq!(gpt.align, DEFAULT_ALIGN);
        }

        test(512);
        test(4096);
    }

    #[test]
    fn determine_partition_alignment() {
        fn test(ss: u64, align: u64) {
            let data = vec![0; ss as usize * align as usize * 21];
            let mut cur = io::Cursor::new(data);
            let mut gpt = GPT::new_from(&mut cur, ss, [1; 16]).unwrap();
            gpt[1] = GPTPartitionEntry {
                attribute_bits: 0,
                ending_lba: 6 * align,
                partition_name: "".into(),
                partition_type_guid: [1; 16],
                // start at least at first_usable_lba in smallest case
                starting_lba: 5 * align,
                unique_partition_guid: [1; 16],
            };
            gpt[2] = GPTPartitionEntry {
                attribute_bits: 0,
                ending_lba: 16 * align,
                partition_name: "".into(),
                partition_type_guid: [1; 16],
                starting_lba: 8 * align,
                unique_partition_guid: [2; 16],
            };
            gpt.write_into(&mut cur).unwrap();
            let gpt = GPT::read_from(&mut cur, ss).unwrap();
            assert_eq!(gpt.align, align);
        }

        test(512, 8); // 4096 bytes
        test(512, 2048); // 1MB
        test(512, 2048 * 4); // 4MB
        test(4096, 8);
        test(4096, 2048);
        test(4096, 2048 * 4);
    }

    #[test]
    fn determine_partition_alignment_full_disk() {
        fn test(ss: u64) {
            let data = vec![0; ss as usize * 100];
            let mut cur = io::Cursor::new(data);
            let mut gpt = GPT::new_from(&mut cur, ss, [1; 16]).unwrap();
            gpt[1] = GPTPartitionEntry {
                attribute_bits: 0,
                ending_lba: gpt.header.last_usable_lba,
                partition_name: "".into(),
                partition_type_guid: [1; 16],
                starting_lba: gpt.header.first_usable_lba,
                unique_partition_guid: [1; 16],
            };
            gpt.write_into(&mut cur).unwrap();
            let gpt = GPT::read_from(&mut cur, ss).unwrap();
            assert_eq!(gpt.align, 1);

            let mut gpt = GPT::new_from(&mut cur, ss, [1; 16]).unwrap();
            gpt[1] = GPTPartitionEntry {
                attribute_bits: 0,
                ending_lba: gpt.header.last_usable_lba,
                partition_name: "".into(),
                partition_type_guid: [1; 16],
                starting_lba: gpt.header.first_usable_lba + 1,
                unique_partition_guid: [1; 16],
            };
            gpt.write_into(&mut cur).unwrap();
            let gpt = GPT::read_from(&mut cur, ss).unwrap();
            assert_eq!(gpt.align, gpt.header.first_usable_lba + 1);
        }

        test(512);
        test(4096);
    }

    fn mbr_sectors(data: &[u8]) -> u32 {
        u32::from_le_bytes(data[458..462].try_into().unwrap())
    }

    #[test]
    fn writing_protective_mbr() {
        fn test(ss: u64) {
            let data = vec![2; ss as usize * 100];
            let mut cur = io::Cursor::new(data);
            let gpt = GPT::new_from(&mut cur, ss, [1; 16]).unwrap();
            gpt.write_protective_mbr_into(&mut cur).unwrap();
            let data = cur.get_ref();

            assert_eq!(data[510], 0x55);
            assert_eq!(data[511], 0xaa);
            assert_eq!(data[446 + 4], 0xee);
            assert!(data[..440].iter().all(|x| *x == 2));
            assert!(data[440..446].iter().all(|x| *x == 0));
            assert!(data[512..ss as usize].iter().all(|x| *x == 0));
            assert!(data[ss as usize..].iter().all(|x| *x == 2));
            assert_eq!(u32::from_le_bytes(data[454..458].try_into().unwrap()), 1);
            assert_eq!(mbr_sectors(data), 99);
        }

        test(512);
        test(4096);
    }

    #[test]
    fn write_protective_mbr_in_whole_sectors() {
        fn test(ss: u64, bootable: bool) {
            let data = vec![2; ss as usize * 100];
            let mut expected = io::Cursor::new(data.clone());
            let gpt = GPT::new_from(&mut expected, ss, [1; 16]).unwrap();
            let mut writer = WholeSectors::new(data, ss);
            if bootable {
                gpt.write_bootable_protective_mbr_into(&mut expected)
                    .unwrap();
                gpt.write_bootable_protective_mbr_into(&mut writer).unwrap();
            } else {
                gpt.write_protective_mbr_into(&mut expected).unwrap();
                gpt.write_protective_mbr_into(&mut writer).unwrap();
            }
            assert_eq!(writer.cur.get_ref(), expected.get_ref());
            assert_eq!(expected.get_ref()[446], if bootable { 0x80 } else { 0x00 });
        }

        test(512, false);
        test(512, true);
        test(4096, false);
        test(4096, true);
    }

    #[test]
    fn protective_mbr_before_or_after_the_gpt() {
        fn test(path: &str, ss: u64) {
            let source = fs::read(path).unwrap();
            let mut gpt = GPT::read_from(&mut io::Cursor::new(&source), ss).unwrap();

            let mut mbr_first = io::Cursor::new(Vec::new());
            gpt.write_protective_mbr_into(&mut mbr_first).unwrap();
            gpt.write_into(&mut mbr_first).unwrap();

            let mut gpt_first = io::Cursor::new(Vec::new());
            gpt.write_into(&mut gpt_first).unwrap();
            gpt.write_protective_mbr_into(&mut gpt_first).unwrap();

            assert_eq!(mbr_first.get_ref(), gpt_first.get_ref());
            let len = gpt_first.get_ref().len() as u64;
            assert_eq!(len, source.len() as u64);
            assert_eq!(u64::from(mbr_sectors(gpt_first.get_ref())), len / ss - 1);
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn protective_mbr_from_a_backup_gpt() {
        fn test(path: &str, ss: u64) {
            let mut data = fs::read(path).unwrap();
            data[ss as usize] = 0;
            let mut cur = io::Cursor::new(data);
            let gpt = GPT::read_from(&mut cur, ss).unwrap();
            assert!(gpt.is_backup());

            gpt.write_protective_mbr_into(&mut cur).unwrap();
            let len = cur.get_ref().len() as u64;
            assert_eq!(u64::from(mbr_sectors(cur.get_ref())), len / ss - 1);
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn protective_mbr_size_is_capped() {
        let mut cur = io::Cursor::new(vec![0; 512 * 100]);
        let mut gpt = GPT::new_from(&mut cur, 512, [1; 16]).unwrap();
        for (backup_lba, expected) in [
            (u64::from(u32::MAX) + 1, u32::MAX),
            (u64::from(u32::MAX), u32::MAX),
            (u64::from(u32::MAX) - 1, u32::MAX - 1),
        ] {
            gpt.header.backup_lba = backup_lba;
            gpt.write_protective_mbr_into(&mut cur).unwrap();
            assert_eq!(mbr_sectors(cur.get_ref()), expected);
        }
    }

    #[test]
    fn write_into_new_file() {
        fn test(path: &str, ss: u64) {
            let source = fs::read(path).unwrap();
            let mut gpt = GPT::read_from(&mut io::Cursor::new(&source), ss).unwrap();

            let mut f = tempfile::tempfile().unwrap();
            gpt.write_into(&mut f).unwrap();
            assert_eq!(f.seek(SeekFrom::End(0)).unwrap(), source.len() as u64);
            assert_eq!(GPT::read_from(&mut f, ss).unwrap(), gpt);

            // the backup copy alone is enough to read the GPT back
            f.seek(SeekFrom::Start(ss)).unwrap();
            f.write_all(&[0]).unwrap();
            let backup = GPT::read_from(&mut f, ss).unwrap();
            assert!(backup.is_backup());
            assert_eq!(backup.partitions, gpt.partitions);
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn read_from_smaller_disk_and_write_to_bigger_disk() {
        fn test(path: &str, ss: u64) {
            let mut f = fs::File::open(path).unwrap();
            let len = f.seek(SeekFrom::End(0)).unwrap();
            let gpt1 = GPT::read_from(&mut f, ss).unwrap();
            let data = vec![0; len as usize * 2];
            let mut cur = io::Cursor::new(data);
            gpt1.clone().write_into(&mut cur).unwrap();
            let gpt2 = GPT::read_from(&mut cur, ss).unwrap();
            assert_eq!(gpt1, gpt2);
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn read_label_with_trailing_garbage_in_names() {
        fn test(path: &str, ss: u64) {
            let mut f = fs::File::open(path).unwrap();
            let gpt = GPT::read_from(&mut f, ss);
            // CRC check passes with trailing garbage within partition names
            assert!(gpt.is_ok());
            // Trailing garbage data are visible using hexdump
            assert_eq!(
                gpt.unwrap()
                    .partitions
                    .get(1)
                    .unwrap()
                    .partition_name
                    .to_string(),
                "Name with garbage"
            );
        }
        test(DISK3, 512);
        test(DISK4, 4096);
    }

    #[test]
    fn names_with_trailing_garbage_survive_a_rewrite() {
        // NOTE: parted and GParted rename a partition without zeroing the old name, so the bytes
        //       after the null terminator keep whatever was there before. The checksum covers
        //       those bytes, so a name that is decoded and encoded back has to keep them, or the
        //       bytes written back are no longer the ones it was computed over. This is what
        //       issue #142 was about.
        fn test(path: &str, ss: u64) {
            let data = fs::read(path).unwrap();
            let mut cur = io::Cursor::new(data.clone());

            let mut gpt = GPT::read_from(&mut cur, ss).unwrap();
            gpt.write_into(&mut cur).unwrap();

            // The first assertion is the one that catches the regression: a re-encoded name would
            // change this array, and the bytes written would then no longer be the bytes the
            // fixture's checksum covers.
            let array_offset = 2 * ss as usize;
            let len = 128 * 128;
            assert_eq!(
                cur.get_ref()[array_offset..array_offset + len],
                data[array_offset..array_offset + len],
                "{path}: the partition entry array changed while being rewritten"
            );

            // The rewritten table also has to read back. This alone would not catch the
            // regression, since `write_into` recomputes both checksums over what it writes, so
            // the table stays self-consistent either way.
            assert!(GPT::read_from(&mut cur, ss).is_ok());
        }

        test(DISK3, 512);
        test(DISK4, 4096);
    }

    #[test]
    fn gpt_read_from_on_image_with_corrupted_partition_entry_array_crc32_in_primary() {
        let mut f = fs::File::open(DISK5).unwrap();
        let gpt = GPT::read_from(&mut f, 512).unwrap();
        // Verify that the backup header was actually used, not the primary.
        // In a backup header, primary_lba points to the backup's own location
        // (last sector) and backup_lba points back to 1 (the primary's location).
        let end = f.seek(SeekFrom::End(0)).unwrap() / 512 - 1;
        assert_eq!(gpt.header.primary_lba, end);
        assert_eq!(gpt.header.backup_lba, 1);
        assert_eq!(
            gpt.header.partition_entry_lba,
            gpt.header.last_usable_lba + 1
        );
    }

    #[test]
    fn header_and_partition_entry_bytes_round_trip() {
        fn test(path: &str, ss: u64) {
            let data = fs::read(path).unwrap();

            let header_bytes: [u8; 92] = data[ss as usize..][..92].try_into().unwrap();
            let header = GPTHeader::from_bytes(&header_bytes).unwrap();
            assert_eq!(header.to_bytes(), header_bytes);

            let mut offset = header.partition_entry_lba as usize * ss as usize;
            for _ in 0..header.number_of_partition_entries {
                let entry_bytes: [u8; 128] = data[offset..][..128].try_into().unwrap();
                let entry = GPTPartitionEntry::from_bytes(&entry_bytes);
                assert_eq!(entry.to_bytes(), entry_bytes);
                offset += 128;
            }
        }

        test(DISK1, 512);
        test(DISK2, 4096);
        test(DISK3, 512);
        test(DISK4, 4096);
    }

    #[test]
    fn partition_name_bytes_round_trip() {
        let name: PartitionName = "A Robot Named Fight!".into();
        assert_eq!(PartitionName::from_bytes(&name.to_bytes()), name);

        // A name that fills the buffer exactly has no null terminator.
        let name: PartitionName = "012345678901234567890123456789012345".into();
        assert_eq!(PartitionName::from_bytes(&name.to_bytes()), name);
    }

    #[test]
    fn partition_name_display_matches_from_utf16_lossy() {
        fn test(raw_buf: [u16; 36]) {
            let zero_pos = raw_buf
                .iter()
                .position(|x| *x == 0)
                .unwrap_or(raw_buf.len());
            let expected = String::from_utf16_lossy(&raw_buf[..zero_pos]);

            let mut bytes = [0; 72];
            for (i, x) in raw_buf.iter().enumerate() {
                bytes[2 * i..2 * i + 2].copy_from_slice(&x.to_le_bytes());
            }

            let name = PartitionName::from_bytes(&bytes);
            assert_eq!(name.to_string(), expected);
            // Debug forwards to the same decoded form, wrapped in quotes and escaped, so that a
            // log line shows the name rather than the 36 code units.
            assert_eq!(format!("{name:?}"), format!("{expected:?}"));
        }

        // An ordinary name.
        let mut raw_buf = [0; 36];
        for (i, x) in "A Robot Named Fight!".encode_utf16().enumerate() {
            raw_buf[i] = x;
        }
        test(raw_buf);

        // A name that fills the buffer, so it has no null terminator.
        test([0x0041; 36]);

        // A name that stops at a null code unit, with text after it.
        let mut raw_buf = [0; 36];
        raw_buf[0] = 0x0041;
        raw_buf[1] = 0x0000;
        raw_buf[2] = 0x0042;
        test(raw_buf);

        // An unpaired high surrogate, which is legal in UTF-16 but not in UTF-8.
        let mut raw_buf = [0; 36];
        raw_buf[0] = 0x0041;
        raw_buf[1] = 0xd800;
        raw_buf[2] = 0x0042;
        test(raw_buf);

        // An unpaired low surrogate.
        let mut raw_buf = [0; 36];
        raw_buf[0] = 0x0041;
        raw_buf[1] = 0xdc00;
        raw_buf[2] = 0x0042;
        test(raw_buf);

        // A valid surrogate pair, which is one character and not two.
        let mut raw_buf = [0; 36];
        raw_buf[0] = 0xd83d;
        raw_buf[1] = 0xde42;
        test(raw_buf);

        // Characters `Debug` has to escape: a quote, a backslash, a newline, and a single quote,
        // which `str` leaves alone.
        let mut raw_buf = [0; 36];
        for (i, x) in "\"\\\n'é".encode_utf16().enumerate() {
            raw_buf[i] = x;
        }
        test(raw_buf);
    }

    #[test]
    fn partition_name_display_and_debug_cover_every_code_unit() {
        // The test above samples the code space; this one walks all of it, so a character that
        // `Display` renders or `Debug` escapes differently from `str` cannot slip through.
        fn unit_to_name(unit: u16) -> (PartitionName, String) {
            let mut bytes = [0; 72];
            bytes[0..2].copy_from_slice(&unit.to_le_bytes());

            let decoded = char::decode_utf16([unit])
                .next()
                .unwrap()
                .unwrap_or(char::REPLACEMENT_CHARACTER);

            (PartitionName::from_bytes(&bytes), decoded.to_string())
        }

        for unit in 0..=u16::MAX {
            // Unit 0 is the null terminator, so it makes an empty name rather than a name
            // holding U+0000.
            if unit == 0 {
                continue;
            }

            let (name, expected) = unit_to_name(unit);
            assert_eq!(name.to_string(), expected, "unit {unit:#06x}");
            assert_eq!(
                format!("{name:?}"),
                format!("{expected:?}"),
                "unit {unit:#06x}"
            );
        }
    }

    #[test]
    fn partition_name_truncates_to_the_buffer_size() {
        let name: PartitionName = "0123456789012345678901234567890123456789".into();
        assert_eq!(name.to_string(), "012345678901234567890123456789012345");
    }

    #[test]
    fn partition_entry_is_copy_and_entry_sized() {
        fn assert_copy<T: Copy>() {}
        assert_copy::<GPTPartitionEntry>();
        assert_copy::<PartitionName>();

        // The entry is exactly the 128 bytes the specification gives it, so a table of entries
        // costs no more in memory than it does on disk.
        assert_eq!(size_of::<GPTPartitionEntry>(), 128);
        assert_eq!(size_of::<PartitionName>(), 72);
    }

    #[test]
    fn read_partitions_rejects_mismatched_entry_count() {
        let mut f = fs::File::open(DISK1).unwrap();
        f.seek(SeekFrom::Start(512)).unwrap();
        let header = GPTHeader::read_from(&mut f).unwrap();
        let mut partitions = header.read_partitions(&mut f, 512).unwrap();
        partitions.pop();
        assert!(matches!(
            header.generate_partition_entry_array_crc32(&partitions),
            Err(Error::InvalidPartitionEntryCount(127, 128))
        ));
    }

    #[test]
    fn read_partitions_in_sectors_of_each_supported_size() {
        // NOTE: some devices refuse partial sector reads, so the padding after the last entry is
        //       read too and must be ignored whenever the entries do not fill their last sector.
        for (ss, count) in [
            (512u64, 128u32), // 4 entries per sector, exact
            (512, 130),       // 4 entries per sector, 2 left over
            (512, 1),         // a single entry, the rest of its sector is padding
            (4096, 128),      // 32 entries per sector, exact
            (4096, 33),       // 32 entries per sector, 1 left over
            (512, 256),       // twice the usual table, 64 reads
            (2048, 130),      // 16 entries per sector, 2 left over
        ] {
            let entry = GPTPartitionEntry {
                attribute_bits: 0,
                ending_lba: 9,
                partition_name: "entry".into(),
                partition_type_guid: [1; 16],
                starting_lba: 2,
                unique_partition_guid: [2; 16],
            };
            let entries: Vec<GPTPartitionEntry> = (0..count).map(|_| entry).collect();

            // NOTE: `new_from` describes 128 entries by default, so the disk has to be large
            //       enough for those before the count is changed to the one under test: the
            //       protective MBR, two headers, two arrays and one usable sector.
            let sectors = 4 + 2 * 16384_u64.div_ceil(ss) as usize;
            let mut header = GPTHeader::new_from(
                &mut io::Cursor::new(vec![0; ss as usize * sectors]),
                ss,
                [3; 16],
            )
            .unwrap();
            header.number_of_partition_entries = count;
            header.partition_entry_lba = 2;
            header.update_partition_entry_array_crc32(&entries).unwrap();
            header.update_crc32_checksum();

            // Lay the entries out the way a disk holds them: the header in sector 1, the array
            // from sector 2, everything padded to whole sectors.
            let array_sectors = (u64::from(count) * 128).div_ceil(ss) as usize;
            let mut disk = vec![0u8; ss as usize * (2 + array_sectors)];
            disk[ss as usize..ss as usize + 92].copy_from_slice(&header.to_bytes());
            for (i, entry) in entries.iter().enumerate() {
                let offset = 2 * ss as usize + i * 128;
                disk[offset..offset + 128].copy_from_slice(&entry.to_bytes());
            }

            let mut cur = WholeSectors::new(disk, ss);
            cur.seek(SeekFrom::Start(ss)).unwrap();
            let mut sector = vec![0; ss as usize];
            cur.read_exact(&mut sector).unwrap();
            let header = GPTHeader::from_bytes(sector[..92].try_into().unwrap()).unwrap();
            let read = header.read_partitions(&mut cur, ss).unwrap();

            assert_eq!(
                read.len(),
                count as usize,
                "sector size {ss}, {count} entries"
            );
            for entry in &read {
                assert_eq!(entry, &entries[0], "sector size {ss}, {count} entries");
            }
        }
    }

    #[test]
    fn size_of_a_partition_covering_every_lba_overflows() {
        let entry = GPTPartitionEntry {
            partition_type_guid: [0xff; 16],
            unique_partition_guid: [0xff; 16],
            starting_lba: 0,
            ending_lba: u64::MAX,
            attribute_bits: 0,
            partition_name: "".into(),
        };

        match entry.size() {
            Err(Error::Overflow) => {}
            x => panic!("unexpected result: {x:?}"),
        }
    }

    #[test]
    fn write_into_rejects_a_partition_ending_at_the_last_u64() {
        let mut data = fs::read(DISK1).unwrap();
        let mut gpt = GPT::read_from(&mut io::Cursor::new(&data), 512).unwrap();
        assert!(gpt[1].is_used());
        gpt[1].ending_lba = u64::MAX;

        let before = data.clone();
        match gpt.write_into(&mut io::Cursor::new(&mut data)) {
            Err(Error::InvalidPartitionBoundaries) => {}
            x => panic!("unexpected result: {x:?}"),
        }
        assert_eq!(data, before, "the disk was written to");
    }

    #[test]
    fn from_bytes_rejects_unsupported_entry_size() {
        fn test(path: &str, ss: u64) {
            let data = fs::read(path).unwrap();
            let bytes: [u8; 92] = data[ss as usize..][..92].try_into().unwrap();
            let header = GPTHeader::from_bytes(&bytes).unwrap();

            // 256-byte entries are valid in the specification but not supported by gptman.
            let mut header = header;
            header.size_of_partition_entry = 256;
            header.update_crc32_checksum();

            match GPTHeader::from_bytes(&header.to_bytes()) {
                Err(Error::InvalidPartitionEntrySize(256)) => {}
                x => panic!("unexpected result: {x:?}"),
            }
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }

    #[test]
    fn from_bytes_rejects_oversized_partition_entry_array() {
        fn test(path: &str, ss: u64) {
            let data = fs::read(path).unwrap();
            let bytes: [u8; 92] = data[ss as usize..][..92].try_into().unwrap();

            // NOTE: 1 048 576 entries of 128 bytes is 128 MiB, well over the limit.
            let mut header = GPTHeader::from_bytes(&bytes).unwrap();
            header.number_of_partition_entries = 1_048_576;
            header.update_crc32_checksum();

            match GPTHeader::from_bytes(&header.to_bytes()) {
                Err(Error::InvalidPartitionEntryArraySize(134_217_728)) => {}
                x => panic!("unexpected result: {x:?}"),
            }
        }

        test(DISK1, 512);
        test(DISK2, 4096);
    }
}

// These tests use no std, so that they run in every feature set that has the `GPT` type.
#[cfg(all(test, feature = "alloc"))]
mod sans_io_test {
    use super::*;

    const DISK1: &[u8] = include_bytes!("../tests/fixtures/disk1.img");
    const DISK2: &[u8] = include_bytes!("../tests/fixtures/disk2.img");

    // The sectors of a disk in memory, with the LBAs that cannot be read.
    struct Disk<'a> {
        data: &'a [u8],
        ss: usize,
        bad: &'a [u64],
    }

    impl Disk<'_> {
        fn sector(&self, lba: u64) -> Option<&[u8]> {
            if self.bad.contains(&lba) {
                return None;
            }
            let start = usize::try_from(lba).ok()?.checked_mul(self.ss)?;
            self.data.get(start..start.checked_add(self.ss)?)
        }

        fn read(&self) -> Result<GPT> {
            let mut reader = GPT::reader(self.ss as u64, self.data.len() as u64)?;
            while let Some(lba) = reader.next_lba() {
                match self.sector(lba) {
                    Some(sector) => reader.feed(sector)?,
                    None => reader.fail()?,
                }
            }
            reader.finish()
        }

        fn probe(&self) -> Result<GPTProbe> {
            let mut reader = GPT::probe_reader(self.ss as u64, self.data.len() as u64)?;
            while let Some(lba) = reader.next_lba() {
                match self.sector(lba) {
                    Some(sector) => reader.feed(sector)?,
                    None => reader.fail()?,
                }
            }
            reader.finish()
        }
    }

    fn disk(data: &[u8], ss: usize) -> Disk<'_> {
        Disk { data, ss, bad: &[] }
    }

    fn write(gpt: &mut GPT, data: &mut [u8]) -> Vec<Step> {
        let ss = gpt.sector_size as usize;
        let steps: Vec<Step> = gpt.write_steps().unwrap().collect();
        for step in &steps {
            if let Step::Write(chunk) = step {
                let start = chunk.lba as usize * ss;
                data[start..start + chunk.data.len()].copy_from_slice(&chunk.data);
            }
        }
        steps
    }

    fn used(gpt: &mut GPT, i: u32, starting_lba: u64, ending_lba: u64) {
        gpt[i] = GPTPartitionEntry {
            partition_type_guid: [0xef; 16],
            unique_partition_guid: [i as u8; 16],
            starting_lba,
            ending_lba,
            attribute_bits: 0,
            partition_name: "part".into(),
        };
    }

    #[test]
    fn read_the_fixtures() {
        for (data, ss) in [(DISK1, 512), (DISK2, 4096)] {
            let gpt = disk(data, ss).read().unwrap();
            assert!(gpt.is_primary());
            assert_eq!(gpt.sector_size, ss as u64);
            assert!(gpt.iter().any(|(_, x)| x.is_used()));
        }
    }

    #[test]
    fn read_partitions_that_all_start_at_lba_0() {
        let ss = 512;
        let mut data = vec![0; 200 * ss];
        let mut gpt = GPT::new(ss as u64, data.len() as u64, [0xab; 16]).unwrap();
        let first = gpt.header.first_usable_lba;
        used(&mut gpt, 1, first, first + 9);
        write(&mut gpt, &mut data);

        // NOTE: `write_steps` refuses a partition before the first usable LBA, so both copies
        //       are patched on the disk with checksums that match.
        let last_lba = data.len() / ss - 1;
        for lba in [1, last_lba] {
            let at = lba * ss;
            let mut header = GPTHeader::from_bytes(data[at..at + 92].try_into().unwrap()).unwrap();
            let array = header.partition_entry_lba as usize * ss;
            let mut partitions: Vec<_> = data[array..]
                .chunks_exact(128)
                .take(header.number_of_partition_entries as usize)
                .map(|x| GPTPartitionEntry::from_bytes(x.try_into().unwrap()))
                .collect();
            partitions[0].starting_lba = 0;
            data[array..array + 128].copy_from_slice(&partitions[0].to_bytes());
            header
                .update_partition_entry_array_crc32(&partitions)
                .unwrap();
            header.update_crc32_checksum();
            data[at..at + 92].copy_from_slice(&header.to_bytes());
        }

        let read = disk(&data, ss).read().unwrap();
        assert!(read.is_primary());
        assert_eq!(read[1].starting_lba, 0);
        assert_eq!(read.align, 1);
    }

    #[test]
    fn write_then_read_back() {
        for ss in [512, 4096] {
            let mut data = vec![0; 200 * ss];
            let mut gpt = GPT::new(ss as u64, data.len() as u64, [0xab; 16]).unwrap();
            gpt.align = 1;
            let (first, last) = (gpt.header.first_usable_lba, gpt.header.last_usable_lba);
            used(&mut gpt, 1, first, first + 9);
            used(&mut gpt, 128, last, last);
            write(&mut gpt, &mut data);

            let read = disk(&data, ss).read().unwrap();
            assert_eq!(read.header, gpt.header);
            assert_eq!(read.partitions, gpt.partitions);
        }
    }

    #[test]
    fn write_steps_write_the_other_copy_first_with_a_barrier_after_each_copy() {
        for ss in [512, 4096] {
            let mut data = vec![0; 200 * ss];
            let mut gpt = GPT::new(ss as u64, data.len() as u64, [0xab; 16]).unwrap();
            let steps = write(&mut gpt, &mut data);
            let lbas: Vec<Option<u64>> = steps
                .iter()
                .map(|x| match x {
                    Step::Write(chunk) => {
                        assert_eq!(chunk.data.len() % ss, 0);
                        Some(chunk.lba)
                    }
                    Step::Barrier => None,
                })
                .collect();
            let h = &gpt.header;
            assert_eq!(
                lbas,
                [
                    Some(h.last_usable_lba + 1),
                    Some(h.backup_lba),
                    None,
                    Some(2),
                    Some(1),
                    None
                ]
            );

            // a GPT read from its backup copy writes the primary copy first
            data[ss..2 * ss].fill(0);
            let mut backup = disk(&data, ss).read().unwrap();
            assert!(backup.is_backup());
            let steps = write(&mut backup, &mut data);
            assert_eq!(
                steps[1],
                Step::Write(Chunk {
                    lba: 1,
                    data: data[ss..2 * ss].to_vec()
                })
            );
            assert!(disk(&data, ss).read().unwrap().is_primary());
        }
    }

    #[test]
    fn write_steps_validate_both_copies_before_yielding_anything() {
        let mut gpt = GPT::new(512, 200 * 512, [0xab; 16]).unwrap();
        used(&mut gpt, 1, 40, 50);
        used(&mut gpt, 2, 45, 60);
        assert!(matches!(
            gpt.write_steps(),
            Err(Error::InvalidPartitionBoundaries)
        ));

        let mut gpt = GPT::new(512, 200 * 512, [0xab; 16]).unwrap();
        used(&mut gpt, 1, 40, 50);
        used(&mut gpt, 2, 60, 70);
        gpt[2].unique_partition_guid = gpt[1].unique_partition_guid;
        assert!(matches!(
            gpt.write_steps(),
            Err(Error::ConflictPartitionGUID)
        ));

        let mut gpt = GPT::new(512, 200 * 512, [0xab; 16]).unwrap();
        gpt.header.number_of_partition_entries = 1024;
        assert!(matches!(
            gpt.write_steps(),
            Err(Error::InvalidPartitionEntryCount(128, 1024))
                | Err(Error::InvalidPartitionEntryArrayLayout)
        ));
    }

    #[test]
    fn an_unreadable_primary_falls_back_to_the_backup() {
        for (data, ss) in [(DISK1, 512), (DISK2, 4096)] {
            let expected = disk(data, ss).read().unwrap();
            let last_lba = (data.len() / ss) as u64 - 1;

            // the header, then the first and the last sector of the array
            for bad in [1, 2, expected.header.first_usable_lba - 1] {
                let gpt = Disk {
                    data,
                    ss,
                    bad: &[bad],
                }
                .read()
                .unwrap();
                assert!(gpt.is_backup(), "LBA {bad}");
                assert_eq!(gpt.partitions, expected.partitions);
            }

            assert!(matches!(
                Disk {
                    data,
                    ss,
                    bad: &[1, last_lba]
                }
                .read(),
                Err(Error::Unreadable(1))
            ));
        }
    }

    #[test]
    fn finish_returns_the_more_descriptive_error() {
        let ss = 512;
        let mut data = DISK1.to_vec();
        let last_lba = (data.len() / ss) as u64 - 1;
        data[ss + 16] ^= 0xff;

        // a damaged primary over an unreadable backup
        assert!(matches!(
            Disk {
                data: &data,
                ss,
                bad: &[last_lba]
            }
            .read(),
            Err(Error::InvalidChecksum(..))
        ));

        // an unreadable primary over an absent backup
        let end = data.len();
        data[end - ss..].fill(0);
        assert!(matches!(
            Disk {
                data: &data,
                ss,
                bad: &[1]
            }
            .read(),
            Err(Error::Unreadable(1))
        ));

        // a disk shorter than a sector holds no GPT
        assert!(matches!(
            Disk {
                data: &[0; 100],
                ss,
                bad: &[]
            }
            .read(),
            Err(Error::InvalidSignature)
        ));
    }

    #[test]
    fn a_disk_shorter_than_two_sectors_is_never_asked_for_lba_1() {
        let ss = 512;
        assert_eq!(GPT::reader(ss, 100).unwrap().next_lba(), None);
        assert_eq!(GPT::probe_reader(ss, 100).unwrap().next_lba(), None);

        let mut reader = GPT::reader(ss, ss).unwrap();
        assert_eq!(reader.next_lba(), Some(0));
        reader.feed(&[0; 512]).unwrap();
        assert_eq!(reader.next_lba(), None);
        assert!(matches!(reader.finish(), Err(Error::InvalidSignature)));

        let probe = disk(&[0; 512], ss as usize).probe().unwrap();
        assert!(matches!(probe.primary, Err(Error::InvalidSignature)));
        assert!(matches!(probe.backup, Err(Error::InvalidSignature)));
    }

    #[test]
    fn the_reader_refuses_calls_out_of_sequence() {
        let ss = 512;
        let mut reader = GPT::reader(ss as u64, DISK1.len() as u64).unwrap();
        assert_eq!(reader.next_lba(), Some(1));

        assert!(matches!(
            reader.feed(&DISK1[..100]),
            Err(Error::InvalidBufferLength(100, 512))
        ));
        assert_eq!(reader.next_lba(), Some(1));

        let mut reader = GPT::reader(ss as u64, DISK1.len() as u64).unwrap();
        reader.feed(&DISK1[ss..2 * ss]).unwrap();
        let mut early = GPT::reader(ss as u64, DISK1.len() as u64).unwrap();
        early.feed(&DISK1[ss..2 * ss]).unwrap();
        assert!(matches!(early.finish(), Err(Error::OutOfSequence)));

        while let Some(lba) = reader.next_lba() {
            let start = lba as usize * ss;
            reader.feed(&DISK1[start..start + ss]).unwrap();
        }
        assert!(matches!(
            reader.feed(&DISK1[..ss]),
            Err(Error::OutOfSequence)
        ));
        assert!(matches!(reader.fail(), Err(Error::OutOfSequence)));
        assert!(reader.finish().is_ok());

        assert!(matches!(
            GPT::reader(0, 1024),
            Err(Error::InvalidSectorSize(0))
        ));
    }

    #[test]
    fn probe_reader_reports_each_copy() {
        for (data, ss) in [(DISK1, 512), (DISK2, 4096)] {
            let probe = disk(data, ss).probe().unwrap();
            assert!(probe.primary.unwrap().is_primary());
            assert!(probe.backup.unwrap().is_backup());

            let probe = Disk {
                data,
                ss,
                bad: &[1],
            }
            .probe()
            .unwrap();
            assert!(matches!(probe.primary, Err(Error::Unreadable(1))));
            assert!(probe.backup.is_ok());

            // a disk that has grown: the backup is found at the LBA the primary header gives
            let mut grown = data.to_vec();
            grown.resize(data.len() + 64 * ss, 0);
            let probe = disk(&grown, ss).probe().unwrap();
            let backup = probe.backup.unwrap();
            assert_eq!(backup.header.primary_lba, (data.len() / ss) as u64 - 1);
        }
    }

    #[test]
    fn patch_protective_mbr_keeps_the_boot_code() {
        for ss in [512, 4096] {
            let gpt = GPT::new(ss as u64, 200 * ss as u64, [0xab; 16]).unwrap();
            let mut sector = vec![0x42; ss];
            gpt.patch_protective_mbr(&mut sector).unwrap();
            assert!(sector[..440].iter().all(|x| *x == 0x42));
            assert!(sector[440..446].iter().all(|x| *x == 0));
            assert_eq!(sector[446], 0x00);
            assert_eq!(sector[450], 0xee);
            assert_eq!(sector[458..462], 199u32.to_le_bytes());
            assert_eq!(sector[510..512], [0x55, 0xaa]);
            assert!(sector[512..].iter().all(|x| *x == 0));

            gpt.patch_bootable_protective_mbr(&mut sector).unwrap();
            assert_eq!(sector[446], 0x80);

            assert!(matches!(
                gpt.patch_protective_mbr(&mut sector[..ss - 1]),
                Err(Error::InvalidBufferLength(len, _)) if len == ss - 1
            ));
        }
    }

    #[test]
    fn new_rejects_a_disk_too_small_for_a_gpt() {
        assert!(matches!(
            GPT::new(512, 10 * 512, [0; 16]),
            Err(Error::DiskTooSmall)
        ));
        assert!(matches!(
            GPT::new(1000, 200 * 1000, [0; 16]),
            Err(Error::InvalidSectorSize(1000))
        ));
    }
}

#[cfg(all(doctest, feature = "std"))]
mod test_readme {
    // for Rust < 1.54
    // https://blog.guillaume-gomez.fr/articles/2021-08-03+Improvements+for+%23%5Bdoc%5D+attributes+in+Rust
    macro_rules! check_doc {
        ($x:expr) => {
            #[doc = $x]
            extern "C" {}
        };
    }
    check_doc!(include_str!("../README.md"));
}
