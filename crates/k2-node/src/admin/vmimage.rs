//! The guest image root checks before any VM boots it (pool PRD §7.2,
//! threat model T12; step 8c).
//!
//! An installed image is a root-owned folder `<data_dir>/images/<ver>/`
//! holding `vmlinux`, `rootfs.ext4`, `toolchain.ext4` and
//! [`MANIFEST_FILE`]. The manifest names the version, the kernel command
//! line and each file's size and SHA-256, and is signed (ECDSA P-256,
//! domain [`IMAGE_DOMAIN`]) by an image key pinned in root's `jobs.toml`
//! (`[[microvm.image_keys]]`, at most two, never a grant key).
//! [`verify_image`] is the only maker of a [`VerifiedImage`]; it refuses:
//! - a folder or file that is a link, not ours (root's uid), or writable by
//!   group or others; a manifest over [`MANIFEST_MAX`] (`image_bad`);
//! - a manifest for another version (`image_bad`);
//! - an unpinned kid (`image_key_unknown`), a bad signature
//!   (`image_bad_signature`);
//! - a command line other than root's own [`GUEST_CMDLINE`]: root pins it,
//!   so a signed image can't turn the guest's console or init into
//!   something else (`image_bad`);
//! - a file whose size or SHA-256 isn't the manifest's (`image_bad`).
//!
//! Hashing a toolchain disk takes a while, so [`HashMemo`] keeps each
//! file's hash with its identity (device, inode, size, mtime and ctime
//! in ns). Only root can write there, and any write or chmod moves
//! ctime, so the same identity is the same bytes. The identities go into
//! the [`VerifiedImage`]; the disk work (8d) checks each fd it opens
//! against them.

use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use k2_node_proto::admin::AdminRefusal;
use serde::{Deserialize, Serialize};

use super::vm::{valid_image_ver, FileId, VerifiedImage};
use super::vmgrant::{check_pinned, GrantKey};

/// The signature's domain.
pub const IMAGE_DOMAIN: &str = "k2-pool-image-v1";
/// The manifest's name in an image folder.
pub const MANIFEST_FILE: &str = "manifest.json";
pub const MANIFEST_MAX: u64 = 16 * 1024;
/// Images live in `<data_dir>/IMAGES_DIR/<ver>/`.
pub const IMAGES_DIR: &str = "images";
/// The image's files, in the manifest's order.
pub const KERNEL_FILE: &str = "vmlinux";
pub const ROOTFS_FILE: &str = "rootfs.ext4";
pub const TOOLCHAIN_FILE: &str = "toolchain.ext4";
/// Largest kernel, and largest disk image.
pub const KERNEL_MAX: u64 = 256 << 20;
pub const DISK_MAX: u64 = 256 << 30;
/// The guest's command line, pinned in root: no console, reboot on a
/// panic (Firecracker then exits), no PCI, our init.
pub const GUEST_CMDLINE: &str = "console=none reboot=k panic=-1 pci=off init=/sbin/k2-guest-init";

pub const IMAGE_KEY_UNKNOWN: &str = "image_key_unknown";
pub const IMAGE_BAD_SIGNATURE: &str = "image_bad_signature";
pub const IMAGE_BAD: &str = "image_bad";
pub const IMAGE_MISSING: &str = "image_missing";
pub const IMAGE_KEYS_BAD: &str = "image_keys_bad";

/// One file's size and hash, as the manifest states them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileHash {
    pub size: u64,
    /// 64 lowercase hex.
    pub sha256: String,
}

/// `manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageManifest {
    pub ver: String,
    pub cmdline: String,
    pub kernel: FileHash,
    pub rootfs: FileHash,
    pub toolchain: FileHash,
    pub kid: String,
    /// Base64 ECDSA P-256 (ASN.1) over [`ImageManifest::signed_parts`].
    pub sig: String,
}

