//! The ids of a pool VM, root side (pool PRD S2; the Steward's design read,
//! 12-03): every VM gets **three ids of its own**, leased together for its
//! life and never shared with another VM:
//! - `vmm`: the uid Firecracker runs as (the jailer drops to it);
//! - `worker`: the uid of its frame worker (`k2-node vm-worker`), a
//!   sibling, so a VMM escape and a worker compromise never share a uid;
//! - `gid`: the VM's **private group** (both uids' group). A group shared
//!   across VMs would let one VMM read another's group-readable files.
//!
//! The ids come from a dedicated range ([`VmIdRange`], root's `jobs.toml`),
//! far from the tenant and pool-user ranges and from systemd's dynamic
//! users, three per index. Indices are handed out **round the range** from
//! a cursor, so an index comes back as late as possible, and only once it
//! is **proven free** ([`prove_free`]): its last VM's unit is no longer
//! live, no process runs as either uid (leftovers are killed first), and
//! its last jail tree is gone (Release deletes it; the VMM is chrooted
//! there and the worker opens no file, so their files can be nowhere
//! else). An index that isn't proven free is held, with the reason, and
//! skipped. No id of the range may be named in the passwd or group
//! databases either.
//!
//! Two more rules (the Steward's read of the lease, 12-03):
//! - **A lost file never fails open.** With no lease file, root refuses
//!   ([`VM_LEASES_LOST`], [`read_leases_checked`]) while any `k2vm-*` unit
//!   is loaded or the jail base holds anything, until an operator resets
//!   it. And an index the file doesn't know is handed out only when no
//!   process runs as either of its uids.
//! - **What outlives the VM isn't theirs.** A lease records the files the
//!   VM used outside its jail that are kept (the account's cache images,
//!   [`set_kept`]); Release gives them back to root, and the index is not
//!   free while any of them is still owned by one of its ids. Otherwise a
//!   later VM with the same ids would own another account's cache file.
//!
//! A key can't have two VMs ([`lease`] refuses it, the Steward's second
//! point): not while a lease for it is unreleased, its unit is live in any
//! state, or its jail dir exists. The caller holds the executor's VM lock
//! across [`lease`] and [`write_leases`], and writes the file (0600,
//! fsynced, its directory too) before it makes anything with the ids.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use k2_node_proto::admin::AdminRefusal;
use serde::{Deserialize, Serialize};

use super::vm::{VmUids, VM_UNIT_PREFIX};

/// Root's lease state, in the executor's state dir.
pub const LEASE_FILE: &str = "vm-leases.json";
/// Ids per index: the VMM's uid, the worker's uid, the private gid.
pub const IDS_PER_VM: u32 = 3;
/// The range's default start: above every id a distribution, systemd or
/// a subordinate-id range (`/etc/subuid`, from 100000 in 65536 blocks for
/// the first ~30,000 users) hands out, and below 2^31 (some tools treat
/// ids as signed).
pub const DEFAULT_FIRST: u32 = 2_000_000_000;
/// Default indices: far more than VMs ever run on one host at once, so
/// the cursor takes days to come round.
pub const DEFAULT_SLOTS: u32 = 100_000;
/// The lowest start root accepts.
pub const FIRST_MIN: u32 = 1_000_000;

/// No index is free (every one is leased or held).
pub const VM_IDS_EXHAUSTED: &str = "vm_ids_exhausted";
/// The key already has a VM, a unit or a jail dir.
pub const VM_KEY_IN_USE: &str = "vm_key_in_use";
/// The range in root's config is not usable.
pub const VM_IDS_BAD_RANGE: &str = "vm_ids_bad_range";
/// The lease file is gone while VMs may still run: an operator resets it.
pub const VM_LEASES_LOST: &str = "vm_leases_lost";

/// The dedicated id range (root's `[microvm] ids`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VmIdRange {
    pub first: u32,
    pub slots: u32,
}

impl Default for VmIdRange {
    fn default() -> Self {
        VmIdRange {
            first: DEFAULT_FIRST,
            slots: DEFAULT_SLOTS,
        }
    }
}

