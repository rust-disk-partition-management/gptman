use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg, Flockable};
use std::fs;
use std::io;
use std::mem;
use std::os::unix::fs::FileTypeExt;
use std::os::unix::io::{AsRawFd, RawFd};
use std::thread;
use std::time::{Duration, Instant};

mod ioctl {
    use nix::{ioctl_none, ioctl_read_bad, request_code_none};

    ioctl_read_bad!(
        blksszget,
        request_code_none!(0x12, 104),
        ::std::os::raw::c_int
    );
    ioctl_none!(blkrrpart, 0x12, 95);
}

const REREAD_ATTEMPTS: u32 = 10;
const REREAD_FIRST_DELAY: Duration = Duration::from_millis(10);
const REREAD_MAX_DELAY: Duration = Duration::from_millis(200);
const LOCK_TIMEOUT: Duration = Duration::from_secs(10);
const LOCK_POLL_DELAY: Duration = Duration::from_millis(20);

/// An error that can happen while doing an ioctl call with a block device
#[derive(Debug)]
pub enum BlockError {
    /// An error that occurs when the metadata of the input file couldn't be retrieved
    Metadata(io::Error),
    /// An error that occurs when the partition table could not be reloaded by the OS
    RereadTable(io::Error),
    /// An error that occurs when the sector size could not be retrieved from the OS
    GetSectorSize(io::Error),
    /// An error that occurs when an invalid return code has been received from an ioctl call
    InvalidReturnValue(i32),
    /// An error that occurs when the file provided is not a block device
    NotBlock,
}

impl core::fmt::Display for BlockError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            BlockError::Metadata(_) => f.write_str("failed to get metadata of device fd"),
            BlockError::RereadTable(err) => {
                write!(f, "failed to reload partition table of device: {err}")
            }
            BlockError::GetSectorSize(err) => {
                write!(f, "failed to get the sector size of device: {err}")
            }
            BlockError::InvalidReturnValue(value) => {
                write!(f, "invalid return value of ioctl ({value} != 0)")
            }
            BlockError::NotBlock => f.write_str("not a block device"),
        }
    }
}

impl core::error::Error for BlockError {
    fn source(&self) -> Option<&(dyn core::error::Error + 'static)> {
        match self {
            BlockError::Metadata(err)
            | BlockError::RereadTable(err)
            | BlockError::GetSectorSize(err) => Some(err),
            _ => None,
        }
    }
}

impl From<io::Error> for BlockError {
    fn from(err: io::Error) -> BlockError {
        BlockError::Metadata(err)
    }
}

fn check_block_device(file: &fs::File) -> Result<(), BlockError> {
    let metadata = file.metadata().map_err(BlockError::Metadata)?;
    if metadata.file_type().is_block_device() {
        Ok(())
    } else {
        Err(BlockError::NotBlock)
    }
}

