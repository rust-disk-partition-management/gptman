//! Reads and writes a GPT on a FreeBSD disk device, which refuses any read or write that is not
//! whole sectors on a sector boundary. The `freebsd` job of `.github/workflows/rust.yml` creates
//! the device and runs these tests.
#![cfg(target_os = "freebsd")]

use gptman::GPT;
use std::env;
use std::fs::{File, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};

fn device() -> (File, u64) {
    // NOTE: a missing variable fails the test instead of skipping it, so that a broken job
    //       cannot pass without testing anything.
    let path = env::var("GPTMAN_TEST_DEVICE").expect("GPTMAN_TEST_DEVICE must name a device");
    let sector_size = env::var("GPTMAN_TEST_SECTOR_SIZE")
        .expect("GPTMAN_TEST_SECTOR_SIZE must be the sector size of the device")
        .parse()
        .unwrap();
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap();
    (file, sector_size)
}

#[test]
#[ignore = "needs a FreeBSD disk device with a GPT on it, see .github/workflows/rust.yml"]
fn read_and_write_a_gpt_on_a_device() {
    let (mut f, ss) = device();

    // The disk size comes from the end of the device, which has an `st_size` of 0.
    let len = f.seek(SeekFrom::End(0)).unwrap();
    assert_ne!(
        len, 0,
        "seeking to the end of the device did not give its size"
    );

    let mut gpt = GPT::find_from(&mut f).unwrap();
    assert_eq!(gpt.sector_size, ss);
    assert!(gpt.is_primary());
    assert!(!gpt[1].is_unused());

    let mut header = gpt.header.clone();
    header.update_from(&mut f, ss).unwrap();
    assert_eq!(header.backup_lba, gpt.header.backup_lba);
    // gpart rounds the end of the usable area down to 4 KiB, gptman does not
    let array_sectors = (128 * 128_u64).div_ceil(ss);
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

    // Restore both copies, so that gpart can check them after this test.
    gpt.write_into_file(&mut f).unwrap();
    assert_eq!(GPT::read_from(&mut f, ss).unwrap(), gpt);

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
