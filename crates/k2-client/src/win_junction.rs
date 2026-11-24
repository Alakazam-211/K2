//! Windows: directory junctions (mount-point reparse points), for the home
//! move's `.k2` -> `.k5` link (K2's ruling 2026-11-16: a JUNCTION, which
//! needs no admin rights and no Developer Mode, where a symbolic link
//! needs the create-symlink privilege). A junction names an absolute
//! folder on a local volume; it is followed by every program, like the
//! folder itself.
//!
//! [`create`] makes `link` (which must not exist) a junction to `target`
//! (an existing folder); [`target`] reads where one points. No `cmd /c
//! mklink /J`: the reparse point is written directly, so a path is never
//! re-parsed by cmd.exe.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};

use windows_sys::Win32::Storage::FileSystem::{FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT};
use windows_sys::Win32::System::IO::DeviceIoControl;

/// `IO_REPARSE_TAG_MOUNT_POINT`: a junction.
const TAG_MOUNT_POINT: u32 = 0xA000_0003;
/// `FSCTL_SET_REPARSE_POINT` / `FSCTL_GET_REPARSE_POINT`.
const FSCTL_SET: u32 = 0x0009_00A4;
const FSCTL_GET: u32 = 0x0009_00A8;
/// `MAXIMUM_REPARSE_DATA_BUFFER_SIZE`.
const MAX_BUFFER: usize = 16 * 1024;
/// The NT namespace prefix a junction's substitute name carries.
const NT_PREFIX: &str = r"\??\";

fn utf16(s: &OsStr) -> Vec<u16> {
    s.encode_wide().collect()
}

/// `path` as a plain absolute path, `\\?\` prefix taken off (a junction's
/// print name is the plain form; its substitute name adds `\??\`).
fn plain_absolute(path: &Path) -> io::Result<PathBuf> {
    let full = std::fs::canonicalize(path)?;
    let s = full.as_os_str().to_string_lossy();
    match s.strip_prefix(r"\\?\") {
        Some(rest) if !rest.starts_with("UNC\\") => Ok(PathBuf::from(rest)),
        Some(_) => Err(io::Error::new(io::ErrorKind::InvalidInput, "a junction can't point at a network share")),
        None => Ok(full),
    }
}

/// The `REPARSE_DATA_BUFFER` for a mount point to `target` (plain,
/// absolute).
fn mount_point_buffer(target: &Path) -> io::Result<Vec<u8>> {
    let print = utf16(target.as_os_str());
    let mut subst = utf16(OsStr::new(NT_PREFIX));
    subst.extend_from_slice(&print);
    let subst_bytes = subst.len() * 2;
    let print_bytes = print.len() * 2;
    // Header (8) + the four offsets and lengths (8) + both names with NULs.
    let data_len = 8 + subst_bytes + 2 + print_bytes + 2;
    if 8 + data_len > MAX_BUFFER {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the path is too long for a junction"));
    }
    let mut buf = Vec::with_capacity(8 + data_len);
    buf.extend_from_slice(&TAG_MOUNT_POINT.to_le_bytes());
    buf.extend_from_slice(&(data_len as u16).to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes());
    buf.extend_from_slice(&0u16.to_le_bytes()); // substitute name offset
    buf.extend_from_slice(&(subst_bytes as u16).to_le_bytes());
    buf.extend_from_slice(&((subst_bytes + 2) as u16).to_le_bytes()); // print name offset
    buf.extend_from_slice(&(print_bytes as u16).to_le_bytes());
    for u in subst.iter().chain(std::iter::once(&0)).chain(print.iter()).chain(std::iter::once(&0)) {
        buf.extend_from_slice(&u.to_le_bytes());
    }
    Ok(buf)
}

/// Opens the folder `path` itself (never what a reparse point names).
fn open_dir(path: &Path, write: bool) -> io::Result<std::fs::File> {
    let mut o = std::fs::OpenOptions::new();
    o.read(true).write(write).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT);
    o.open(path)
}

