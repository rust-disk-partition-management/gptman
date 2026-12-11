//! There is no function to make FreeBSD re-read the partition table: GEOM tastes a disk again by
//! itself when the last writer closes it, so dropping the [`std::fs::File`] that was written to
//! is enough. GEOM also refuses to open a disk for writing while one of its partitions is
//! mounted, so that case fails when the disk is opened rather than after the write.

use std::fs;
use std::io;
use std::os::unix::io::AsRawFd;

mod ioctl {
    use nix::ioctl_read;

    ioctl_read!(diocgsectorsize, b'd', 128, ::std::os::raw::c_uint);
}

/// Returns the logical sector size of a disk device, as the kernel reports it
///
/// Uses the `DIOCGSECTORSIZE` ioctl. A file that is not a disk device fails with the error of
/// the ioctl, usually `ENOTTY`.
pub fn get_sector_size(file: &mut fs::File) -> io::Result<u64> {
    let mut sector_size = 0;
    // SAFETY: the fd is open for as long as `file` is borrowed. `DIOCGSECTORSIZE` is an `_IOR`
    // request that encodes the size of a `u_int`, and FreeBSD's `ioctl()` copies exactly that
    // many bytes out to the pointer whatever the driver behind the fd does, so this is sound
    // even when the file is not a disk device.
    unsafe { ioctl::diocgsectorsize(file.as_raw_fd(), &mut sector_size) }?;
    Ok(sector_size.into())
}
