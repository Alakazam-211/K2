//! `k5 doc new x.dxf` with the CAD core's hooks built in (0.47.6: the
//! `cad-hooks` feature is a default of this crate, so a plain build has
//! them). A temp store, no daemon runtime: the hook `doc new` asks
//! for (`core_hooks::for_path`), the bytes it writes, and the file opened as
//! the runtime opens it (`open_blob_file` with `blob_packs::pack_for`).

use std::collections::BTreeMap;
use std::sync::Arc;

use k2_mpc_base::blob::{BlobConfig, BlobStore};
use k2_mpc_base::session::{AuditEvent, Host, Participant, Rights, SessionManager};
use k2_mpc_base::store::{DocKey, DocStore, StoreSettings};

use super::core_hooks::{self, EmptyDocOpts, RenderFormat, RenderOpts, Rendered};

struct Editors;

impl Host for Editors {
    fn rights(&self, _: &Participant, _: &DocKey) -> Rights {
        Rights::editor()
    }
    fn now_ms(&self) -> u64 {
        super::host::now_ms()
    }
    fn on_event(&self, _: &AuditEvent) {}
}

struct Dir(std::path::PathBuf);

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn doc_new_dxf_makes_a_drawing_that_opens_as_a_live_cad_doc() {
    let _m = super::cores::tests::mirror_lock();
    super::cores::tests::all_off();
    super::cores::set_for_test("cad", true);

    // The hook `doc new` asks for: the CAD core's, in a plain build.
    let hook = core_hooks::for_path("site/plan.dxf").expect("a .dxf has the CAD core's hooks in a default build");
    assert_eq!(hook.core(), k2_core::docs_cores::CAD);
    assert!(core_hooks::rendered_types().contains(&".dxf".to_string()), "{:?}", core_hooks::rendered_types());

    // What it writes: the pack's template, not 0 bytes (and not the test
    // stand-in, which writes no layers).
    let options: BTreeMap<String, String> = [("units".to_string(), "mm".to_string()), ("layers".to_string(), "WALLS:1".to_string())].into();
    let bytes = hook.empty_doc(&EmptyDocOpts { ext: "dxf".into(), name: "plan.dxf".into(), options }).expect("the empty drawing");
    assert!(!bytes.is_empty(), "doc new x.dxf writes a drawing, not an empty file");
    let text = std::str::from_utf8(&bytes).expect("a DXF is text");
    assert!(text.contains("SECTION") && text.trim_end().ends_with("EOF"), "a DXF: {text}");
    assert!(text.contains("WALLS"), "the pack's own template, with the layer asked for");

    // The file opens as a live CAD doc, the way the runtime opens it.
    let dir = Dir(std::env::temp_dir().join(format!("k2-cad-new-{}", uuid::Uuid::new_v4().simple())));
    let ws = dir.0.join("ws");
    std::fs::create_dir_all(&ws).expect("workspace");
    let ws = dunce::canonicalize(&ws).expect("canonical");
    let file = ws.join("plan.dxf");
    std::fs::write(&file, &bytes).expect("the new file");
    let store = Arc::new(DocStore::open(dir.0.join("docs.redb")).expect("store"));
    let blobs = Arc::new(BlobStore::open(store.clone(), dir.0.join("blobs"), BlobConfig::default(), Arc::new(|| 1_000_000)).expect("blobs"));
    let mgr = SessionManager::new(store, Arc::new(Editors), super::kit_config(256 << 20, StoreSettings::DEFAULT)).with_blob_store(blobs);
    assert_eq!(super::blob_packs::kind_of("plan.dxf"), super::blob_packs::BlobKind::Dxf, "the CAD core's kind");
    let pack = super::blob_packs::pack_for("plan.dxf");
    assert!(pack.index_spec().is_some(), "the CAD pack indexes a drawing");
    let key = DocKey { space: format!("ws-cad-new-{}", uuid::Uuid::new_v4().simple()), path: "plan.dxf".into() };
    let s = mgr.open_blob_file(pack, &key, &file, &ws).expect("the new drawing opens as a live doc");
    if let Some(job) = s.index_job(None).expect("index_job") {
        job.run().expect("the CAD pack reads the new drawing");
    }
    assert!(s.status().is_ok(), "a live doc");

    // And `doc view` draws it.
    let svg = hook
        .render(&bytes, &RenderOpts { format: RenderFormat::Svg, region: None, layers: vec![], max_px: 800, version: 1 })
        .expect("the new drawing draws");
    assert!(matches!(&svg, Rendered::Svg(s) if s.trim_start().starts_with("<svg")), "{svg:?}");
    assert!(core_hooks::check_rendered(&svg).is_ok());
    super::cores::tests::all_off();
}