impl VmIdRange {
    /// At least two indices, from [`FIRST_MIN`], every id below 2^31.
    pub fn check(&self) -> Result<(), AdminRefusal> {
        let last = (self.first as u64) + (self.slots as u64) * (IDS_PER_VM as u64) - 1;
        if self.first < FIRST_MIN || self.slots < 2 || last > i32::MAX as u64 {
            return Err(AdminRefusal::new(
                VM_IDS_BAD_RANGE,
                format!("[microvm] ids: first ≥ {FIRST_MIN}, at least 2 slots, all ids below 2^31"),
            ));
        }
        Ok(())
    }

    /// The three ids of `index`.
    pub fn ids(&self, index: u32) -> VmUids {
        let base = self.first + index * IDS_PER_VM;
        VmUids {
            vmm: base,
            worker: base + 1,
            gid: base + 2,
        }
    }

    pub fn contains(&self, id: u32) -> bool {
        id >= self.first && ((id - self.first) as u64) < (self.slots as u64) * (IDS_PER_VM as u64)
    }
}

/// One index as root keeps it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VmLease {
    /// The VM's key, its unit and its jail tree.
    pub key: String,
    pub unit: String,
    pub jail: PathBuf,
    pub leased_at: i64,
    /// Release ran (the VM is gone, its disks and jail deleted).
    #[serde(default)]
    pub released: bool,
    /// Why it wasn't proven free the last time it was looked at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<String>,
    /// Files the VM used outside its jail that outlive it (the account's
    /// cache images): none may stay owned by its ids.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kept: Vec<PathBuf>,
    /// Each kept file's size when it was attached: Release truncates one
    /// that grew back to it (the VMM owns it while it runs).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub kept_sizes: BTreeMap<PathBuf, u64>,
    /// Whose VM it is, from its grant (step 8e2, the Steward's binding):
    /// `VmStop` and `VmRelease` must name both. Empty (a lease from before
    /// the binding) never matches.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub account: String,
    /// The workspace's cache key: a hash of the server's controller
    /// fingerprint and its workspace id ([`k2_node_proto::cache::ws_key`]),
    /// so it names the server too.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub ws_key: String,
}

impl VmLease {
    /// The kept files with their attach-time sizes.
    pub fn kept_sized(&self) -> Vec<(PathBuf, u64)> {
        self.kept
            .iter()
            .map(|k| (k.clone(), self.kept_sizes.get(k).copied().unwrap_or(u64::MAX)))
            .collect()
    }
}

/// [`LEASE_FILE`].
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VmLeaseFile {
    /// Where the next search starts.
    #[serde(default)]
    pub cursor: u32,
    /// Leases by index.
    #[serde(default)]
    pub leases: BTreeMap<u32, VmLease>,
}

impl VmLeaseFile {
    /// The unreleased lease of `key`, if any.
    pub fn live(&self, key: &str) -> Option<(u32, &VmLease)> {
        self.leases.iter().find(|(_, l)| !l.released && l.key == key).map(|(i, l)| (*i, l))
    }
}

/// What a lease looks at (the real one is root's; tests fake it).
pub trait VmProbe {
    /// The unit is loaded, in any state (unknown = live).
    fn unit_live(&self, unit: &str) -> bool;
    /// The unit is loaded (`Ok(true)`), or root saw it isn't (`Ok(false)`);
    /// `Err` when root can't read its state. Root's sweep releases a VM
    /// only on `Ok(false)` for both its units.
    fn unit_state(&self, unit: &str) -> Result<bool, String> {
        Ok(self.unit_live(unit))
    }
    /// Every process running as `uid`.
    fn pids(&self, uid: u32) -> Vec<i32>;
    /// SIGKILL `pid` if it still runs as `uid`.
    fn kill(&self, pid: i32, uid: u32);
    /// The path exists (no link followed; unknown = exists).
    fn exists(&self, path: &Path) -> bool;
    /// The passwd or group database names this id.
    fn id_named(&self, id: u32) -> bool;
    /// The path's owner and group, not following a link (`None`: missing).
    fn owner(&self, path: &Path) -> Option<(u32, u32)>;
    /// Any `k2vm-*` unit is loaded, in any state (unknown = yes).
    fn any_vm_unit_loaded(&self) -> bool;
    /// The directory has any entry (missing = no; unknown = yes).
    fn has_entries(&self, dir: &Path) -> bool;
}

