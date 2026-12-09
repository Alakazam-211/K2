//! A whole DWG file read from any bytes, in the order a drawing's read takes it: the container,
//! its version, the object map, the objects, the class list and the header sections, then every
//! object in the map (its head, and its read by its kind through `object::object`: every field
//! the reader decodes, or what it keeps whole; an entity's handle stream to its end too). A typed
//! refusal is an answer; a panic, an overflow, a hang or a runaway allocation is a finding.
#![no_main]

use dwg_format::entities::entity_ends;
use dwg_format::frame::Ver;
use dwg_format::object::object;
use dwg_format::{classes, header, objects, read_container, read_section, Limits};
use libfuzzer_sys::fuzz_target;

fn read(bytes: &[u8]) {
    let limits = Limits::default();
    let Ok(c) = read_container(bytes, &limits) else {
        return;
    };
    // every section the map names, each page checked and decompressed
    for s in &c.sections {
        let _ = read_section(bytes, &c, &s.name, &limits);
    }
    let Ok(ver) = Ver::of(&c.version) else {
        return;
    };
    if let Ok(h) = read_section(bytes, &c, "AcDb:Header", &limits) {
        let _ = header::header(&h, ver, c.maintenance);
    }
    if let Ok(t) = read_section(bytes, &c, "AcDb:Template", &limits) {
        let _ = header::measurement(&t);
    }
    let cls = read_section(bytes, &c, "AcDb:Classes", &limits)
        .and_then(|s| classes::classes(&s, &c.version, c.maintenance))
        .unwrap_or_default();
    let (Ok(map), Ok(objs)) = (
        read_section(bytes, &c, "AcDb:Handles", &limits),
        read_section(bytes, &c, "AcDb:AcDbObjects", &limits),
    ) else {
        return;
    };
    let Ok(entries) = objects::object_map(&map, &limits) else {
        return;
    };
    for e in &entries {
        let _ = objects::object_head(&objs, e.location, &c.version);
        // the object by its kind, every field the reader decodes
        let _ = object(&objs, e.location, ver, &cls);
        // an entity's handle stream to its end too
        let _ = entity_ends(&objs, e.location, ver, &cls);
    }
}

fuzz_target!(|data: &[u8]| read(data));
