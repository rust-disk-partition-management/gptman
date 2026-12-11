//! Re-reads the partition table of a Linux block device while udev, or a stand-in for it, opens
//! its partitions. The `linux-device` job of `.github/workflows/rust.yml` attaches a loop device
//! with `losetup -P` and runs these tests as root, one at a time since they share the device.
#![cfg(all(target_os = "linux", feature = "nix"))]

use gptman::linux::{get_sector_size, reread_partition_table, BlockError};
use gptman::{GPTPartitionEntry, GPT};
use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg};
use std::env;
use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};

const MIB: u64 = 1 << 20;

fn device() -> (String, u64) {
    // NOTE: a missing variable fails the test instead of skipping it, so that a broken job
    //       cannot pass without testing anything.
    let path = env::var("GPTMAN_TEST_DEVICE").expect("GPTMAN_TEST_DEVICE must name a device");
    let sector_size = env::var("GPTMAN_TEST_SECTOR_SIZE")
        .expect("GPTMAN_TEST_SECTOR_SIZE must be the sector size of the device")
        .parse()
        .unwrap();
    (path, sector_size)
}

fn open(path: &str) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap()
}

fn partition_name(disk: &str, n: u32) -> String {
    let name = Path::new(disk).file_name().unwrap().to_str().unwrap();
    if name.ends_with(|c: char| c.is_ascii_digit()) {
        format!("{name}p{n}")
    } else {
        format!("{name}{n}")
    }
}

/// Writes a new GPT whose partitions have the given start and size in MiB.
fn write_layout(f: &mut File, ss: u64, layout: &[(u64, u64)]) -> GPT {
    let mut gpt = GPT::new_from(f, ss, [0xaa; 16]).unwrap();
    for (i, &(start, size)) in layout.iter().enumerate() {
        let i = u32::try_from(i).unwrap();
        gpt[i + 1] = GPTPartitionEntry {
            // Linux filesystem data
            partition_type_guid: [
                0xaf, 0x3d, 0xc6, 0x0f, 0x83, 0x84, 0x72, 0x47, 0x8e, 0x79, 0x3d, 0x69, 0xd8, 0x47,
                0x7d, 0xe4,
            ],
            unique_partition_guid: [u8::try_from(i).unwrap() + 1; 16],
            starting_lba: start * MIB / ss,
            ending_lba: (start + size) * MIB / ss - 1,
            attribute_bits: 0,
            partition_name: "gptman".into(),
        };
    }
    gpt.write_into_file(f).unwrap();
    gpt.write_protective_mbr_into(f).unwrap();
    f.sync_data().unwrap();
    gpt
}

fn sysfs_u64(path: &Path) -> u64 {
    fs::read_to_string(path).unwrap().trim().parse().unwrap()
}

/// Checks that the kernel sees the partitions of `gpt`, and no other.
fn assert_kernel_sees(disk: &str, gpt: &GPT) {
    for (n, p) in gpt.iter() {
        let dir = Path::new("/sys/class/block").join(partition_name(disk, n));
        if p.is_unused() {
            assert!(!dir.exists(), "{} should not exist", dir.display());
        } else {
            // sysfs counts in 512-byte units whatever the sector size
            assert_eq!(
                sysfs_u64(&dir.join("start")),
                p.starting_lba * gpt.sector_size / 512,
                "start of partition {n}"
            );
            assert_eq!(
                sysfs_u64(&dir.join("size")),
                p.size().unwrap() * gpt.sector_size / 512,
                "size of partition {n}"
            );
        }
    }
}

#[test]
#[ignore = "needs a Linux loop device and root, see .github/workflows/rust.yml"]
fn get_the_sector_size_of_a_device() {
    let (path, ss) = device();
    assert_eq!(get_sector_size(&mut open(&path)).unwrap(), ss);
}

#[test]
#[ignore = "needs a Linux loop device and root, see .github/workflows/rust.yml"]
fn reread_waits_for_udev_to_close_the_partitions() {
    let (path, ss) = device();
    let mut f = open(&path);
    write_layout(&mut f, ss, &[(1, 8)]);
    reread_partition_table(&mut f).unwrap();

    // Does what udev does when it probes a partition: take a shared lock on the whole disk, then
    // open the partition. It holds the partition longer than the retries on EBUSY last, so only
    // waiting for the lock lets the reread succeed.
    let disk = path.clone();
    let (ready, opened) = mpsc::channel();
    let udev = thread::spawn(move || {
        let lock = Flock::lock(File::open(&disk).unwrap(), FlockArg::LockShared).unwrap();
        let partition = Path::new("/dev").join(partition_name(&disk, 1));
        let deadline = Instant::now() + Duration::from_secs(10);
        let part = loop {
            match File::open(&partition) {
                Ok(part) => break part,
                Err(_) if Instant::now() < deadline => thread::sleep(Duration::from_millis(10)),
                Err(err) => panic!("cannot open {}: {err}", partition.display()),
            }
        };
        ready.send(()).unwrap();
        thread::sleep(Duration::from_secs(2));
        drop(part);
        drop(lock);
    });
    opened.recv().unwrap();

    let gpt = write_layout(&mut f, ss, &[(1, 4), (8, 4)]);
    reread_partition_table(&mut f).unwrap();
    udev.join().unwrap();
    assert_kernel_sees(&path, &gpt);
}