/// May `index` (last held by `l`) be used again? `Err(why)` if not.
pub fn prove_free(range: &VmIdRange, index: u32, l: &VmLease, probe: &dyn VmProbe) -> Result<(), String> {
    if !l.released {
        return Err(format!("{} is not released", l.key));
    }
    for unit in [l.unit.clone(), worker_unit(&l.key)] {
        if probe.unit_live(&unit) {
            return Err(format!("its last unit {unit} is still loaded"));
        }
    }
    let ids = range.ids(index);
    for uid in [ids.vmm, ids.worker] {
        let pids = probe.pids(uid);
        if !pids.is_empty() {
            for p in &pids {
                probe.kill(*p, uid);
            }
            let left = probe.pids(uid);
            if !left.is_empty() {
                return Err(format!("uid {uid} still runs process(es) {left:?}"));
            }
        }
    }
    if probe.exists(&l.jail) {
        return Err(format!("its last jail {} is still there", l.jail.display()));
    }
    for k in &l.kept {
        if let Some((uid, gid)) = probe.owner(k) {
            if [ids.vmm, ids.worker].contains(&uid) || gid == ids.gid {
                return Err(format!("kept file {} is still owned by its ids", k.display()));
            }
        }
    }
    Ok(())
}

/// The jail tree of `key` under root's jail base (the jailer's layout).
pub fn jail_dir(jail_base: &Path, key: &str) -> PathBuf {
    jail_base.join("firecracker").join(key)
}

/// Lease an index for the VM of `key`. Refuses a key that has a VM
/// (unreleased lease, a loaded `k2vm-<key>` unit, or its jail dir), then
/// takes the first index from the cursor that is unused or proven free,
/// with no id named in passwd/group. Marks held indices with why.
pub fn lease(f: &mut VmLeaseFile, range: &VmIdRange, jail_base: &Path, key: &str, now: i64, probe: &dyn VmProbe) -> Result<(u32, VmUids), AdminRefusal> {
    range.check()?;
    if !super::vm::valid_vm_key(key) {
        return Err(AdminRefusal::new(k2_node_proto::admin::code::BAD_ARGS, "vm key: 1-64 of letters, digits and -"));
    }
    let unit = format!("{VM_UNIT_PREFIX}{key}.service");
    let jail = jail_dir(jail_base, key);
    if f.live(key).is_some() {
        return Err(AdminRefusal::new(VM_KEY_IN_USE, format!("{key} already has a VM")));
    }
    if probe.unit_live(&unit) {
        return Err(AdminRefusal::new(VM_KEY_IN_USE, format!("{unit} is loaded")));
    }
    if probe.exists(&jail) {
        return Err(AdminRefusal::new(VM_KEY_IN_USE, format!("{} exists", jail.display())));
    }
    let start = f.cursor % range.slots;
    for step in 0..range.slots {
        let i = (start + step) % range.slots;
        let ids = range.ids(i);
        if let Some(l) = f.leases.get(&i) {
            match prove_free(range, i, l, probe) {
                Ok(()) => {}
                Err(why) => {
                    if l.released {
                        f.leases.get_mut(&i).expect("present").held = Some(why);
                    }
                    continue;
                }
            }
        } else if !probe.pids(ids.vmm).is_empty() || !probe.pids(ids.worker).is_empty() {
            // Not in the file, yet something runs as it: the file lost it.
            continue;
        }
        if [ids.vmm, ids.worker, ids.gid].iter().any(|id| probe.id_named(*id)) {
            continue;
        }
        f.leases.insert(
            i,
            VmLease {
                key: key.to_string(),
                unit,
                jail,
                leased_at: now,
                released: false,
                held: None,
                kept: Vec::new(),
                kept_sizes: BTreeMap::new(),
                account: String::new(),
                ws_key: String::new(),
            },
        );
        f.cursor = (i + 1) % range.slots;
        return Ok((i, ids));
    }
    Err(AdminRefusal::new(VM_IDS_EXHAUSTED, "no VM id index is free"))
}

/// Release ran for `key`: its index may come back once proven free.
pub fn release(f: &mut VmLeaseFile, key: &str) -> Option<u32> {
    let (i, _) = f.live(key)?;
    let l = f.leases.get_mut(&i).expect("present");
    l.released = true;
    Some(i)
}

