use std::fs::{File, Metadata, OpenOptions};
use std::io;
use std::path::Path;

use super::Native;
use crate::fs::Files;

impl Files for Native {
    #[cfg(unix)]
    #[inline(always)]
    fn read_exact_at(file: &File, buf: &mut [u8], offset: u64) -> io::Result<()> {
        std::os::unix::fs::FileExt::read_exact_at(file, buf, offset)
    }

    #[cfg(windows)]
    #[inline]
    fn read_exact_at(file: &File, mut buf: &mut [u8], mut offset: u64) -> io::Result<()> {
        use std::os::windows::fs::FileExt as _;
        while !buf.is_empty() {
            match file.seek_read(buf, offset)? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                n => {
                    buf = &mut buf[n..];
                    offset += n as u64;
                }
            }
        }
        Ok(())
    }

    #[cfg(unix)]
    #[inline(always)]
    fn write_all_at(file: &File, buf: &[u8], offset: u64) -> io::Result<()> {
        std::os::unix::fs::FileExt::write_all_at(file, buf, offset)
    }

    #[cfg(windows)]
    #[inline]
    fn write_all_at(file: &File, mut buf: &[u8], mut offset: u64) -> io::Result<()> {
        use std::os::windows::fs::FileExt as _;
        while !buf.is_empty() {
            match file.seek_write(buf, offset)? {
                0 => return Err(io::ErrorKind::WriteZero.into()),
                n => {
                    buf = &buf[n..];
                    offset += n as u64;
                }
            }
        }
        Ok(())
    }

    #[inline]
    fn owner_only(options: &mut OpenOptions) {
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(options, 0o600);
        #[cfg(windows)]
        let _ = options;
    }

    #[inline]
    fn restrict_dir(path: &Path) -> io::Result<()> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700))
        }
        #[cfg(windows)]
        {
            let _ = path;
            Ok(())
        }
    }

    #[inline]
    fn readable_by_everyone(metadata: &Metadata) -> bool {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            metadata.permissions().mode() & 0o004 != 0
        }
        #[cfg(windows)]
        {
            let _ = metadata;
            false
        }
    }

    #[inline]
    fn symlink(original: &Path, link: &Path, dir: bool) -> io::Result<()> {
        #[cfg(unix)]
        {
            let _ = dir;
            std::os::unix::fs::symlink(original, link)
        }
        #[cfg(windows)]
        if dir {
            std::os::windows::fs::symlink_dir(original, link)
        } else {
            std::os::windows::fs::symlink_file(original, link)
        }
    }
}