impl ImageManifest {
    /// Every field but `sig`, in a fixed order, each length-prefixed.
    pub fn signed_parts(&self) -> Vec<Vec<u8>> {
        let mut p = vec![self.ver.as_bytes().to_vec(), self.cmdline.as_bytes().to_vec()];
        for f in [&self.kernel, &self.rootfs, &self.toolchain] {
            p.push(f.size.to_string().into_bytes());
            p.push(f.sha256.as_bytes().to_vec());
        }
        p.push(self.kid.as_bytes().to_vec());
        p
    }

    /// The image build's side (and tests'): sign with the image key.
    pub fn sign(&mut self, key: &k2_node_proto::crypto::SigningKey) -> Result<(), String> {
        let parts = self.signed_parts();
        let refs: Vec<&[u8]> = parts.iter().map(|p| p.as_slice()).collect();
        self.sig = key.sign_domain(IMAGE_DOMAIN, &refs)?;
        Ok(())
    }
}

fn bad(m: impl Into<String>) -> AdminRefusal {
    AdminRefusal::new(IMAGE_BAD, m)
}

fn valid_sha(h: &str) -> bool {
    h.len() == 64 && h.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// The image keys, each parsed; none may also be a grant key (one key,
/// one purpose).
pub fn check_image_keys(image_keys: &[GrantKey], grant_keys: &[GrantKey]) -> Result<Vec<(String, Vec<u8>)>, AdminRefusal> {
    let keys = check_pinned(image_keys, "image", IMAGE_KEYS_BAD)?;
    let grants = check_pinned(grant_keys, "grant", IMAGE_KEYS_BAD)?;
    if keys.iter().any(|(_, k)| grants.iter().any(|(_, g)| g == k)) {
        return Err(AdminRefusal::new(IMAGE_KEYS_BAD, "an image key is also a grant key"));
    }
    Ok(keys)
}

/// The manifest's own checks: fields, version, command line, key and
/// signature. Pure.
pub fn check_manifest(m: &ImageManifest, want_ver: &str, keys: &[(String, Vec<u8>)]) -> Result<(), AdminRefusal> {
    if !valid_image_ver(want_ver) || m.ver != want_ver {
        return Err(bad(format!("the manifest is for {:?}, not {want_ver:?}", m.ver)));
    }
    for (what, f, max) in [
        ("kernel", &m.kernel, KERNEL_MAX),
        ("rootfs", &m.rootfs, DISK_MAX),
        ("toolchain", &m.toolchain, DISK_MAX),
    ] {
        if !(1..=max).contains(&f.size) || !valid_sha(&f.sha256) {
            return Err(bad(format!("{what}: a size of 1-{max} and a sha256 of 64 lowercase hex")));
        }
    }
    let Some((_, der)) = keys.iter().find(|(kid, _)| *kid == m.kid) else {
        return Err(AdminRefusal::new(IMAGE_KEY_UNKNOWN, format!("image key {:?} is not pinned here", m.kid)));
    };
    let parts = m.signed_parts();
    let refs: Vec<&[u8]> = parts.iter().map(|p| p.as_slice()).collect();
    if !k2_node_proto::crypto::verify_domain(der, IMAGE_DOMAIN, &refs, &m.sig) {
        return Err(AdminRefusal::new(IMAGE_BAD_SIGNATURE, "the image manifest's signature doesn't check out"));
    }
    if m.cmdline != GUEST_CMDLINE {
        return Err(bad("the manifest's kernel command line isn't root's"));
    }
    Ok(())
}

/// Hashes root already took, by file identity.
#[derive(Debug, Default)]
pub struct HashMemo(HashMap<FileId, String>);

fn cstr(name: &str) -> Result<std::ffi::CString, AdminRefusal> {
    std::ffi::CString::new(name).map_err(|_| bad("a NUL in a name"))
}

/// `openat(dir, name)` with no link followed and no FIFO blocking.
fn open_at(dir: Option<&OwnedFd>, name: &str, flags: libc::c_int) -> Result<File, AdminRefusal> {
    use std::os::fd::AsRawFd;
    let c = cstr(name)?;
    let at = dir.map(|d| d.as_raw_fd()).unwrap_or(libc::AT_FDCWD);
    // SAFETY: a valid dir fd (or AT_FDCWD) and C string; the fd is owned below.
    let fd = unsafe { libc::openat(at, c.as_ptr(), flags | libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK) };
    if fd < 0 {
        let e = std::io::Error::last_os_error();
        let code = if e.kind() == std::io::ErrorKind::NotFound { IMAGE_MISSING } else { IMAGE_BAD };
        return Err(AdminRefusal::new(code, format!("open {name}: {e}")));
    }
    // SAFETY: a fresh fd nothing else owns.
    Ok(unsafe { File::from_raw_fd(fd) })
}

/// Ours (the executor's uid: root in production), not group or other
/// writable, and of the kind asked.
fn owned(f: &File, name: &str, dir: bool) -> Result<std::fs::Metadata, AdminRefusal> {
    let m = f.metadata().map_err(|e| bad(format!("stat {name}: {e}")))?;
    // SAFETY: plain getter.
    let me = unsafe { libc::geteuid() };
    if m.is_dir() != dir || (!dir && !m.is_file()) {
        return Err(bad(format!("{name}: not a {}", if dir { "folder" } else { "regular file" })));
    }
    if m.uid() != me || m.mode() & 0o022 != 0 {
        return Err(bad(format!("{name}: must be root's and not group or other writable")));
    }
    Ok(m)
}

fn dir_at(dir: Option<&OwnedFd>, name: &str) -> Result<OwnedFd, AdminRefusal> {
    let f = open_at(dir, name, libc::O_DIRECTORY)?;
    owned(&f, name, true)?;
    Ok(OwnedFd::from(f))
}

/// A file's identity. Times come from the kernel's coarse clock, so a
/// file deleted and made again within one tick, the same size, can reuse
/// the inode number and match. Root never rewrites an image in place
/// (a new image is a new version folder), and only root writes there.
pub(crate) fn id_of(m: &std::fs::Metadata) -> FileId {
    FileId {
        dev: m.dev(),
        ino: m.ino(),
        size: m.size(),
        mtime_ns: (m.mtime() as i128) * 1_000_000_000 + m.mtime_nsec() as i128,
        ctime_ns: (m.ctime() as i128) * 1_000_000_000 + m.ctime_nsec() as i128,
    }
}

/// One image file: ours, the manifest's size, the manifest's hash (from
/// the memo when its identity hasn't moved).
fn check_file(dir: &OwnedFd, name: &str, want: &FileHash, memo: &mut HashMemo) -> Result<FileId, AdminRefusal> {
    let mut f = open_at(Some(dir), name, 0)?;
    let m = owned(&f, name, false)?;
    if m.size() != want.size {
        return Err(bad(format!("{name}: {} bytes, the manifest says {}", m.size(), want.size)));
    }
    let id = id_of(&m);
    if memo.0.get(&id) == Some(&want.sha256) {
        return Ok(id);
    }
    let mut h = k2_node_proto::crypto::Sha256Stream::default();
    let mut buf = vec![0u8; 1 << 20];
    let mut n = 0u64;
    loop {
        let got = f.read(&mut buf).map_err(|e| bad(format!("read {name}: {e}")))?;
        if got == 0 {
            break;
        }
        n += got as u64;
        h.update(&buf[..got]);
    }
    let sha = h.finish_hex();
    let after = id_of(&f.metadata().map_err(|e| bad(format!("stat {name}: {e}")))?);
    if n != want.size || after != id {
        return Err(bad(format!("{name} changed while root read it")));
    }
    if sha != want.sha256 {
        return Err(bad(format!("{name}: its sha256 isn't the manifest's")));
    }
    memo.0.insert(id, sha);
    Ok(id)
}

/// Check image `ver` under `data_dir` (see the module doc).
pub fn verify_image(data_dir: &Path, ver: &str, image_keys: &[GrantKey], grant_keys: &[GrantKey], memo: &mut HashMemo) -> Result<VerifiedImage, AdminRefusal> {
    let keys = check_image_keys(image_keys, grant_keys)?;
    if !valid_image_ver(ver) {
        return Err(bad("not an image version"));
    }
    let data = data_dir.to_str().ok_or_else(|| bad("data_dir isn't UTF-8"))?;
    let data = dir_at(None, data)?;
    let images = dir_at(Some(&data), IMAGES_DIR)?;
    let dir = dir_at(Some(&images), ver)?;
    let mut mf = open_at(Some(&dir), MANIFEST_FILE, 0)?;
    let meta = owned(&mf, MANIFEST_FILE, false)?;
    if meta.size() > MANIFEST_MAX {
        return Err(bad(format!("{MANIFEST_FILE}: over {MANIFEST_MAX} bytes")));
    }
    let mut bytes = Vec::new();
    (&mut mf)
        .take(MANIFEST_MAX + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| bad(format!("read {MANIFEST_FILE}: {e}")))?;
    if bytes.len() as u64 > MANIFEST_MAX {
        return Err(bad(format!("{MANIFEST_FILE}: over {MANIFEST_MAX} bytes")));
    }
    let m: ImageManifest = serde_json::from_slice(&bytes).map_err(|e| bad(format!("{MANIFEST_FILE}: {e}")))?;
    check_manifest(&m, ver, &keys)?;
    let ids = [
        check_file(&dir, KERNEL_FILE, &m.kernel, memo)?,
        check_file(&dir, ROOTFS_FILE, &m.rootfs, memo)?,
        check_file(&dir, TOOLCHAIN_FILE, &m.toolchain, memo)?,
    ];
    Ok(VerifiedImage::from_checked_manifest(ver, &data_dir.join(IMAGES_DIR).join(ver), &m.cmdline, ids))
}

#[cfg(test)]
mod tests {
    use super::*;
    use k2_node_proto::crypto::{sha256_hex, SigningKey};
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    const VER: &str = "2026.12.03-1";

    struct Fixture {
        root: PathBuf,
        key: SigningKey,
        keys: Vec<GrantKey>,
        grant: Vec<GrantKey>,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.root);
        }
    }

    fn files() -> [(&'static str, Vec<u8>); 3] {
        [
            (KERNEL_FILE, b"kernel bytes".to_vec()),
            (ROOTFS_FILE, vec![7u8; 3 << 20]),
            (TOOLCHAIN_FILE, b"toolchain".to_vec()),
        ]
    }

    fn manifest(key: &SigningKey, kid: &str) -> ImageManifest {
        let [k, r, t] = files().map(|(_, b)| FileHash {
            size: b.len() as u64,
            sha256: sha256_hex(&b),
        });
        let mut m = ImageManifest {
            ver: VER.into(),
            cmdline: GUEST_CMDLINE.into(),
            kernel: k,
            rootfs: r,
            toolchain: t,
            kid: kid.into(),
            sig: String::new(),
        };
        m.sign(key).unwrap();
        m
    }

    fn fixture(tag: &str) -> Fixture {
        let root = std::env::temp_dir().join(format!("k2-vmimage-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join(IMAGES_DIR).join(VER);
        std::fs::create_dir_all(&dir).unwrap();
        for d in [root.clone(), root.join(IMAGES_DIR), dir.clone()] {
            std::fs::set_permissions(&d, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        for (n, b) in files() {
            put(&dir.join(n), &b);
        }
        let key = SigningKey::generate().unwrap();
        write_manifest(&root, &manifest(&key, "i1"));
        let keys = vec![GrantKey {
            kid: "i1".into(),
            public_key: key.spki_pem(),
        }];
        let grant = vec![GrantKey {
            kid: "g1".into(),
            public_key: SigningKey::generate().unwrap().spki_pem(),
        }];
        Fixture { root, key, keys, grant }
    }

    /// Write a file with the mode an installed image has, whatever the
    /// test's umask (0002 would make it group writable, which root refuses).
    fn put(p: &Path, b: &[u8]) {
        std::fs::write(p, b).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o644)).unwrap();
    }

    fn write_manifest(root: &Path, m: &ImageManifest) {
        let p = root.join(IMAGES_DIR).join(VER).join(MANIFEST_FILE);
        put(&p, &serde_json::to_vec(m).unwrap());
    }

    fn verify(f: &Fixture, memo: &mut HashMemo) -> Result<VerifiedImage, AdminRefusal> {
        verify_image(&f.root, VER, &f.keys, &f.grant, memo)
    }

    fn code(r: Result<VerifiedImage, AdminRefusal>) -> String {
        r.unwrap_err().code
    }

    #[test]
    fn a_signed_installed_image_verifies() {
        let f = fixture("ok");
        let v = verify(&f, &mut HashMemo::default()).unwrap();
        assert_eq!(v.ver(), VER);
        assert_eq!(v.cmdline(), GUEST_CMDLINE);
        assert_eq!(v.rootfs(), f.root.join(IMAGES_DIR).join(VER).join(ROOTFS_FILE));
    }

    #[test]
    fn the_manifest_must_be_signed_by_a_pinned_image_key() {
        let f = fixture("sig");
        let other = SigningKey::generate().unwrap();
        write_manifest(&f.root, &manifest(&other, "i2"));
        assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_KEY_UNKNOWN);
        write_manifest(&f.root, &manifest(&other, "i1"));
        assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_BAD_SIGNATURE);
        // Any field changed after signing.
        let mut m = manifest(&f.key, "i1");
        m.rootfs.sha256 = sha256_hex(b"something else");
        write_manifest(&f.root, &m);
        assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_BAD_SIGNATURE);
        // A grant key can't double as an image key, nor sign one.
        let gk = SigningKey::generate().unwrap();
        let same = vec![GrantKey {
            kid: "g1".into(),
            public_key: gk.spki_pem(),
        }];
        let as_image = vec![GrantKey {
            kid: "i1".into(),
            public_key: gk.spki_pem(),
        }];
        assert_eq!(code(verify_image(&f.root, VER, &as_image, &same, &mut HashMemo::default())), IMAGE_KEYS_BAD);
    }

    #[test]
    fn root_pins_the_command_line_and_the_version() {
        let f = fixture("cmdline");
        let mut m = manifest(&f.key, "i1");
        m.cmdline = format!("{GUEST_CMDLINE} init=/bin/sh");
        m.sign(&f.key).unwrap();
        write_manifest(&f.root, &m);
        assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_BAD);
        let mut m = manifest(&f.key, "i1");
        m.ver = "2026.12.04-1".into();
        m.sign(&f.key).unwrap();
        write_manifest(&f.root, &m);
        assert_eq!(
            code(verify(&f, &mut HashMemo::default())),
            IMAGE_BAD,
            "a signed manifest moved to another version's folder"
        );
        assert_eq!(code(verify_image(&f.root, "../x", &f.keys, &f.grant, &mut HashMemo::default())), IMAGE_BAD);
        assert_eq!(
            code(verify_image(&f.root, "2026.12.05-1", &f.keys, &f.grant, &mut HashMemo::default())),
            IMAGE_MISSING
        );
    }

    #[test]
    fn every_file_must_match_its_hash_and_size() {
        let f = fixture("files");
        let dir = f.root.join(IMAGES_DIR).join(VER);
        for (n, b) in files() {
            let mut changed = b.clone();
            changed[0] ^= 1;
            put(&dir.join(n), &changed);
            assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_BAD, "{n} changed");
            put(&dir.join(n), &[b.as_slice(), b"x"].concat());
            assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_BAD, "{n} grew");
            std::fs::remove_file(dir.join(n)).unwrap();
            assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_MISSING, "{n} gone");
            put(&dir.join(n), &b);
            if let Err(e) = verify(&f, &mut HashMemo::default()) {
                panic!("{n} back: {e}");
            }
        }
    }

    #[test]
    fn links_and_loose_modes_are_refused() {
        let f = fixture("links");
        let dir = f.root.join(IMAGES_DIR).join(VER);
        // A file swapped for a link to identical bytes elsewhere.
        let elsewhere = f.root.join("rootfs-copy");
        std::fs::rename(dir.join(ROOTFS_FILE), &elsewhere).unwrap();
        std::os::unix::fs::symlink(&elsewhere, dir.join(ROOTFS_FILE)).unwrap();
        assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_BAD);
        std::fs::remove_file(dir.join(ROOTFS_FILE)).unwrap();
        std::fs::rename(&elsewhere, dir.join(ROOTFS_FILE)).unwrap();
        assert!(verify(&f, &mut HashMemo::default()).is_ok());
        // Group-writable file, then folder.
        std::fs::set_permissions(dir.join(KERNEL_FILE), std::fs::Permissions::from_mode(0o664)).unwrap();
        assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_BAD);
        std::fs::set_permissions(dir.join(KERNEL_FILE), std::fs::Permissions::from_mode(0o644)).unwrap();
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o777)).unwrap();
        assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_BAD);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        // The version folder as a link to a good image.
        let real = f.root.join(IMAGES_DIR).join("real");
        std::fs::rename(&dir, &real).unwrap();
        std::os::unix::fs::symlink(&real, &dir).unwrap();
        assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_BAD);
        // A FIFO as the manifest neither blocks nor passes.
        std::fs::remove_file(&dir).unwrap();
        std::fs::rename(&real, &dir).unwrap();
        let mf = dir.join(MANIFEST_FILE);
        std::fs::remove_file(&mf).unwrap();
        let c = std::ffi::CString::new(mf.to_str().unwrap()).unwrap();
        // SAFETY: a valid C string.
        assert_eq!(unsafe { libc::mkfifo(c.as_ptr(), 0o644) }, 0);
        assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_BAD);
    }

    #[test]
    fn a_big_manifest_is_refused_unread() {
        let f = fixture("big");
        let p = f.root.join(IMAGES_DIR).join(VER).join(MANIFEST_FILE);
        put(&p, &vec![b' '; MANIFEST_MAX as usize + 1]);
        assert_eq!(code(verify(&f, &mut HashMemo::default())), IMAGE_BAD);
    }

    #[test]
    fn a_hash_is_taken_once_per_file_identity() {
        let f = fixture("memo");
        let mut memo = HashMemo::default();
        let v = verify(&f, &mut memo).unwrap();
        assert_eq!(memo.0.len(), 3);
        // Same identity: the memo answers.
        let rootfs_id = v.file_ids()[1];
        assert!(verify(&f, &mut memo).is_ok());
        // Rewritten in place with other bytes of the same size: the
        // identity moves (ctime), so root hashes again and refuses.
        let p = f.root.join(IMAGES_DIR).join(VER).join(ROOTFS_FILE);
        std::thread::sleep(std::time::Duration::from_millis(20));
        put(&p, &vec![8u8; 3 << 20]);
        assert_eq!(code(verify(&f, &mut memo)), IMAGE_BAD);
        assert!(memo.0.contains_key(&rootfs_id), "the old identity stays harmlessly");
    }

    #[test]
    fn the_manifest_parses_strictly() {
        let k = SigningKey::generate().unwrap();
        let mut v = serde_json::to_value(manifest(&k, "i1")).unwrap();
        v["init"] = serde_json::json!("/bin/sh");
        assert!(serde_json::from_value::<ImageManifest>(v).is_err());
    }
}