/// The files `key`'s VM keeps outside its jail (from its plan's kept
/// disks) and their sizes, recorded before the VM starts.
pub fn set_kept(f: &mut VmLeaseFile, key: &str, kept: Vec<(PathBuf, u64)>) -> bool {
    let Some((i, _)) = f.live(key) else { return false };
    let l = f.leases.get_mut(&i).expect("present");
    l.kept = kept.iter().map(|(p, _)| p.clone()).collect();
    l.kept_sizes = kept.into_iter().collect();
    true
}

/// The frame worker's unit for `key` (it lives and dies with the VM's).
pub fn worker_unit(key: &str) -> String {
    format!("{}{key}.service", super::vm::WORKER_UNIT_PREFIX)
}

/// Record whose VM `key` is (its grant's account and ws_key).
pub fn set_owner(f: &mut VmLeaseFile, key: &str, account: &str, ws_key: &str) -> bool {
    let Some((i, _)) = f.live(key) else { return false };
    let l = f.leases.get_mut(&i).expect("present");
    l.account = account.to_string();
    l.ws_key = ws_key.to_string();
    true
}

/// [`read_leases`], but a missing file is accepted as empty only when no
/// VM can be running: no `k2vm-*` unit loaded and nothing in the jail base.
pub fn read_leases_checked(path: &Path, jail_base: &Path, probe: &dyn VmProbe) -> Result<VmLeaseFile, AdminRefusal> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => read_leases(path).map_err(|e| AdminRefusal::new(k2_node_proto::admin::code::FAILED, e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            if probe.any_vm_unit_loaded() || probe.has_entries(&jail_base.join("firecracker")) {
                Err(AdminRefusal::new(
                    VM_LEASES_LOST,
                    format!(
                        "{} is missing while VMs may run (a k2vm unit is loaded or the jail base isn't empty): an operator must reset it",
                        path.display()
                    ),
                ))
            } else {
                Ok(VmLeaseFile::default())
            }
        }
        Err(e) => Err(AdminRefusal::new(k2_node_proto::admin::code::FAILED, format!("{}: {e}", path.display()))),
    }
}

