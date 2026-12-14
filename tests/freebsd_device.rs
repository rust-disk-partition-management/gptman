//! Reads and writes a GPT on FreeBSD disk devices, which refuse any read or write that is not
//! whole sectors on a sector boundary. The `freebsd` job of `.github/workflows/rust.yml` creates
//! the devices and runs these tests.
#![cfg(all(target_os = "freebsd", feature = "nix"))]

use gptman::freebsd::get_sector_size;
use gptman::{Error, GPTHeader, GPTPartitionEntry, GPT};
use nix::errno::Errno;
use std::env;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};

const MIB: u64 = 1 << 20;

fn device(var: &str) -> (File, u64) {
    // NOTE: a missing variable fails the test instead of skipping it, so that a broken job
    //       cannot pass without testing anything.
    let path = env::var(var).unwrap_or_else(|_| panic!("{var} must name a device"));
    let mut file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    let sector_size = get_sector_size(&mut file).unwrap();
    (file, sector_size)
}

#[test]
#[ignore = "needs a FreeBSD disk device with a GPT on it, see .github/workflows/rust.yml"]
fn read_and_write_a_gpt_on_a_device() {
    let (mut f, ss) = device("GPTMAN_TEST_DEVICE");

    // Everything below only proves that gptman reads and writes whole sectors if the device
    // refuses the rest.
    f.seek(SeekFrom::Start(ss)).unwrap();
    let err = f.read_exact(&mut [0; 92]).unwrap_err();
    assert_eq!(err.raw_os_error(), Some(Errno::EINVAL as i32));
    f.seek(SeekFrom::Start(ss)).unwrap();
    assert!(matches!(GPTHeader::read_from(&mut f), Err(Error::Io(_))));

    // The disk size comes from the end of the device, which has an `st_size` of 0.
    let len = f.seek(SeekFrom::End(0)).unwrap();
    assert_ne!(
        len, 0,
        "seeking to the end of the device did not give its size"
    );

    // gpart wrote the GPT for the sector size of the device, and find_from finds it by trying
    // each sector size in turn, so this checks get_sector_size against gpart.
    let mut gpt = GPT::find_from(&mut f).unwrap();
    assert_eq!(gpt.sector_size, ss);
    assert!(gpt.is_primary());
    assert!(!gpt[1].is_unused());

    let mut header = gpt.header.clone();
    header.update_from(&mut f, ss).unwrap();
    assert_eq!(header.backup_lba, gpt.header.backup_lba);
    // gpart rounds the end of the usable area down to 4 KiB, gptman does not
    // NOTE: exact: find_from only finds 512 or 4096, and both divide the 16 KiB array.
    let array_sectors = 128 * 128 / ss;
    assert_eq!(
        header.last_usable_lba,
        header.backup_lba - array_sectors - 1
    );
    assert!(gpt.header.last_usable_lba <= header.last_usable_lba);

    gpt.write_into_file(&mut f).unwrap();
    assert_eq!(GPT::read_from(&mut f, ss).unwrap(), gpt);

    f.seek(SeekFrom::Start(ss)).unwrap();
    f.write_all(&vec![0; ss as usize]).unwrap();
    f.sync_data().unwrap();
    let backup = GPT::read_from(&mut f, ss).unwrap();
    assert!(backup.is_backup());
    assert_eq!(backup[1], gpt[1]);
    let probe = GPT::probe(&mut f, ss).unwrap();
    assert!(probe.primary.is_err());
    assert!(probe.backup.unwrap().is_backup());

    // Restore both copies with a second partition, so that gpart can check after this test that
    // GEOM picked up the table gptman wrote: the job looks for this exact start and size.
    gpt[2] = GPTPartitionEntry {
        unique_partition_guid: [0x42; 16],
        starting_lba: 32 * 1024 * 1024 / ss,
        ending_lba: 40 * 1024 * 1024 / ss - 1,
        ..gpt[1]
    };
    // 130 entries fill 32.5 sectors of 512 bytes and 4.0625 of 4096, so the last sector of each
    // array is only partly made of entries and is still read and written whole. The job checks
    // that gpart sees 130 entries.
    gpt.resize_partition_entry_array(130).unwrap();
    gpt.write_into_file(&mut f).unwrap();
    // The alignment is derived from the partitions when a GPT is read, so the copy read back is
    // compared partition by partition: the in-memory alignment keeps the value of one partition.
    let read = GPT::read_from(&mut f, ss).unwrap();
    assert_eq!(read.header, gpt.header);
    assert_eq!(
        read.iter().collect::<Vec<_>>(),
        gpt.iter().collect::<Vec<_>>()
    );

    gpt.write_protective_mbr_into(&mut f).unwrap();
    f.sync_data().unwrap();
    let mut mbr = vec![0; ss as usize];
    f.seek(SeekFrom::Start(0)).unwrap();
    f.read_exact(&mut mbr).unwrap();
    assert_eq!(mbr[450], 0xee);
    assert_eq!(mbr[510..512], [0x55, 0xaa]);
    assert_eq!(u32::from_le_bytes(mbr[454..458].try_into().unwrap()), 1);
    assert_eq!(
        u32::from_le_bytes(mbr[458..462].try_into().unwrap()),
        u32::try_from(len / ss - 1).unwrap_or(u32::MAX)
    );
}

#[test]
#[ignore = "needs a blank FreeBSD disk device, see .github/workflows/rust.yml"]
fn create_a_gpt_on_a_blank_device() {
    let (mut f, ss) = device("GPTMAN_TEST_BLANK_DEVICE");

    let mut gpt = GPT::new_from(&mut f, ss, [0xaa; 16]).unwrap();
    // The job looks for this exact start and size with gpart.
    gpt[1] = GPTPartitionEntry {
        // freebsd-ufs
        partition_type_guid: [
            0xb6, 0x7c, 0x6e, 0x51, 0xcf, 0x6e, 0xd6, 0x11, 0x8f, 0xf8, 0x00, 0x02, 0x2d, 0x09,
            0x71, 0x2b,
        ],
        unique_partition_guid: [0x42; 16],
        starting_lba: MIB / ss,
        ending_lba: 9 * MIB / ss - 1,
        attribute_bits: 0,
        partition_name: "gptman".into(),
    };
    gpt.write_into_file(&mut f).unwrap();
    // GEOM does not recognize a GPT without a protective MBR.
    gpt.write_protective_mbr_into(&mut f).unwrap();
    f.sync_data().unwrap();

    let read = GPT::read_from(&mut f, ss).unwrap();
    assert!(read.is_primary());
    assert_eq!(read.header, gpt.header);
    assert_eq!(
        read.iter().collect::<Vec<_>>(),
        gpt.iter().collect::<Vec<_>>()
    );
}
