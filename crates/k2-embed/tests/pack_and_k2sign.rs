//! End-to-end CLI round-trip and `scripts/k2sign/k2sign.py` compatibility tests
//! for `k2-embed-pack` (runs on Linux and macOS without needing Apple codesign).

use std::fs;
use std::path::PathBuf;
use std::process::Command;

use k2_embed::macho::{
    CPU_SUBTYPE_ARM64_ALL, CPU_SUBTYPE_X86_64_ALL, CPU_TYPE_ARM64, CPU_TYPE_X86_64,
    LC_CODE_SIGNATURE, LC_DATA_IN_CODE, LC_DYLD_CHAINED_FIXUPS, LC_DYLD_EXPORTS_TRIE,
    LC_DYSYMTAB, LC_FUNCTION_STARTS, LC_MAIN, LC_SEGMENT_64, LC_SYMTAB, LC_UUID,
    MACH_HEADER_64_SIZE, MH_EXECUTE, MH_MAGIC_64, PAGE_SIZE_ARM64, PAGE_SIZE_X86_64,
    SECTION_64_SIZE, SEGMENT_COMMAND_64_SIZE,
};

fn put_u32(b: &mut [u8], off: usize, v: u32) {
    b[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

fn put_u64(b: &mut [u8], off: usize, v: u64) {
    b[off..off + 8].copy_from_slice(&v.to_le_bytes());
}

fn fixed16(s: &str) -> [u8; 16] {
    let mut a = [0u8; 16];
    let n = s.len().min(16);
    a[..n].copy_from_slice(&s.as_bytes()[..n]);
    a
}

fn make_seg(
    name: &str,
    vmaddr: u64,
    vmsize: u64,
    fileoff: u64,
    filesize: u64,
    prot: u32,
    sects: &[(&str, u64, u64, u32)],
) -> Vec<u8> {
    let mut c = vec![0u8; SEGMENT_COMMAND_64_SIZE + sects.len() * SECTION_64_SIZE];
    let clen = c.len() as u32;
    put_u32(&mut c, 0, LC_SEGMENT_64);
    put_u32(&mut c, 4, clen);
    c[8..24].copy_from_slice(&fixed16(name));
    put_u64(&mut c, 24, vmaddr);
    put_u64(&mut c, 32, vmsize);
    put_u64(&mut c, 40, fileoff);
    put_u64(&mut c, 48, filesize);
    put_u32(&mut c, 56, prot);
    put_u32(&mut c, 60, prot);
    put_u32(&mut c, 64, sects.len() as u32);
    for (i, &(sname, addr, sz, off)) in sects.iter().enumerate() {
        let base = SEGMENT_COMMAND_64_SIZE + i * SECTION_64_SIZE;
        c[base..base + 16].copy_from_slice(&fixed16(sname));
        c[base + 16..base + 32].copy_from_slice(&fixed16(name));
        put_u64(&mut c, base + 32, addr);
        put_u64(&mut c, base + 40, sz);
        put_u32(&mut c, base + 48, off);
        put_u32(&mut c, base + 52, 4);
    }
    c
}

fn make_le_data(cmd: u32, off: u32, sz: u32) -> Vec<u8> {
    let mut c = vec![0u8; 16];
    put_u32(&mut c, 0, cmd);
    put_u32(&mut c, 4, 16);
    put_u32(&mut c, 8, off);
    put_u32(&mut c, 12, sz);
    c
}

fn build_fixture_macho(cputype: u32, cpusubtype: u32, tag: u8) -> Vec<u8> {
    let page = if cputype == CPU_TYPE_ARM64 { PAGE_SIZE_ARM64 } else { PAGE_SIZE_X86_64 };
    let text_off = 0x1000u32.min((page / 2) as u32);
    let data_off = page;
    let le_off = page * 2;

    let mut le = vec![0u8; 256];
    put_u32(&mut le, 0, 0);
    put_u32(&mut le, 4, 32);
    put_u32(&mut le, 32, 4);
    le[64..96].fill(0x10 ^ tag);
    le[96..112].fill(0x20 ^ tag);
    le[112..144].fill(0x30 ^ tag);
    le[144..160].fill(0x40 ^ tag);
    le[160..224].fill(b'a');

    // Append mock LC_CODE_SIGNATURE bytes at end of __LINKEDIT.
    let sig_off = (le_off + 256) as u32;
    let sig_sz = 256u32;
    let mut sig = vec![0x77 ^ tag; sig_sz as usize];
    sig[0..4].copy_from_slice(&0xFADE_0CC0u32.to_be_bytes());
    le.extend_from_slice(&sig);

    let le_vmsize = (le.len() as u64).div_ceil(page) * page;
    let mut cmds = vec![
        make_seg("__PAGEZERO", 0, 0x1_0000_0000, 0, 0, 0, &[]),
        make_seg(
            "__TEXT",
            0x1_0000_0000,
            page,
            0,
            page,
            5,
            &[("__text", 0x1_0000_0000 + text_off as u64, 64, text_off)],
        ),
        make_seg(
            "__DATA_CONST",
            0x1_0000_0000 + page,
            page,
            data_off,
            page,
            3,
            &[("__got", 0x1_0000_0000 + page, 32, data_off as u32)],
        ),
        make_seg("__LINKEDIT", 0x1_0000_0000 + page * 2, le_vmsize, le_off, le.len() as u64, 1, &[]),
        make_le_data(LC_DYLD_CHAINED_FIXUPS, le_off as u32, 64),
        make_le_data(LC_DYLD_EXPORTS_TRIE, (le_off + 64) as u32, 32),
        make_le_data(LC_FUNCTION_STARTS, (le_off + 96) as u32, 16),
        make_le_data(LC_DATA_IN_CODE, (le_off + 112) as u32, 0),
    ];

    let mut sym = vec![0u8; 24];
    put_u32(&mut sym, 0, LC_SYMTAB);
    put_u32(&mut sym, 4, 24);
    put_u32(&mut sym, 8, (le_off + 112) as u32);
    put_u32(&mut sym, 12, 2);
    put_u32(&mut sym, 16, (le_off + 160) as u32);
    put_u32(&mut sym, 20, 64);
    cmds.push(sym);

    let mut dysym = vec![0u8; 80];
    put_u32(&mut dysym, 0, LC_DYSYMTAB);
    put_u32(&mut dysym, 4, 80);
    put_u32(&mut dysym, 56, (le_off + 144) as u32);
    put_u32(&mut dysym, 60, 4);
    cmds.push(dysym);

    let mut main_cmd = vec![0u8; 24];
    put_u32(&mut main_cmd, 0, LC_MAIN);
    put_u32(&mut main_cmd, 4, 24);
    put_u64(&mut main_cmd, 8, text_off as u64);
    cmds.push(main_cmd);

    let mut uuid = vec![tag; 24];
    put_u32(&mut uuid, 0, LC_UUID);
    put_u32(&mut uuid, 4, 24);
    cmds.push(uuid);

    cmds.push(make_le_data(LC_CODE_SIGNATURE, sig_off, sig_sz));

    let sizeofcmds: usize = cmds.iter().map(|c| c.len()).sum();
    let mut file = vec![0u8; le_off as usize];
    put_u32(&mut file, 0, MH_MAGIC_64);
    put_u32(&mut file, 4, cputype);
    put_u32(&mut file, 8, cpusubtype);
    put_u32(&mut file, 12, MH_EXECUTE);
    put_u32(&mut file, 16, cmds.len() as u32);
    put_u32(&mut file, 20, sizeofcmds as u32);
    put_u32(&mut file, 24, 0x0020_0085);

    let mut pos = MACH_HEADER_64_SIZE;
    for c in cmds {
        file[pos..pos + c.len()].copy_from_slice(&c);
        pos += c.len();
    }
    file[text_off as usize..text_off as usize + 64].fill(0x90 ^ tag);
    file.extend_from_slice(&le);
    file
}

/// Simulate `codesign -s - --force` by appending a 16-byte LC_CODE_SIGNATURE
/// load command into the reserved header padding and appending a 256-byte
/// signature blob at the end of `__LINKEDIT`.
fn simulate_adhoc_codesign(macho: &mut Vec<u8>, page: u64) {
    let ncmds = u32::from_le_bytes(macho[16..20].try_into().unwrap());
    let sizeofcmds = u32::from_le_bytes(macho[20..24].try_into().unwrap()) as usize;

    // Locate __LINKEDIT and grow filesize/vmsize by 256 bytes.
    let mut off = MACH_HEADER_64_SIZE;
    let mut le_cmd_off = None;
    for _ in 0..ncmds {
        let cmd = u32::from_le_bytes(macho[off..off + 4].try_into().unwrap());
        let sz = u32::from_le_bytes(macho[off + 4..off + 8].try_into().unwrap()) as usize;
        if cmd == LC_SEGMENT_64 && macho[off + 8..off + 18] == *b"__LINKEDIT" {
            le_cmd_off = Some(off);
        }
        off += sz;
    }
    let le_off = le_cmd_off.expect("__LINKEDIT present");
    let sig_dataoff = macho.len() as u32;
    let sig_datasize = 256u32;

    let old_fsize = u64::from_le_bytes(macho[le_off + 48..le_off + 56].try_into().unwrap());
    let new_fsize = old_fsize + sig_datasize as u64;
    let new_vmsize = new_fsize.div_ceil(page) * page;
    put_u64(macho, le_off + 32, new_vmsize);
    put_u64(macho, le_off + 48, new_fsize);

    // Append LC_CODE_SIGNATURE into header padding.
    let cmd_pos = MACH_HEADER_64_SIZE + sizeofcmds;
    assert!(macho[cmd_pos..cmd_pos + 16].iter().all(|&b| b == 0), "header padding must be zero");
    let sig_cmd = make_le_data(LC_CODE_SIGNATURE, sig_dataoff, sig_datasize);
    macho[cmd_pos..cmd_pos + 16].copy_from_slice(&sig_cmd);
    put_u32(macho, 16, ncmds + 1);
    put_u32(macho, 20, (sizeofcmds + 16) as u32);

    let mut sig_blob = vec![0xCCu8; sig_datasize as usize];
    sig_blob[0..4].copy_from_slice(&0xFADE_0CC0u32.to_be_bytes());
    macho.extend_from_slice(&sig_blob);
}

#[test]
fn cli_pack_verify_and_k2sign_embedded_signed_machos_compat() {
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_k2-embed-pack"));
    let repo_root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .to_path_buf();
    let k2sign_py = repo_root.join("scripts/k2sign/k2sign.py");
    assert!(k2sign_py.is_file(), "expected {}", k2sign_py.display());

    let work = std::env::temp_dir().join(format!("k2-embed-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&work);
    fs::create_dir_all(&work).unwrap();

    for (arch_name, cputype, subtype, page) in [
        ("arm64", CPU_TYPE_ARM64, CPU_SUBTYPE_ARM64_ALL, PAGE_SIZE_ARM64),
        ("x86_64", CPU_TYPE_X86_64, CPU_SUBTYPE_X86_64_ALL, PAGE_SIZE_X86_64),
    ] {
        let daemon_path = work.join(format!("daemon-{arch_name}"));
        let ptyd_path = work.join(format!("ptyd-{arch_name}"));
        let export_path = work.join(format!("export-{arch_name}"));
        let out_path = work.join(format!("packed-{arch_name}"));

        let daemon = build_fixture_macho(cputype, subtype, 0x01);
        let ptyd = build_fixture_macho(cputype, subtype, 0x11);
        let export = build_fixture_macho(cputype, subtype, 0x22);
        fs::write(&daemon_path, &daemon).unwrap();
        fs::write(&ptyd_path, &ptyd).unwrap();
        fs::write(&export_path, &export).unwrap();

        let status = Command::new(&bin)
            .args([
                "pack",
                "--daemon",
                daemon_path.to_str().unwrap(),
                "--ptyd",
                ptyd_path.to_str().unwrap(),
                "--export",
                export_path.to_str().unwrap(),
                "--out",
                out_path.to_str().unwrap(),
            ])
            .status()
            .expect("run k2-embed-pack pack");
        assert!(status.success(), "pack failed for {arch_name}");

        // Without re-sign, --require-codesign must fail.
        let no_cs = Command::new(&bin)
            .args(["verify", "--daemon", out_path.to_str().unwrap(), "--require-codesign"])
            .status()
            .expect("verify without codesign");
        assert!(!no_cs.success(), "must fail --require-codesign before re-sign");

        // Simulate `codesign -s - --force` and verify with --require-codesign.
        let mut packed = fs::read(&out_path).unwrap();
        simulate_adhoc_codesign(&mut packed, page);
        fs::write(&out_path, &packed).unwrap();

        let ok = Command::new(&bin)
            .args([
                "verify",
                "--daemon",
                out_path.to_str().unwrap(),
                "--ptyd",
                ptyd_path.to_str().unwrap(),
                "--export",
                export_path.to_str().unwrap(),
                "--require-codesign",
            ])
            .status()
            .expect("verify with codesign");
        assert!(ok.success(), "verify after simulated codesign failed for {arch_name}");

        // Verify scripts/k2sign/k2sign.py's embedded_signed_machos() extracts BOTH
        // helpers byte-for-byte with matching CPU, subtype, and SHA-256!
        let py_check = Command::new("python3")
            .args([
                "-I",
                "-c",
                r#"
import importlib.util, sys
spec = importlib.util.spec_from_file_location("k2sign", sys.argv[1])
mod = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mod)
packed = open(sys.argv[2], "rb").read()
ptyd = open(sys.argv[3], "rb").read()
exp = open(sys.argv[4], "rb").read()
arch = sys.argv[5]
cpu = mod.MACHO_CPU[arch]
assert mod.macho_cpu(packed, 0, cpu), f"outer macho_cpu failed for {arch}"
found = mod.embedded_signed_machos(packed)
assert len(found) == 2, f"expected 2 embedded machos, got {len(found)}"
blobs = [b for (_, _, b) in found]
assert ptyd in blobs, "k2sign did not extract exact k2-ptyd bytes"
assert exp in blobs, "k2sign did not extract exact k2-export bytes"
for fcpu, fsub, _ in found:
    assert fcpu == cpu and (fsub & mod.MACHO_SUBTYPE_MASK) == mod.MACHO_SUBTYPE[cpu]
"#,
                k2sign_py.to_str().unwrap(),
                out_path.to_str().unwrap(),
                ptyd_path.to_str().unwrap(),
                export_path.to_str().unwrap(),
                arch_name,
            ])
            .output()
            .expect("run python3 k2sign check");
        assert!(
            py_check.status.success(),
            "k2sign.py compatibility check failed for {arch_name}:\nstdout: {}\nstderr: {}",
            String::from_utf8_lossy(&py_check.stdout),
            String::from_utf8_lossy(&py_check.stderr)
        );

        // Corruption bite: flip 1 byte inside packed payload -> verify must fail loudly.
        let bad_path = work.join(format!("corrupt-{arch_name}"));
        let mut corrupt = packed.clone();
        let mid = corrupt.len() / 2;
        corrupt[mid] ^= 0x01;
        fs::write(&bad_path, &corrupt).unwrap();
        let bad = Command::new(&bin)
            .args(["verify", "--daemon", bad_path.to_str().unwrap()])
            .status()
            .expect("verify corrupt");
        assert!(!bad.success(), "corrupted packed daemon must fail verification");
    }

    let _ = fs::remove_dir_all(&work);
}