pub fn read_leases(path: &Path) -> Result<VmLeaseFile, String> {
    match std::fs::read(path) {
        Ok(b) => serde_json::from_slice(&b).map_err(|e| format!("{}: {e}", path.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(VmLeaseFile::default()),
        Err(e) => Err(format!("read {}: {e}", path.display())),
    }
}

/// 0600, the file fsynced before the rename and the directory after, so a
/// crash never brings back an older lease set.
pub fn write_leases(path: &Path, f: &VmLeaseFile) -> Result<(), String> {
    let b = serde_json::to_vec_pretty(f).map_err(|e| e.to_string())?;
    crate::util::atomic_write(path, &b, 0o600)?;
    let dir = path.parent().ok_or_else(|| format!("{} has no parent", path.display()))?;
    std::fs::File::open(dir)
        .and_then(|d| d.sync_all())
        .map_err(|e| format!("sync {}: {e}", dir.display()))
}

/// The machine, as root sees it.
pub struct SystemVmProbe;

impl VmProbe for SystemVmProbe {
    fn unit_live(&self, unit: &str) -> bool {
        match super::jobs::unit_status(unit) {
            Ok(s) => s.loaded,
            Err(_) => true,
        }
    }

    fn unit_state(&self, unit: &str) -> Result<bool, String> {
        super::jobs::unit_status(unit).map(|s| s.loaded)
    }

    fn pids(&self, uid: u32) -> Vec<i32> {
        super::tenants::pids_of(uid)
    }

    fn kill(&self, pid: i32, uid: u32) {
        super::tenants::kill_if_still(pid, uid);
        for _ in 0..20 {
            if !super::tenants::pids_of(uid).contains(&pid) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    fn exists(&self, path: &Path) -> bool {
        match std::fs::symlink_metadata(path) {
            Ok(_) => true,
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        }
    }

    fn owner(&self, path: &Path) -> Option<(u32, u32)> {
        use std::os::unix::fs::MetadataExt;
        std::fs::symlink_metadata(path).ok().map(|m| (m.uid(), m.gid()))
    }

    fn any_vm_unit_loaded(&self) -> bool {
        let (vm, worker) = (format!("{VM_UNIT_PREFIX}*"), format!("{}*", super::vm::WORKER_UNIT_PREFIX));
        match super::jobs::systemctl(&["list-units", "--all", "--plain", "--no-legend", &vm, &worker]) {
            Ok(out) => out.lines().any(|l| !l.trim().is_empty()),
            Err(_) => true,
        }
    }

    fn has_entries(&self, dir: &Path) -> bool {
        match std::fs::read_dir(dir) {
            Ok(mut d) => d.next().is_some(),
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
        }
    }

    fn id_named(&self, id: u32) -> bool {
        let mut buf = vec![0 as libc::c_char; 16 * 1024];
        // SAFETY: the reentrant lookups write into structs and a buffer we
        // own, alive for each call.
        unsafe {
            let mut pw: libc::passwd = std::mem::zeroed();
            let mut pr: *mut libc::passwd = std::ptr::null_mut();
            let e = libc::getpwuid_r(id, &mut pw, buf.as_mut_ptr(), buf.len(), &mut pr);
            if e != 0 || !pr.is_null() {
                return true; // named, or unknown: keep it out
            }
            let mut gr: libc::group = std::mem::zeroed();
            let mut gp: *mut libc::group = std::ptr::null_mut();
            let e = libc::getgrgid_r(id, &mut gr, buf.as_mut_ptr(), buf.len(), &mut gp);
            e != 0 || !gp.is_null()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::{BTreeSet, HashMap};

    #[derive(Default)]
    struct Fake {
        live_units: BTreeSet<String>,
        pids: RefCell<HashMap<u32, Vec<i32>>>,
        unkillable: BTreeSet<u32>,
        paths: BTreeSet<PathBuf>,
        named: BTreeSet<u32>,
        owners: HashMap<PathBuf, (u32, u32)>,
        any_unit: bool,
        jail_entries: bool,
    }

    impl VmProbe for Fake {
        fn unit_live(&self, unit: &str) -> bool {
            self.live_units.contains(unit)
        }
        fn pids(&self, uid: u32) -> Vec<i32> {
            self.pids.borrow().get(&uid).cloned().unwrap_or_default()
        }
        fn kill(&self, _pid: i32, uid: u32) {
            if !self.unkillable.contains(&uid) {
                self.pids.borrow_mut().remove(&uid);
            }
        }
        fn exists(&self, path: &Path) -> bool {
            self.paths.contains(path)
        }
        fn id_named(&self, id: u32) -> bool {
            self.named.contains(&id)
        }
        fn owner(&self, path: &Path) -> Option<(u32, u32)> {
            self.owners.get(path).copied()
        }
        fn any_vm_unit_loaded(&self) -> bool {
            self.any_unit
        }
        fn has_entries(&self, _dir: &Path) -> bool {
            self.jail_entries
        }
    }

    #[test]
    fn a_lost_file_never_hands_out_a_live_vms_ids() {
        let r = small();
        let dir = std::env::temp_dir().join(format!("k2-vmlease-lost-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(LEASE_FILE);
        let mut p = Fake::default();
        let mut f = VmLeaseFile::default();
        let (_, live) = lease(&mut f, &r, base(), "a-g1", 1, &p).unwrap();
        write_leases(&path, &f).unwrap();
        // Its VM runs: a unit is loaded, the jail is there, the VMM and the
        // worker run as its uids. Then the file is deleted.
        p.any_unit = true;
        p.jail_entries = true;
        p.pids.borrow_mut().insert(live.vmm, vec![10]);
        p.pids.borrow_mut().insert(live.worker, vec![11]);
        p.unkillable = [live.vmm, live.worker].into();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(read_leases_checked(&path, base(), &p).unwrap_err().code, VM_LEASES_LOST);
        // Even read without the check (an empty set), the next lease skips
        // the index whose uids still run.
        let mut empty = VmLeaseFile::default();
        let (i, ids) = lease(&mut empty, &r, base(), "b-g1", 2, &p).unwrap();
        assert_ne!(i, 0);
        assert_ne!(ids, live);
        // With no VM anywhere, a missing file is simply empty.
        let quiet = Fake::default();
        assert_eq!(read_leases_checked(&path, base(), &quiet).unwrap(), VmLeaseFile::default());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_kept_file_still_owned_by_the_ids_holds_the_index() {
        let r = small();
        let mut f = VmLeaseFile::default();
        let mut p = Fake::default();
        let (_, ids) = lease(&mut f, &r, base(), "a-g1", 1, &p).unwrap();
        let cache = PathBuf::from("/srv/k2-vm/caches/acct-1/0123456789abcdef/cargo.ext4");
        assert!(set_kept(&mut f, "a-g1", vec![(cache.clone(), 2048)]));
        assert_eq!(f.live("a-g1").unwrap().1.kept_sized(), vec![(cache.clone(), 2048)]);
        release(&mut f, "a-g1");
        for (uid, gid) in [(ids.vmm, 0), (ids.worker, 0), (0, ids.gid)] {
            p.owners.insert(cache.clone(), (uid, gid));
            f.cursor = 0;
            for k in ["b-g1", "c-g1", "d-g1"] {
                let _ = lease(&mut f, &r, base(), k, 2, &p);
            }
            assert!(f.leases[&0].held.as_deref().unwrap().contains("kept file"), "{uid}/{gid}");
            assert_eq!(f.leases[&0].key, "a-g1");
            for k in ["b-g1", "c-g1", "d-g1"] {
                release(&mut f, k);
            }
        }
        // Given back to root: the index is free again.
        p.owners.insert(cache, (0, 0));
        f.cursor = 0;
        assert_eq!(lease(&mut f, &r, base(), "e-g1", 3, &p).unwrap(), (0, ids));
    }

    fn small() -> VmIdRange {
        VmIdRange {
            first: 2_000_000_000,
            slots: 4,
        }
    }
    fn base() -> &'static Path {
        Path::new("/srv/k2-vm/jail")
    }

    #[test]
    fn every_vm_gets_three_ids_no_other_vm_has() {
        let r = VmIdRange::default();
        r.check().unwrap();
        let mut seen = BTreeSet::new();
        for i in [0, 1, 2, 77, r.slots - 1] {
            let ids = r.ids(i);
            assert!(ids.vmm != ids.worker && ids.worker != ids.gid && ids.vmm != ids.gid);
            for id in [ids.vmm, ids.worker, ids.gid] {
                assert!(r.contains(id));
                assert!(seen.insert(id), "id {id} shared");
                assert!(id <= i32::MAX as u32);
            }
        }
        assert!(!r.contains(r.first - 1) && !r.contains(r.first + r.slots * IDS_PER_VM));
        // Far from the tenant range.
        assert!(!r.contains(k2_node_proto::share::TENANT_UID_LAST));
    }

    #[test]
    fn bad_ranges_are_refused() {
        for r in [
            VmIdRange { first: 1000, slots: 10 },
            VmIdRange {
                first: 2_000_000_000,
                slots: 1,
            },
            VmIdRange {
                first: 2_147_000_000,
                slots: 1_000_000,
            },
        ] {
            assert_eq!(r.check().unwrap_err().code, VM_IDS_BAD_RANGE, "{r:?}");
        }
    }

    #[test]
    fn two_live_leases_never_share_an_id() {
        let mut f = VmLeaseFile::default();
        let p = Fake::default();
        let (i1, a) = lease(&mut f, &small(), base(), "k1-g1", 1, &p).unwrap();
        let (i2, b) = lease(&mut f, &small(), base(), "k2-g1", 2, &p).unwrap();
        assert_ne!(i1, i2);
        let ids: BTreeSet<u32> = [a.vmm, a.worker, a.gid, b.vmm, b.worker, b.gid].into();
        assert_eq!(ids.len(), 6);
    }

    #[test]
    fn a_key_has_at_most_one_vm() {
        let mut f = VmLeaseFile::default();
        let mut p = Fake::default();
        lease(&mut f, &small(), base(), "k1-g1", 1, &p).unwrap();
        assert_eq!(lease(&mut f, &small(), base(), "k1-g1", 2, &p).unwrap_err().code, VM_KEY_IN_USE);
        // A loaded unit or a jail dir for the key, with no lease of ours.
        p.live_units.insert("k2vm-k9-g1.service".into());
        assert_eq!(lease(&mut f, &small(), base(), "k9-g1", 3, &p).unwrap_err().code, VM_KEY_IN_USE);
        p.live_units.clear();
        p.paths.insert(jail_dir(base(), "k8-g1"));
        assert_eq!(lease(&mut f, &small(), base(), "k8-g1", 4, &p).unwrap_err().code, VM_KEY_IN_USE);
        // A bad key never reaches a path.
        assert!(lease(&mut f, &small(), base(), "../x", 5, &p).is_err());
    }

    #[test]
    fn indices_go_round_and_come_back_only_proven_free() {
        let r = small();
        let mut f = VmLeaseFile::default();
        let mut p = Fake::default();
        let (i0, ids0) = lease(&mut f, &r, base(), "a-g1", 1, &p).unwrap();
        assert_eq!(i0, 0);
        release(&mut f, "a-g1").unwrap();
        // The cursor moves on: the next VM gets index 1, not 0 again.
        assert_eq!(lease(&mut f, &r, base(), "b-g1", 2, &p).unwrap().0, 1);
        assert_eq!(lease(&mut f, &r, base(), "c-g1", 3, &p).unwrap().0, 2);
        assert_eq!(lease(&mut f, &r, base(), "d-g1", 4, &p).unwrap().0, 3);
        // Round again: index 0 is released, but its jail is still there.
        p.paths.insert(jail_dir(base(), "a-g1"));
        assert_eq!(lease(&mut f, &r, base(), "e-g1", 5, &p).unwrap_err().code, VM_IDS_EXHAUSTED);
        assert!(f.leases[&0].held.as_deref().unwrap().contains("jail"));
        // Jail gone, but a process of its VMM uid that won't die.
        p.paths.clear();
        p.pids.borrow_mut().insert(ids0.vmm, vec![42]);
        p.unkillable.insert(ids0.vmm);
        assert_eq!(lease(&mut f, &r, base(), "e-g1", 6, &p).unwrap_err().code, VM_IDS_EXHAUSTED);
        assert!(f.leases[&0].held.as_deref().unwrap().contains("still runs"));
        // A leftover that does die is killed, and the index is free.
        p.unkillable.clear();
        let (i, ids) = lease(&mut f, &r, base(), "e-g1", 7, &p).unwrap();
        assert_eq!((i, ids), (0, ids0));
        assert!(p.pids(ids0.vmm).is_empty());
        assert_eq!(f.leases[&0].key, "e-g1");
        assert_eq!(f.leases[&0].held, None);
    }

    #[test]
    fn a_loaded_unit_or_a_named_id_keeps_an_index_out() {
        let r = small();
        let mut f = VmLeaseFile::default();
        let mut p = Fake::default();
        lease(&mut f, &r, base(), "a-g1", 1, &p).unwrap();
        release(&mut f, "a-g1");
        f.cursor = 0;
        p.live_units.insert("k2vm-a-g1.service".into());
        assert_eq!(lease(&mut f, &r, base(), "b-g1", 2, &p).unwrap().0, 1);
        // Index 2's gid is named in /etc/group: skipped.
        p.named.insert(r.ids(2).gid);
        assert_eq!(lease(&mut f, &r, base(), "c-g1", 3, &p).unwrap().0, 3);
    }

    #[test]
    fn the_system_probe_sees_named_ids() {
        // root (0) is named everywhere; an id deep in the default range isn't.
        assert!(SystemVmProbe.id_named(0));
        assert!(!SystemVmProbe.id_named(DEFAULT_FIRST + 12_345));
        assert!(SystemVmProbe.exists(Path::new("/")));
        assert!(!SystemVmProbe.exists(Path::new("/nonexistent-k2-vm-jail")));
    }

    #[test]
    fn the_file_round_trips_strictly() {
        let mut f = VmLeaseFile::default();
        lease(&mut f, &small(), base(), "a-g1", 1, &Fake::default()).unwrap();
        let dir = std::env::temp_dir().join(format!("k2-vmlease-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join(LEASE_FILE);
        write_leases(&p, &f).unwrap();
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(read_leases(&p).unwrap(), f);
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&p).unwrap()).unwrap();
        v["leases"]["0"]["uid"] = serde_json::json!(0);
        std::fs::write(&p, serde_json::to_vec(&v).unwrap()).unwrap();
        assert!(read_leases(&p).is_err(), "unknown fields refused");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