/// Makes an ioctl call to make the OS reread the partition table of a block device
///
/// The kernel refuses to reread the partition table while a partition of the disk is open, and
/// systemd-udevd opens the partitions to probe them after every change of the disk. Like sfdisk,
/// this function waits for udev by taking an exclusive `flock` on the device, which udev holds
/// shared while it works on the disk (see
/// [systemd's block device locking](https://systemd.io/BLOCK_DEVICE_LOCKING/)). It then retries
/// for about a second while the kernel answers `EBUSY`, so a partition that stays open, for
/// example a mounted one, still fails with [`BlockError::RereadTable`].
///
/// The lock is waited for at most 10 seconds, after which the function fails with
/// [`BlockError::RereadTable`] holding an [`io::ErrorKind::WouldBlock`] error. udev only holds it
/// for the few milliseconds of a probe, so this only happens when something else keeps the disk
/// locked, such as the caller itself through another [`fs::File`] of the same device. A caller
/// that wants to keep udev away during the whole write can instead lock `file` itself, or a
/// clone of it, with `LOCK_EX` before writing: the lock is then already there, and it is still
/// held when this function returns. Likewise, a `LOCK_SH` the caller holds on `file` is upgraded
/// for the reread and is shared again on return. Only a lock this function took itself is
/// released.
pub fn reread_partition_table(file: &mut fs::File) -> Result<(), BlockError> {
    check_block_device(file)?;

    match held_lock(file) {
        HeldLock::Exclusive => reread(file),
        HeldLock::Unlocked => {
            let _lock = lock_exclusive(file)?;
            reread(file)
        }
        HeldLock::Shared => {
            // NOTE: Linux drops the shared lock before it tries to upgrade it, so it is taken
            //       again even when the upgrade failed.
            let result = lock_exclusive(file)
                .map(mem::forget)
                .and_then(|()| reread(file));
            let restored = match Flock::lock(Disk(file), FlockArg::LockSharedNonblock) {
                Ok(lock) => {
                    mem::forget(lock);
                    Ok(())
                }
                Err((_, errno)) => Err(BlockError::RereadTable(errno.into())),
            };
            result.and(restored)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HeldLock {
    Unlocked,
    Shared,
    Exclusive,
}

/// Without procfs, the lock is assumed not held.
fn held_lock(file: &fs::File) -> HeldLock {
    // NOTE: unlike /proc/locks, fdinfo only lists the locks of the open file description of the
    //       fd, which is what a flock belongs to, in lines like
    //       "lock:\t1: FLOCK  ADVISORY  WRITE 1234 00:05:678 0 EOF".
    let Ok(info) = fs::read_to_string(format!("/proc/self/fdinfo/{}", file.as_raw_fd())) else {
        return HeldLock::Unlocked;
    };
    for line in info.lines() {
        let mut words = line.split_whitespace();
        if words.next() == Some("lock:") && words.nth(1) == Some("FLOCK") {
            match words.nth(1) {
                Some("WRITE") => return HeldLock::Exclusive,
                Some("READ") => return HeldLock::Shared,
                _ => {}
            }
        }
    }
    HeldLock::Unlocked
}

/// Borrows the fd of a file for [`Flock`], whose guard can then be forgotten to keep the lock
/// without leaking a cloned fd.
struct Disk<'a>(&'a fs::File);

impl AsRawFd for Disk<'_> {
    fn as_raw_fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

// SAFETY: `Flockable` only requires that the type is not `Clone`, and `Disk` is not.
unsafe impl Flockable for Disk<'_> {}

fn lock_exclusive(file: &fs::File) -> Result<Flock<Disk<'_>>, BlockError> {
    let deadline = Instant::now() + LOCK_TIMEOUT;
    loop {
        match Flock::lock(Disk(file), FlockArg::LockExclusiveNonblock) {
            Ok(lock) => return Ok(lock),
            Err((_, Errno::EWOULDBLOCK)) if Instant::now() < deadline => {
                thread::sleep(LOCK_POLL_DELAY);
            }
            Err((_, Errno::EINTR)) => {}
            Err((_, errno)) => return Err(BlockError::RereadTable(errno.into())),
        }
    }
}

fn reread(file: &fs::File) -> Result<(), BlockError> {
    let mut attempt = 1;
    let mut delay = REREAD_FIRST_DELAY;
    loop {
        // SAFETY: the fd is open for as long as `file` is borrowed, and BLKRRPART takes no
        // argument, so the kernel writes no memory of this process.
        match unsafe { ioctl::blkrrpart(file.as_raw_fd()) } {
            Err(Errno::EBUSY) if attempt < REREAD_ATTEMPTS => {
                thread::sleep(delay);
                attempt += 1;
                delay = (delay * 2).min(REREAD_MAX_DELAY);
            }
            Err(err) => return Err(BlockError::RereadTable(err.into())),
            Ok(0) => return Ok(()),
            Ok(r) => return Err(BlockError::InvalidReturnValue(r)),
        }
    }
}

/// Makes an ioctl call to obtain the sector size of a block device
///
/// Under normal conditions, `get_sector_size` retrieves the logical sector size using the `BLKSSZGET` ioctl command.
/// If the system returns an error, the function handles it appropriately. However, in the rare event that the system
/// reports success (0) but writes a negative value, the function will default to 512 bytes to ensure stability.
/// This is a safeguard against unexpected system behavior.
pub fn get_sector_size(file: &mut fs::File) -> Result<u64, BlockError> {
    check_block_device(file)?;
    let mut sector_size = 512;

    // SAFETY: the fd is open for as long as `file` is borrowed. BLKSSZGET is a "bad" ioctl whose
    // request number does not encode the size of its argument, so the kernel only writes the one
    // `c_int` that `sector_size` holds because `check_block_device` made sure this is a block
    // device: a character device driver could reuse the same number and write anything there.
    // That check is required for soundness, not only for a better error.
    match unsafe { ioctl::blksszget(file.as_raw_fd(), &mut sector_size) } {
        Err(err) => Err(BlockError::GetSectorSize(err.into())),
        Ok(0) => Ok(sector_size.try_into().unwrap_or(512)),
        Ok(r) => Err(BlockError::InvalidReturnValue(r)),
    }
}

#[cfg(test)]
mod test {
    use super::*;

    #[test]
    fn held_lock_follows_the_open_file_description() {
        let file = tempfile::tempfile().unwrap();
        let other = tempfile::NamedTempFile::new().unwrap();
        assert_eq!(held_lock(&file), HeldLock::Unlocked);

        let lock = Flock::lock(file.try_clone().unwrap(), FlockArg::LockShared).unwrap();
        assert_eq!(held_lock(&file), HeldLock::Shared);
        lock.relock(FlockArg::LockExclusive).unwrap();
        assert_eq!(held_lock(&file), HeldLock::Exclusive);
        assert_eq!(held_lock(other.as_file()), HeldLock::Unlocked);
        drop(lock);
        assert_eq!(held_lock(&file), HeldLock::Unlocked);
    }
}