/// Makes `link` a junction to the folder `target`. `link` must not exist
/// (its parent must); `target` must be a folder, and is made absolute.
/// On a failure after the empty folder at `link` was made, it is removed
/// again, so nothing is left half-made.
pub fn create(link: &Path, target: &Path) -> io::Result<()> {
    if !std::fs::metadata(target)?.is_dir() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("{} isn't a folder", target.display())));
    }
    let target = plain_absolute(target)?;
    let buf = mount_point_buffer(&target)?;
    std::fs::create_dir(link)?;
    let set = (|| {
        let dir = open_dir(link, true)?;
        let mut returned = 0u32;
        // SAFETY: `dir` is an open handle to the folder for the call's
        // length; `buf` is a complete REPARSE_DATA_BUFFER of its length;
        // no output buffer; no overlapped I/O.
        let ok = unsafe {
            DeviceIoControl(
                dir.as_raw_handle() as _,
                FSCTL_SET,
                buf.as_ptr().cast(),
                buf.len() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    })();
    if let Err(e) = set {
        let _ = std::fs::remove_dir(link);
        return Err(e);
    }
    Ok(())
}

/// Where the junction at `link` points (its print name, a plain absolute
/// path). An error when `link` is not a junction.
pub fn target(link: &Path) -> io::Result<PathBuf> {
    let dir = open_dir(link, false)?;
    let mut buf = vec![0u8; MAX_BUFFER];
    let mut returned = 0u32;
    // SAFETY: `dir` is open for the call; `buf` is writable for its
    // length; no input; no overlapped I/O.
    let ok = unsafe {
        DeviceIoControl(
            dir.as_raw_handle() as _,
            FSCTL_GET,
            std::ptr::null(),
            0,
            buf.as_mut_ptr().cast(),
            buf.len() as u32,
            &mut returned,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let buf = &buf[..returned as usize];
    let u16_at = |i: usize| buf.get(i..i + 2).map(|b| u16::from_le_bytes([b[0], b[1]]) as usize);
    let tag = buf.get(..4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    if tag != Some(TAG_MOUNT_POINT) {
        return Err(io::Error::new(io::ErrorKind::InvalidData, format!("{} isn't a junction", link.display())));
    }
    let bad = || io::Error::new(io::ErrorKind::InvalidData, "a junction's data doesn't read");
    let (print_off, print_len) = (u16_at(12).ok_or_else(bad)?, u16_at(14).ok_or_else(bad)?);
    let names = buf.get(16..).ok_or_else(bad)?;
    let bytes = names.get(print_off..print_off + print_len).ok_or_else(bad)?;
    let wide: Vec<u16> = bytes.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    Ok(PathBuf::from(std::ffi::OsString::from_wide(&wide)))
}

/// True when `path` is a junction (to anywhere, even a missing folder).
pub fn is_junction(path: &Path) -> bool {
    target(path).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn scratch(tag: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("k2-junction-{tag}-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
        fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn a_junction_is_the_folder_it_names() {
        let d = scratch("make");
        let home5 = d.join(".k5");
        fs::create_dir(&home5).unwrap();
        fs::write(home5.join("daemon.port"), "38471").unwrap();
        let home2 = d.join(".k2");
        create(&home2, &home5).unwrap();
        // Read and written through the old name.
        assert_eq!(fs::read_to_string(home2.join("daemon.port")).unwrap(), "38471");
        fs::write(home2.join("new.txt"), "x").unwrap();
        assert_eq!(fs::read_to_string(home5.join("new.txt")).unwrap(), "x");
        assert!(fs::metadata(&home2).unwrap().is_dir(), "followed, a folder");
        assert!(fs::symlink_metadata(&home2).unwrap().file_type().is_symlink(), "itself, a link");
        assert_eq!(target(&home2).unwrap(), plain_absolute(&home5).unwrap());
        assert!(is_junction(&home2));
        assert!(!is_junction(&home5), "the folder itself isn't one");
        // Removing the junction leaves the folder and its files.
        fs::remove_dir(&home2).unwrap();
        assert!(home5.join("new.txt").is_file());
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn it_never_replaces_anything_and_needs_a_folder_to_point_at() {
        let d = scratch("refuse");
        let target_dir = d.join("t");
        fs::create_dir(&target_dir).unwrap();
        let taken = d.join("taken");
        fs::create_dir(&taken).unwrap();
        fs::write(taken.join("keep"), "k").unwrap();
        assert_eq!(create(&taken, &target_dir).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
        assert!(taken.join("keep").is_file(), "an existing folder is never touched");
        let file = d.join("f.txt");
        fs::write(&file, "f").unwrap();
        assert!(create(&d.join("l1"), &file).is_err(), "a file is no target");
        assert!(create(&d.join("l2"), &d.join("missing")).is_err(), "a missing target");
        assert!(!d.join("l1").exists() && !d.join("l2").exists(), "nothing half-made");
        fs::remove_dir_all(&d).unwrap();
    }

    /// A relative target is made absolute (a junction can't hold one).
    #[test]
    fn a_relative_target_is_made_absolute() {
        let d = scratch("rel");
        let t = d.join("target");
        fs::create_dir(&t).unwrap();
        let here = std::env::current_dir().unwrap();
        let rel = pathdiff(&t, &here);
        create(&d.join("link"), &rel).unwrap();
        assert_eq!(target(&d.join("link")).unwrap(), plain_absolute(&t).unwrap());
        fs::remove_dir(d.join("link")).unwrap();
        fs::remove_dir_all(&d).unwrap();
    }

    /// `path` relative to `base` when both are on one drive, else `path`.
    fn pathdiff(path: &Path, base: &Path) -> PathBuf {
        let (p, b) = (plain_absolute(path).unwrap(), plain_absolute(base).unwrap());
        let pc: Vec<_> = p.components().collect();
        let bc: Vec<_> = b.components().collect();
        if pc.first() != bc.first() {
            return p;
        }
        let same = pc.iter().zip(&bc).take_while(|(a, b)| a == b).count();
        let mut out = PathBuf::new();
        for _ in same..bc.len() {
            out.push("..");
        }
        for c in &pc[same..] {
            out.push(c);
        }
        out
    }
}