#[test]
#[ignore = "needs a Linux loop device and root, see .github/workflows/rust.yml"]
fn reread_after_each_write_while_udev_probes_the_disk() {
    let (path, ss) = device();
    for i in 0..50 {
        let layout: Vec<(u64, u64)> = (0..i % 4 + 1)
            .map(|k| (1 + k * 12 + i % 3, 4 + (i + k) % 5))
            .collect();
        // Opening the disk again each time, like a program run in a loop, lets udev react to
        // the close of the previous one.
        let mut f = open(&path);
        let gpt = write_layout(&mut f, ss, &layout);
        reread_partition_table(&mut f).unwrap_or_else(|err| panic!("reread {i} failed: {err}"));
        assert_kernel_sees(&path, &gpt);
    }
}

#[test]
#[ignore = "needs a Linux loop device and root, see .github/workflows/rust.yml"]
fn reread_gives_up_when_the_disk_stays_locked() {
    let (path, ss) = device();
    let mut f = open(&path);
    write_layout(&mut f, ss, &[(1, 8)]);

    // Holds a shared lock through another file for longer than the 10 seconds that
    // reread_partition_table waits for it.
    let disk = path.clone();
    let (ready, locked) = mpsc::channel();
    let holder = thread::spawn(move || {
        let lock = Flock::lock(File::open(&disk).unwrap(), FlockArg::LockShared).unwrap();
        ready.send(()).unwrap();
        thread::sleep(Duration::from_secs(12));
        drop(lock);
    });
    locked.recv().unwrap();

    let start = Instant::now();
    match reread_partition_table(&mut f) {
        Err(BlockError::RereadTable(err)) if err.kind() == io::ErrorKind::WouldBlock => {}
        other => panic!("the reread should have given up on the lock, got {other:?}"),
    }
    assert!(start.elapsed() >= Duration::from_secs(10));
    holder.join().unwrap();
}

#[test]
#[ignore = "needs a Linux loop device and root, see .github/workflows/rust.yml"]
fn reread_under_a_lock_the_caller_holds() {
    let (path, ss) = device();
    let mut f = open(&path);
    let lock = Flock::lock(f.try_clone().unwrap(), FlockArg::LockExclusive).unwrap();
    let gpt = write_layout(&mut f, ss, &[(2, 4), (10, 6)]);
    let start = Instant::now();
    reread_partition_table(&mut f).unwrap();
    assert!(start.elapsed() < Duration::from_secs(2));
    assert_eq!(other_can_lock(&path), (false, false));
    drop(lock);
    assert_kernel_sees(&path, &gpt);
}

#[test]
#[ignore = "needs a Linux loop device and root, see .github/workflows/rust.yml"]
fn reread_under_a_shared_lock_the_caller_holds() {
    let (path, ss) = device();
    let mut f = open(&path);
    let lock = Flock::lock(f.try_clone().unwrap(), FlockArg::LockShared).unwrap();
    write_layout(&mut f, ss, &[(3, 5)]);
    match reread_partition_table(&mut f) {
        Err(BlockError::RereadTable(err)) if err.kind() == io::ErrorKind::InvalidInput => {}
        other => panic!("the reread should have refused the shared lock, got {other:?}"),
    }
    assert_eq!(other_can_lock(&path), (true, false));
    drop(lock);
}

#[test]
#[ignore = "needs a Linux loop device and root, see .github/workflows/rust.yml"]
fn reread_releases_the_lock_it_took() {
    let (path, ss) = device();
    let mut f = open(&path);
    let gpt = write_layout(&mut f, ss, &[(4, 2)]);
    reread_partition_table(&mut f).unwrap();
    assert_kernel_sees(&path, &gpt);
    // udev may still be probing the new partition with a shared lock.
    let deadline = Instant::now() + Duration::from_secs(5);
    while other_can_lock(&path) != (true, true) {
        assert!(
            Instant::now() < deadline,
            "the disk stayed locked after the reread"
        );
        thread::sleep(Duration::from_millis(50));
    }
}

/// Returns whether another file of the device can take a shared lock and an exclusive one.
fn other_can_lock(path: &str) -> (bool, bool) {
    let can = |arg| match Flock::lock(File::open(path).unwrap(), arg) {
        Ok(_) => true,
        Err((_, Errno::EWOULDBLOCK)) => false,
        Err((_, errno)) => panic!("flock failed: {errno}"),
    };
    (
        can(FlockArg::LockSharedNonblock),
        can(FlockArg::LockExclusiveNonblock),
    )
}
