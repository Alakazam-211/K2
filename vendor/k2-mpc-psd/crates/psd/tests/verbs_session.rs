//! The layer verbs inside the kit, through the pack's runner (`command::run`) on a file on disk:
//! each verb makes one new version by its caller with its verb log, the version read is kept, a
//! dry run stores nothing, a batch is one version, refusals are typed; claims refuse another
//! agent's verb naming the holder; two agents' calls from one version both land, the second on
//! the first's output; a call made on an older version runs again on the newer one unless a save
//! since changed a layer it reads or writes, and is then held, naming the call, its agent and the
//! layers it read and wrote; across another program's save it is held too.
//!
//! Plants (`PSD_VERB_PLANT`, `k2_mpc_psd::mutant`): `in-place` is caught by
//! `every_verb_makes_a_new_version_by_its_caller` (`layer opacity` makes no version of its own),
//! `claim-ignored` by
//! `a_claim_refuses_another_agents_verb`, `parallel-runs` by `two_agents_one_version_both_land`,
//! `verb-log-skipped` by `a_verbs_arguments_read_back_from_its_versions_verb_log` (the first
//! call's version has no log in the kit), `verb-log-on-refusal` by
//! `a_refused_verb_records_no_verb_log` (the first refusal leaves a log on the version it ran on),
//! `digest-skipped` by `every_verbs_longest_call_keeps_a_log_within_the_kits_limit` (a raw pixel
//! payload puts the log over the limit).
//!
//! The verb log in the kit: a verb's arguments read back for its version (pixel payloads as
//! their digest record), a person's save has none, a purge and an erasure remove it, a refusal
//! records none; a large pixels call keeps its log with the samples digested, every verb's longest
//! call keeps a log within the kit's limit, and calls whose log would be over it are refused
//! before running.

mod kit;
mod support;

use k2_mpc_base::parity::Registry;
use k2_mpc_base::session::{ParticipantKind, SessionError};
use k2_mpc_base::store::{LoggedCall, VerbLog, VERB_LOG_MAX_BYTES};
use k2_mpc_base::tools::ToolOptions;
use k2_mpc_psd::command::{self, log_bytes, logged_argv, HeldWhy, Outcome, Run, BULK_ARG_BYTES};
use k2_mpc_psd::verbs::{base64, Verb, PIXEL_CHANNELS_MAX};
use k2_mpc_psd::PsdPack;
use photocraft_psd::{testgen, ColorMode, Compression, LayerSpec, PixelData, PsdBuilder, Version};

use kit::*;
use support::{psd_file, Lay};

/// A layered 8-bit RGB file with groups, masks and one layer per blend mode (top to bottom at the
/// root: `unknown blend`, the blend modes, `Outer` holding `In outer` and `Inner`, `Wide`,
/// `Empty`, `Neg offset`, `Background`).
fn layered() -> Vec<u8> {
    testgen::layered(Version::Psd, ColorMode::Rgb, 8, Compression::Rle)
        .to_bytes()
        .expect("generated files serialize")
}

fn landed(o: &Outcome) -> Option<u64> {
    match o {
        Outcome::Ran { output, .. } => output.version_made(),
        _ => None,
    }
}

#[test]
fn the_kit_lists_every_verb() {
    let r = Registry::for_blob_pack(&PsdPack).expect("the registry takes the pack's verbs");
    for v in Verb::ALL {
        assert!(r.get(v.name()).is_some(), "{} is listed", v.name());
    }
}

#[test]
fn every_verb_makes_a_new_version_by_its_caller() {
    planted(every_verb);
}

fn every_verb() {
    let f = fx("every");
    let bytes = layered();
    let s = f.open_file("art.psd", &bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let wide = key_of(&s, "Wide");
    claim(&s, bot, &wide);
    let b = node(&s, &wide).bounds.expect("Wide has bounds");
    let (w, h) = ((b.right - b.left) as usize, (b.bottom - b.top) as usize);
    let zeros = base64(&vec![0x5a; w * h]);
    let rgb = base64(&vec![0x11; w * h * 3]);
    let calls: Vec<Vec<String>> = vec![
        argv(&["layer", "unhide", &wide]),
        argv(&["layer", "hide", &wide]),
        argv(&["layer", "rename", &wide, "--", "renamed \u{e9}"]),
        argv(&["layer", "opacity", &wide, "50%"]),
        argv(&["layer", "blend", &wide, "screen"]),
        argv(&["layer", "raise", &wide]),
        argv(&["layer", "lower", &wide]),
        argv(&["layer", "reorder", &wide, "--top"]),
        argv(&["layer", "move", &wide, "--by", "3,-2"]),
        argv(&[
            "layer",
            "pixels",
            &wide,
            "--channel",
            "0",
            "--samples",
            &zeros,
        ]),
        argv(&["layer", "pixels", &wide, "--rgb", &rgb]),
    ];
    let mut seen = Vec::new();
    for call in &calls {
        let verb = Verb::split(call).expect("a layer verb").0;
        let base = head(&s);
        let before = sha(&bytes_at(&s, ann, base));
        let was = node(&s, &wide);
        let o = run_on(&s, bot, base, std::slice::from_ref(call));
        let Outcome::Ran { output, log } = &o else {
            panic!("{}: not run: {}", verb.name(), outcome(&o));
        };
        let v = output
            .version_made()
            .unwrap_or_else(|| panic!("{}: no version: {}", verb.name(), outcome(&o)));
        assert_eq!(v, base + 1, "{}: one new version", verb.name());
        let versions = s.versions(ann).unwrap();
        let (last_id, last) = versions.last().expect("versions");
        assert_eq!(*last_id, v);
        assert_eq!(
            (last.author.as_str(), last.verb.as_deref()),
            ("bot", Some(verb.name())),
            "{}: the version is the caller's, with its verb",
            verb.name()
        );
        assert_eq!(
            sha(&bytes_at(&s, ann, base)),
            before,
            "{}: the version read is kept as it was",
            verb.name()
        );
        let log = log.as_ref().expect("a verb log");
        assert_eq!(
            (log.version, log.agent.as_str(), log.base, log.ran_on),
            (v, "bot", base, base),
            "{}: the verb log",
            verb.name()
        );
        assert_eq!(
            log.argv(),
            vec![call.clone()],
            "{}: the log's call",
            verb.name()
        );
        assert!(
            log.calls[0].wrote.contains(&wide),
            "{}: the log names the layer written",
            verb.name()
        );
        let json = output.result().expect("a result").to_json();
        assert!(
            json.contains(&format!("\"word\":\"{}\"", verb.word())),
            "{}: the result's word: {json}",
            verb.name()
        );
        let now = node(&s, &wide);
        let changed = match verb {
            Verb::Hide => !now.visible,
            Verb::Unhide => now.visible,
            Verb::Rename => now.name == "renamed \u{e9}",
            Verb::Opacity => now.attrs.get("opacity").map(String::as_str) == Some("128"),
            Verb::Blend => now.attrs.get("blend").map(String::as_str) == Some("scrn"),
            Verb::Raise => now.order + 1 == was.order,
            Verb::Lower => now.order == was.order + 1,
            Verb::Reorder => now.order == 0,
            Verb::Move => now.bounds.map(|r| (r.left, r.top)) == Some((b.left + 3, b.top - 2)),
            Verb::Pixels => now.content_hash != was.content_hash,
        };
        assert!(changed, "{}: the index shows the change", verb.name());
        seen.push(verb.name());
    }
    // an agent's whole-file write stays refused
    let e = s
        .write_bytes(bot, &bytes, head(&s))
        .expect_err("an agent's whole-file write");
    assert_eq!(e, SessionError::AgentWriteRefused);
    println!("every_verb_makes_a_new_version_by_its_caller: {seen:?}");
}

#[test]
fn a_dry_run_stores_nothing_and_its_digest_is_what_the_real_run_stores() {
    let f = fx("dry");
    let s = f.open_file("art.psd", &layered());
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let wide = key_of(&s, "Wide");
    claim(&s, bot, &wide);
    let base = head(&s);
    let call = vec![argv(&["layer", "opacity", &wide, "77"])];
    let o = run_with(&s, bot, base, &call, &Run::new().dry_run(true));
    let Outcome::Ran { output, log } = &o else {
        panic!("not run: {}", outcome(&o));
    };
    assert_eq!(output.version_made(), None, "a dry run makes no version");
    assert!(log.is_none(), "and no verb log");
    assert_eq!(head(&s), base, "nothing stored");
    let json = output.result().expect("a result").to_json();
    let digest = json
        .split("\"after_digest\":\"")
        .nth(1)
        .and_then(|r| r.split('"').next())
        .expect("the preview's digest")
        .to_owned();
    let wrong = run_with(&s, bot, base, &call, &Run::new().expect("sha256:00"));
    assert_eq!(landed(&wrong), None, "another digest refuses");
    assert_eq!(head(&s), base);
    let real = run_with(&s, bot, base, &call, &Run::new().expect(digest.clone()));
    let v = landed(&real).unwrap_or_else(|| panic!("the real run: {}", outcome(&real)));
    assert_eq!(
        sha(&bytes_at(&s, bot, v)),
        digest,
        "it stores what the dry run previewed"
    );
}

#[test]
fn a_batch_is_one_version_with_its_calls() {
    let f = fx("batch");
    let s = f.open_file("art.psd", &layered());
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let (wide, empty) = (key_of(&s, "Wide"), key_of(&s, "Empty"));
    claim(&s, bot, &wide);
    claim(&s, bot, &empty);
    let base = head(&s);
    let calls = vec![
        argv(&["layer", "unhide", &wide]),
        argv(&["layer", "opacity", &empty, "10"]),
        argv(&["layer", "raise", &empty]),
    ];
    let o = run_on(&s, bot, base, &calls);
    let v = landed(&o).unwrap_or_else(|| panic!("the batch: {}", outcome(&o)));
    assert_eq!(v, base + 1, "one version");
    let versions = s.versions(bot).unwrap();
    let last = &versions.last().expect("versions").1;
    assert_eq!(last.verb.as_deref(), Some("batch"));
    assert_eq!(
        last.calls,
        vec!["layer unhide", "layer opacity", "layer raise"],
        "its calls, by verb"
    );
    let Outcome::Ran { log: Some(log), .. } = &o else {
        panic!("a verb log");
    };
    assert_eq!(log.argv(), calls, "the log holds every call");
    assert!(
        log.calls[2].wrote.contains(&wide),
        "the raise passes Wide, on the stage the calls before it made: {:?}",
        log.calls[2]
    );
    assert!(node(&s, &wide).visible);
    assert_eq!(
        node(&s, &empty).attrs.get("opacity").map(String::as_str),
        Some("10")
    );
}

#[test]
fn refusals_are_typed_and_write_nothing() {
    let f = fx("refuse");
    let s = f.open_file("art.psd", &layered());
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let names = ["Wide", "Empty", "Outer", "unknown blend"];
    let keys: Vec<String> = names.iter().map(|n| key_of(&s, n)).collect();
    for k in &keys {
        claim(&s, bot, k);
    }
    let (wide, empty, outer, top) = (&keys[0], &keys[1], &keys[2], &keys[3]);
    let cases: Vec<(Vec<String>, &str)> = vec![
        (argv(&["layer", "move", outer, "--by", "1,1"]), "PSD-E003"),
        (argv(&["layer", "move", empty, "--by", "1,1"]), "PSD-E003"),
        (
            argv(&[
                "layer",
                "pixels",
                outer,
                "--channel",
                "0",
                "--samples",
                "AA==",
            ]),
            "PSD-E003",
        ),
        (argv(&["layer", "blend", wide, "pass-through"]), "PSD-E003"),
        (argv(&["layer", "raise", top]), "PSD-E003"),
        (argv(&["layer", "hide", "@lyid:999999"]), "PSD-E001"),
        (
            argv(&[
                "layer",
                "pixels",
                wide,
                "--channel",
                "0",
                "--samples",
                "AA==",
            ]),
            "PSD-E005",
        ),
    ];
    let base = head(&s);
    for (call, want) in &cases {
        let o = run_on(&s, bot, base, std::slice::from_ref(call));
        let Outcome::Ran { output, .. } = &o else {
            panic!("{call:?}: not run: {}", outcome(&o));
        };
        assert_eq!(
            err_id(output).as_deref(),
            Some(*want),
            "{call:?}: {}",
            outcome(&o)
        );
        assert_eq!(output.version_made(), None, "{call:?}: no version");
        assert_eq!(head(&s), base, "{call:?}: nothing written");
    }
    // arguments that don't parse: a usage error, exit 2
    let o = run_on(&s, bot, base, &[argv(&["layer", "opacity", wide, "300"])]);
    let Outcome::Ran { output, .. } = &o else {
        panic!("not run: {}", outcome(&o));
    };
    assert_eq!(
        (output.exit, output.version_made()),
        (2, None),
        "a usage error"
    );
    println!(
        "refusals_are_typed_and_write_nothing: {} refusals",
        cases.len() + 1
    );
}

/// Claims: another agent's hold on a layer, or on a group holding it, refuses an agent's verb
/// naming the holder; an agent's verb on a layer it holds no claim on is refused; a hold on a
/// sibling a reorder moves past refuses it too. Plant `claim-ignored`: caught at the first
/// assert.
#[test]
fn a_claim_refuses_another_agents_verb() {
    planted(|| {
        let f = fx("claims");
        let s = f.open_file("art.psd", &layered());
        let atlas = f.join(&s, "atlas", ParticipantKind::Agent);
        let bea = f.join(&s, "bea", ParticipantKind::Agent);
        let ann = f.join(&s, "ann", ParticipantKind::Person);
        let (wide, empty) = (key_of(&s, "Wide"), key_of(&s, "Empty"));
        let (outer, inside) = (key_of(&s, "Outer"), key_of(&s, "In outer"));
        claim(&s, atlas, &wide);
        let base = head(&s);
        let o = run_on(&s, bea, base, &[argv(&["layer", "unhide", &wide])]);
        assert!(
            matches!(&o, Outcome::Claimed { layer, by, .. } if *layer == wide && by == "atlas"),
            "a layer another agent holds refuses the verb, naming the holder: {}",
            outcome(&o)
        );
        claim(&s, atlas, &outer);
        let o = run_on(&s, bea, base, &[argv(&["layer", "hide", &inside])]);
        assert!(
            matches!(&o, Outcome::Claimed { by, .. } if by == "atlas"),
            "a hold on a group reaches the layers in it: {}",
            outcome(&o)
        );
        let o = run_on(&s, bea, base, &[argv(&["layer", "hide", &empty])]);
        assert!(
            matches!(&o, Outcome::NotClaimed { layers } if *layers == vec![empty.clone()]),
            "an agent's verb needs its own claim: {}",
            outcome(&o)
        );
        claim(&s, bea, &empty);
        let o = run_on(&s, bea, base, &[argv(&["layer", "raise", &empty])]);
        assert!(
            matches!(&o, Outcome::Claimed { layer, by, .. } if *layer == wide && by == "atlas"),
            "a reorder past a held sibling is refused: {}",
            outcome(&o)
        );
        let o = run_on(&s, bea, base, &[argv(&["layer", "hide", &empty])]);
        assert_eq!(landed(&o), Some(base + 1), "its own layer: {}", outcome(&o));
        let o = run_on(&s, ann, head(&s), &[argv(&["layer", "unhide", &wide])]);
        assert!(
            landed(&o).is_some(),
            "a person's verb is never refused for a claim: {}",
            outcome(&o)
        );
    });
}

/// Two agents read one version and each calls on a layer of its own: both calls land, the
/// second on the first's output, and the final version has both edits. Plant `parallel-runs`
/// (each run edits the version it first saw): caught at the second call's assert.
#[test]
fn two_agents_one_version_both_land() {
    planted(|| {
        let f = fx("two");
        let s = f.open_file("art.psd", &layered());
        let atlas = f.join(&s, "atlas", ParticipantKind::Agent);
        let bea = f.join(&s, "bea", ParticipantKind::Agent);
        let (wide, empty) = (key_of(&s, "Wide"), key_of(&s, "Empty"));
        claim(&s, atlas, &wide);
        claim(&s, bea, &empty);
        let v = head(&s);
        let a = run_on(&s, atlas, v, &[argv(&["layer", "unhide", &wide])]);
        assert_eq!(landed(&a), Some(v + 1), "the first call: {}", outcome(&a));
        let b = run_on(&s, bea, v, &[argv(&["layer", "opacity", &empty, "10"])]);
        assert_eq!(
            landed(&b),
            Some(v + 2),
            "the second call, made on the same version, lands on the first's output: {}",
            outcome(&b)
        );
        assert!(
            node(&s, &wide).visible
                && node(&s, &empty).attrs.get("opacity").map(String::as_str) == Some("10"),
            "both edits are in the final version"
        );
        let Outcome::Ran { log: Some(log), .. } = &b else {
            panic!("a verb log");
        };
        assert_eq!(
            (log.base, log.ran_on),
            (v, v + 1),
            "the log: made on {v}, run on {}",
            v + 1
        );
    });
}

/// A call made on an older version: held when a save since changed a layer it reads (a reorder
/// relative to a neighbour a person changed), naming the call, its agent and the layers it read
/// and wrote; made on the newer version it lands; a save of a layer it neither reads nor writes
/// lets it run again on the newer version.
#[test]
fn a_call_made_on_an_older_version_is_held_when_a_save_changed_what_it_reads() {
    let f = fx("held");
    let s = f.open_file("art.psd", &layered());
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let (outer, wide, empty) = (key_of(&s, "Outer"), key_of(&s, "Wide"), key_of(&s, "Empty"));
    let background = key_of(&s, "Background");
    claim(&s, bot, &empty);
    let v = head(&s);
    let o = run_on(&s, ann, v, &[argv(&["layer", "hide", &outer])]);
    assert_eq!(
        landed(&o),
        Some(v + 1),
        "the person's change: {}",
        outcome(&o)
    );
    // Empty below Outer: it moves past Wide, and reads Outer, which the person changed
    let call = argv(&["layer", "reorder", &empty, "--below", &outer]);
    let o = run_on(&s, bot, v, std::slice::from_ref(&call));
    let Outcome::Held(held) = &o else {
        panic!("held: {}", outcome(&o));
    };
    assert_eq!(
        (held.agent.as_str(), held.base, held.head),
        ("bot", v, v + 1),
        "the held call names its agent and versions"
    );
    assert_eq!(held.calls, vec![call.clone()], "and the call");
    let mut wrote = vec![empty.clone(), wide.clone()];
    wrote.sort();
    assert_eq!(held.wrote, wrote, "the layers it writes");
    assert!(
        held.read.contains(&outer) && !held.wrote.contains(&outer),
        "it reads Outer and doesn't write it: {:?}",
        held.read
    );
    match &held.why {
        HeldWhy::Changed(list) => assert!(
            list.iter().any(|c| c.layer == outer
                && c.by.as_deref() == Some("ann")
                && c.version == Some(v + 1)),
            "the change it is held on: {list:?}"
        ),
        other => panic!("held on a change: {other:?}"),
    }
    assert_eq!(head(&s), v + 1, "nothing written");
    let json = held.to_value().to_json();
    assert!(json.contains("\"verb\":\"layer reorder\""), "{json}");
    // made on the person's version, it lands
    let o = run_on(&s, bot, v + 1, &[call]);
    assert_eq!(
        landed(&o),
        Some(v + 2),
        "on the newer version: {}",
        outcome(&o)
    );
    // a save of a layer the call neither reads nor writes: it runs again on the newer version
    let w = head(&s);
    let o = run_on(&s, ann, w, &[argv(&["layer", "hide", &background])]);
    assert_eq!(landed(&o), Some(w + 1), "{}", outcome(&o));
    let o = run_on(&s, bot, w, &[argv(&["layer", "opacity", &empty, "10"])]);
    assert_eq!(landed(&o), Some(w + 2), "run again: {}", outcome(&o));
    let Outcome::Ran { log: Some(log), .. } = &o else {
        panic!("a verb log");
    };
    assert_eq!(
        (log.base, log.ran_on),
        (w, w + 1),
        "made on {w}, run on {}",
        w + 1
    );
}

/// Another program's save since the call's base (a person's app saving the file): the kit pairs
/// no layer across a save this pack can't prove keeps layer IDs, so the call is held; made on the
/// save's version, it lands. And another writer holding the lease: busy.
#[test]
fn across_an_outside_save_a_call_is_held_and_a_lease_makes_it_wait() {
    let f = fx("outside");
    let s = f.open_file("art.psd", &layered());
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let (wide, neg) = (key_of(&s, "Wide"), key_of(&s, "Neg offset \u{1F600}"));
    claim(&s, bot, &wide);
    s.flush(ann).expect("a flush");
    let v = head(&s);
    let theirs = k2_mpc_psd::verbs::written(
        &bytes_at(&s, ann, v),
        &view(&s),
        &argv(&["layer", "opacity", &neg, "10"]),
    )
    .expect("the app's change");
    let path = f.ws().join("art.psd");
    let tmp = f.ws().join(".app-save.tmp");
    std::fs::write(&tmp, &theirs).unwrap();
    std::fs::rename(&tmp, &path).unwrap();
    s.file_changed().expect("the save taken in");
    index(&s);
    assert_eq!(head(&s), v + 1, "the outside save is a version");
    let o = run_on(&s, bot, v, &[argv(&["layer", "unhide", &wide])]);
    assert!(
        matches!(&o, Outcome::Held(h) if matches!(h.why, HeldWhy::OutsideSave { save } if save == v + 1)),
        "held across the outside save: {}",
        outcome(&o)
    );
    assert_eq!(head(&s), v + 1, "nothing written");
    let o = run_on(&s, bot, v + 1, &[argv(&["layer", "unhide", &wide])]);
    assert_eq!(
        landed(&o),
        Some(v + 2),
        "on the save's version: {}",
        outcome(&o)
    );
    // one writer at a time
    s.acquire_lease(ann, None).expect("the person's lease");
    let o = run_on(&s, bot, head(&s), &[argv(&["layer", "hide", &wide])]);
    assert!(
        matches!(&o, Outcome::Busy { holder, .. } if holder == "ann"),
        "another writer's lease: {}",
        outcome(&o)
    );
    s.release_lease(ann).unwrap();
    let o = run_on(&s, bot, head(&s), &[argv(&["layer", "hide", &wide])]);
    assert!(landed(&o).is_some(), "after it: {}", outcome(&o));
}

/// The digest record the kit's log keeps for the bulk argument `arg`, the value of `name`, built
/// here by hand: its SHA-256, its length in bytes, its name.
fn record(arg: &str, name: &str) -> String {
    let hex = sha(arg.as_bytes());
    let hex = hex.strip_prefix("sha256:").expect("a sha256");
    format!(
        "{{\"sha256\":\"{hex}\",\"bytes\":{},\"arg\":\"{name}\"}}",
        arg.len()
    )
}

/// `calls`' log as the kit keeps it, from the runner's own log of the version: made on `base`,
/// run on `ran_on`, each call's arguments and the layers it read and wrote.
fn kept(log: &k2_mpc_psd::command::VerbLog) -> VerbLog {
    VerbLog::new(
        Some(log.base),
        log.ran_on,
        log.calls
            .iter()
            .map(|c| LoggedCall::new(logged_argv(&c.argv), c.read.clone(), c.wrote.clone()))
            .collect(),
    )
}

/// A version a layer verb made keeps its verb log in the kit: `verb_log` reads back, for that
/// version, its author and the calls with their arguments as given (a name after `--`, pixels as
/// base64), the layers each read and wrote, the version they were made on and the one they ran
/// on (an older base run again on a newer version too); a batch's log holds every call. Plant
/// `verb-log-skipped`: caught at the first call's read-back.
#[test]
fn a_verbs_arguments_read_back_from_its_versions_verb_log() {
    planted(|| {
        let f = fx("vlog");
        let s = f.open_file("art.psd", &layered());
        let bot = f.join(&s, "bot", ParticipantKind::Agent);
        let ann = f.join(&s, "ann", ParticipantKind::Person);
        let (wide, empty) = (key_of(&s, "Wide"), key_of(&s, "Empty"));
        let (outer, background) = (key_of(&s, "Outer"), key_of(&s, "Background"));
        claim(&s, bot, &wide);
        claim(&s, bot, &empty);
        let b = node(&s, &wide).bounds.expect("Wide has bounds");
        let n = ((b.right - b.left) * (b.bottom - b.top)) as usize;
        let samples = base64(&vec![0x5a; n]);
        let calls: Vec<Vec<String>> = vec![
            argv(&["layer", "rename", &wide, "--", "renamed \u{e9}"]),
            argv(&[
                "layer",
                "pixels",
                &wide,
                "--channel",
                "0",
                "--samples",
                &samples,
            ]),
            argv(&["layer", "reorder", &empty, "--below", &outer]),
            argv(&["layer", "opacity", &wide, "50%"]),
        ];
        for call in &calls {
            let name = Verb::split(call).expect("a layer verb").0.name();
            let base = head(&s);
            let o = run_on(&s, bot, base, std::slice::from_ref(call));
            let Outcome::Ran { output, log } = &o else {
                panic!("{name}: not run: {}", outcome(&o));
            };
            let v = output
                .version_made()
                .unwrap_or_else(|| panic!("{name}: no version: {}", outcome(&o)));
            let log = log.as_ref().expect("the runner's verb log");
            let e = s
                .verb_log(ann, v)
                .expect("the verb log reads")
                .unwrap_or_else(|| panic!("{name}: v{v} has its verb log in the kit"));
            assert_eq!(
                (e.version, e.agent.as_str()),
                (v, "bot"),
                "{name}: the version and its author"
            );
            // a small call's arguments as given; pixels samples as their digest record
            let want: Vec<String> = if name == "layer pixels" {
                let mut w = call.clone();
                let n = w.len() - 1;
                w[n] = record(&w[n], "--samples");
                w
            } else {
                call.clone()
            };
            assert_eq!(
                e.log
                    .calls
                    .iter()
                    .map(|c| c.argv.clone())
                    .collect::<Vec<_>>(),
                vec![want],
                "{name}: the call's arguments, as given, the samples as their digest"
            );
            assert_eq!(
                (e.log.base, e.log.ran_on),
                (Some(base), base),
                "{name}: made on v{base}, run on it"
            );
            assert_eq!(e.log, kept(log), "{name}: the layers read and written");
        }
        let reorder = s
            .verb_log(ann, head(&s) - 1)
            .unwrap()
            .expect("the reorder's log");
        assert!(
            reorder.log.calls[0].read.contains(&outer)
                && reorder.log.calls[0].wrote.contains(&empty),
            "the reorder reads Outer and writes Empty: {:?}",
            reorder.log.calls[0]
        );
        // a batch: one version, every call in its log
        let base = head(&s);
        let batch = vec![
            argv(&["layer", "unhide", &wide]),
            argv(&["layer", "opacity", &empty, "10"]),
        ];
        let o = run_on(&s, bot, base, &batch);
        let v = landed(&o).unwrap_or_else(|| panic!("the batch: {}", outcome(&o)));
        let e = s.verb_log(ann, v).unwrap().expect("the batch's log");
        assert_eq!(
            e.log
                .calls
                .iter()
                .map(|c| c.argv.clone())
                .collect::<Vec<_>>(),
            batch,
            "the batch's log holds every call"
        );
        // made on an older version, run again on the newer one: both in the log
        let w = head(&s);
        let o = run_on(&s, ann, w, &[argv(&["layer", "hide", &background])]);
        assert_eq!(landed(&o), Some(w + 1), "{}", outcome(&o));
        let o = run_on(&s, bot, w, &[argv(&["layer", "hide", &wide])]);
        assert_eq!(landed(&o), Some(w + 2), "run again: {}", outcome(&o));
        let e = s.verb_log(ann, w + 2).unwrap().expect("the log run again");
        assert_eq!(
            (e.agent.as_str(), e.log.base, e.log.ran_on),
            ("bot", Some(w), w + 1),
            "made on v{w}, run on v{}",
            w + 1
        );
        let e = s
            .verb_log(ann, w + 1)
            .unwrap()
            .expect("a person's verb's log");
        assert_eq!(e.agent, "ann", "a person's verb keeps its log too");
        println!(
            "a_verbs_arguments_read_back_from_its_versions_verb_log: {} calls, a batch, one run again",
            calls.len()
        );
    });
}

/// A version a person saved, not a verb, has no verb log, and the kit refuses one for it: the
/// version the doc was opened at, a person's whole-file write, and another program's save of the
/// file.
#[test]
fn a_persons_save_has_no_verb_log() {
    let f = fx("vlog-save");
    let s = f.open_file("art.psd", &layered());
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let (wide, neg) = (key_of(&s, "Wide"), key_of(&s, "Neg offset \u{1F600}"));
    let v = head(&s);
    assert_eq!(s.verb_log(ann, v).unwrap(), None, "the version opened");
    // a whole-file write
    let edited = k2_mpc_psd::verbs::written(
        &bytes_at(&s, ann, v),
        &view(&s),
        &argv(&["layer", "unhide", &wide]),
    )
    .expect("the person's edit");
    s.write_bytes(ann, &edited, v).expect("the person's write");
    index(&s);
    assert_eq!(head(&s), v + 1, "the write is a version");
    assert_eq!(
        s.verb_log(ann, v + 1).unwrap(),
        None,
        "a write has no verb log"
    );
    let log = VerbLog::new(
        Some(v),
        v,
        vec![LoggedCall::new(
            argv(&["layer", "unhide", &wide]),
            vec![wide.clone()],
            vec![wide.clone()],
        )],
    );
    match s.record_verb_log(ann, v + 1, &log) {
        Err(SessionError::BadEdit(why)) => assert!(why.contains("wasn't made by a verb"), "{why}"),
        other => panic!("the kit refuses a log for a write: {other:?}"),
    }
    assert_eq!(s.verb_log(ann, v + 1).unwrap(), None, "and keeps none");
    // another program's save of the file
    s.flush(ann).expect("a flush");
    let w = head(&s);
    let theirs = k2_mpc_psd::verbs::written(
        &bytes_at(&s, ann, w),
        &view(&s),
        &argv(&["layer", "opacity", &neg, "10"]),
    )
    .expect("the app's change");
    let path = f.ws().join("art.psd");
    let tmp = f.ws().join(".app-save.tmp");
    std::fs::write(&tmp, &theirs).unwrap();
    std::fs::rename(&tmp, &path).unwrap();
    s.file_changed().expect("the save taken in");
    index(&s);
    assert_eq!(head(&s), w + 1, "the outside save is a version");
    assert_eq!(
        s.verb_log(ann, w + 1).unwrap(),
        None,
        "an outside save has no verb log"
    );
    // a person's verb has one
    let o = run_on(&s, ann, w + 1, &[argv(&["layer", "hide", &wide])]);
    let x = landed(&o).unwrap_or_else(|| panic!("the person's verb: {}", outcome(&o)));
    assert_eq!(
        s.verb_log(ann, x).unwrap().map(|e| e.agent),
        Some("ann".to_owned()),
        "a person's verb keeps its log"
    );
}

/// A verb log holds its calls' arguments, so it goes with the version's content, the kit's own
/// checks on the pack's logs: a purge of the version leaves none (`verb_log` reads none, the store
/// file holds none of its record's bytes) and keeps another version's; an erasure of its author
/// leaves none of their logs and keeps another agent's.
#[test]
fn purge_and_erasure_remove_a_verb_log() {
    let f = fx("vlog-gone");
    let s = f.open_file("art.psd", &layered());
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let cy = f.join(&s, "cy", ParticipantKind::Agent);
    let ann = f.join(&s, "ann", ParticipantKind::Person);
    let (wide, inside) = (key_of(&s, "Wide"), key_of(&s, "In outer"));
    claim(&s, bot, &wide);
    claim(&s, cy, &inside);
    let px = |key: &str| {
        let b = node(&s, key).bounds.expect("bounds");
        ((b.right - b.left) * (b.bottom - b.top)) as usize
    };
    let samples = |key: &str, x: u8| base64(&vec![x; px(key)]);
    let pixels =
        |key: &str, b64: &str| argv(&["layer", "pixels", key, "--channel", "0", "--samples", b64]);
    let (purged, kept_one, erased) = (
        samples(&wide, 0x5a),
        samples(&inside, 0x33),
        samples(&wide, 0x5b),
    );
    // the logs hold each call's samples as their digest record: what the store is searched for
    // bot's version, then cy's on top of it
    let o = run_on(&s, bot, head(&s), &[pixels(&wide, &purged)]);
    let v = landed(&o).unwrap_or_else(|| panic!("bot's call: {}", outcome(&o)));
    let o = run_on(&s, cy, head(&s), &[pixels(&inside, &kept_one)]);
    let v2 = landed(&o).unwrap_or_else(|| panic!("cy's call: {}", outcome(&o)));
    let before = (
        s.verb_log(ann, v).unwrap().is_some(),
        s.verb_log(ann, v2).unwrap().is_some(),
        store_hits(&f, &record(&purged, "--samples")) > 0,
        store_hits(&f, &record(&kept_one, "--samples")) > 0,
    );
    assert_eq!(
        before,
        (true, true, true, true),
        "both logs kept, their arguments in the store"
    );
    s.purge(ann, Some(v)).expect("the purge");
    let after = (
        s.verb_log(ann, v).unwrap().is_none(),
        store_hits(&f, &record(&purged, "--samples")),
        s.verb_log(ann, v2).unwrap().map(|e| e.agent),
    );
    assert_eq!(
        after,
        (true, 0, Some("cy".to_owned())),
        "a purge leaves no verb-log argument of v{v} behind, and keeps v{v2}'s"
    );
    // bot's next version, then bot erased
    let o = run_on(&s, bot, head(&s), &[pixels(&wide, &erased)]);
    let v3 = landed(&o).unwrap_or_else(|| panic!("bot's next call: {}", outcome(&o)));
    assert!(
        s.verb_log(ann, v3).unwrap().is_some() && store_hits(&f, &record(&erased, "--samples")) > 0
    );
    s.erase_participant(ann, "bot", "erased-1")
        .expect("the erasure");
    let after = (
        s.verb_log(ann, v3).unwrap().is_none(),
        store_hits(&f, &record(&erased, "--samples")),
        s.verb_log(ann, v2).unwrap().map(|e| e.agent),
        store_hits(&f, &record(&kept_one, "--samples")) > 0,
    );
    assert_eq!(
        after,
        (true, 0, Some("cy".to_owned()), true),
        "an erasure leaves no verb-log argument of bot's behind, and keeps cy's"
    );
    println!("purge_and_erasure_remove_a_verb_log: v{v} purged, v{v3} erased, v{v2} kept");
}

/// A refused call (the verbs' own refusals, `PSD-E001` to `PSD-E005`) makes no version, so it has
/// no verb log: none in the runner's outcome, none in the kit on the version it ran on. That
/// version is the caller's own verb's, made outside the runner and so without a log: the kit
/// would keep one there (the row's last check), so a refusal logged by mistake shows. Plant
/// `verb-log-on-refusal`: caught at the first refusal's check of the kit.
#[test]
fn a_refused_verb_records_no_verb_log() {
    planted(|| {
        let f = fx("vlog-refused");
        let s = f.open_file("art.psd", &layered());
        let bot = f.join(&s, "bot", ParticipantKind::Agent);
        let ann = f.join(&s, "ann", ParticipantKind::Person);
        let names = ["Wide", "Outer", "unknown blend"];
        let keys: Vec<String> = names.iter().map(|n| key_of(&s, n)).collect();
        for k in &keys {
            claim(&s, bot, k);
        }
        let (wide, outer, top) = (&keys[0], &keys[1], &keys[2]);
        // the caller's own verb, run straight through the kit: a version with no log
        s.acquire_lease(bot, None).expect("bot's lease");
        let made = s
            .run_tool(
                bot,
                &argv(&["layer", "opacity", wide, "40"]),
                &ToolOptions::new(),
            )
            .expect("the kit runs the verb");
        s.release_lease(bot).unwrap();
        index(&s);
        let v = made.version_made().expect("a version");
        assert_eq!(s.verb_log(ann, v).unwrap(), None, "made outside the runner");
        let cases: Vec<(Vec<String>, &str)> = vec![
            (argv(&["layer", "hide", "@lyid:999999"]), "PSD-E001"),
            (argv(&["layer", "move", outer, "--by", "1,1"]), "PSD-E003"),
            (argv(&["layer", "raise", top]), "PSD-E003"),
            (
                argv(&[
                    "layer",
                    "pixels",
                    wide,
                    "--channel",
                    "0",
                    "--samples",
                    "AA==",
                ]),
                "PSD-E005",
            ),
        ];
        for (call, want) in &cases {
            let o = run_on(&s, bot, v, std::slice::from_ref(call));
            let Outcome::Ran { output, log } = &o else {
                panic!("{call:?}: not run: {}", outcome(&o));
            };
            assert_eq!(err_id(output).as_deref(), Some(*want), "{call:?}");
            assert_eq!((output.version_made(), head(&s)), (None, v), "{call:?}");
            assert_eq!(
                s.verb_log(ann, v).unwrap(),
                None,
                "{call:?}: the refusal left no verb log on v{v}, the version it ran on"
            );
            assert!(
                log.is_none(),
                "{call:?}: no verb log in the outcome: {log:?}"
            );
        }
        // two layers with one ID: addressed by it, refused (PSD-E002)
        let g = fx("vlog-refused-id");
        let t = g.open_file(
            "ids.psd",
            &psd_file(
                false,
                &[
                    Lay::new("A").id(5),
                    Lay::new("C").id(5),
                    Lay::new("D").id(9),
                ],
                &[],
                &[],
            ),
        );
        let tbot = g.join(&t, "bot", ParticipantKind::Agent);
        let th = head(&t);
        let o = run_on(&t, tbot, th, &[argv(&["layer", "hide", "5"])]);
        let Outcome::Ran { output, log } = &o else {
            panic!("not run: {}", outcome(&o));
        };
        assert_eq!(
            err_id(output).as_deref(),
            Some("PSD-E002"),
            "{}",
            outcome(&o)
        );
        assert_eq!((output.version_made(), head(&t)), (None, th));
        assert_eq!(
            t.verb_log(tbot, th).unwrap(),
            None,
            "PSD-E002: none in the kit"
        );
        assert!(log.is_none(), "PSD-E002: none in the outcome");
        // the reach: the kit keeps a log on v, so a refusal's would have shown
        let o = run_on(&s, bot, v, &[argv(&["layer", "unhide", wide])]);
        let w = landed(&o).unwrap_or_else(|| panic!("a call that lands: {}", outcome(&o)));
        assert!(s.verb_log(ann, w).unwrap().is_some(), "its log is kept");
        let log = VerbLog::new(
            Some(v),
            v,
            vec![LoggedCall::new(cases[0].0.clone(), Vec::new(), Vec::new())],
        );
        s.record_verb_log(bot, v, &log)
            .expect("the kit keeps a log on v: a refusal's would have shown");
        println!(
            "a_refused_verb_records_no_verb_log: {} refusals and PSD-E002, none logged",
            cases.len()
        );
    });
}

/// A `layer pixels` call on a large layer (1.2 MB of samples, over the kit's 1 MiB log limit as
/// given): its version is made and keeps its log, the samples there as their digest record (the
/// SHA-256 of the samples sent, their length, `--rgb`), every other argument as given.
#[test]
fn a_large_pixels_call_keeps_its_log_with_the_samples_digested() {
    let (w, h) = (640u32, 480u32);
    let mut b = PsdBuilder::new(w, h);
    b.push_layer(LayerSpec::new(
        "Big",
        0,
        0,
        w,
        h,
        PixelData::Rgba8(vec![0x10; (w * h * 4) as usize]),
    ));
    let bytes = b.to_bytes().expect("the builder writes");
    let f = fx("vlog-big");
    let s = f.open_file("big.psd", &bytes);
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let big = key_of(&s, "Big");
    claim(&s, bot, &big);
    let rgb = base64(&vec![0x22; (w * h * 3) as usize]);
    assert!(
        rgb.len() > VERB_LOG_MAX_BYTES,
        "{} bytes of samples",
        rgb.len()
    );
    let was = node(&s, &big).content_hash;
    let base = head(&s);
    let call = argv(&["layer", "pixels", &big, "--rgb", &rgb]);
    let o = command::run(
        &s,
        bot,
        base,
        std::slice::from_ref(&call),
        &Run::new(),
        &ToolOptions::new(),
    )
    .unwrap_or_else(|e| panic!("the large call runs, its log within the kit's limit: {e}"));
    index(&s);
    let v = landed(&o).unwrap_or_else(|| panic!("no version: {}", outcome(&o)));
    assert_eq!(head(&s), base + 1, "the version is made");
    assert_ne!(node(&s, &big).content_hash, was, "with the new pixels");
    let e = s
        .verb_log(bot, v)
        .unwrap()
        .expect("the large call's version has its log");
    let rec = record(&rgb, "--rgb");
    assert_eq!(
        e.log.calls[0].argv,
        argv(&["layer", "pixels", &big, "--rgb", &rec]),
        "the samples as their digest record, the rest as given"
    );
    assert_eq!(
        e.log.calls[0].argv[4],
        format!(
            "{{\"sha256\":\"{}\",\"bytes\":{},\"arg\":\"--rgb\"}}",
            sha(rgb.as_bytes()).trim_start_matches("sha256:"),
            rgb.len()
        ),
        "the digest is the SHA-256 of the samples sent"
    );
    let size = log_bytes(&e.log);
    assert!(size < 1024, "the log takes {size} bytes");
    println!(
        "a_large_pixels_call_keeps_its_log_with_the_samples_digested: {} bytes of samples, a log of {size} bytes",
        rgb.len()
    );
}

/// Every layer verb at its longest call (the most arguments it takes, each argument kept as
/// given at its longest, [`BULK_ARG_BYTES`], each pixel payload large) keeps a log within the
/// kit's limit: [`log_bytes`] says so, and the kit keeps each one. [`log_bytes`] is the kit's own
/// measure: a log one byte over the limit by it is refused, one at the limit kept. Plant
/// `digest-skipped`: caught at the first log over the limit.
#[test]
fn every_verbs_longest_call_keeps_a_log_within_the_kits_limit() {
    planted(|| {
        let at_most = |c: char| c.to_string().repeat(BULK_ARG_BYTES);
        let (addr, val) = (at_most('a'), at_most('0'));
        let name = "\u{1F600}".repeat(255);
        let samples = base64(&vec![7u8; 3 * BULK_ARG_BYTES]);
        let rgba = base64(&vec![9u8; VERB_LOG_MAX_BYTES]);
        let mut calls: Vec<Vec<String>> = Vec::new();
        for v in ["hide", "unhide", "raise", "lower"] {
            calls.push(argv(&["layer", v, "--", &addr]));
        }
        calls.push(argv(&["layer", "rename", &addr, "--", &name]));
        calls.push(argv(&["layer", "opacity", &addr, "--", &val]));
        calls.push(argv(&["layer", "blend", &addr, "--", &val]));
        calls.push(argv(&["layer", "reorder", &addr, "--above", &addr, "--"]));
        calls.push(argv(&["layer", "move", &addr, "--by", &val, "--"]));
        let mut px = argv(&["layer", "pixels", &addr]);
        for i in 0..PIXEL_CHANNELS_MAX {
            px.push("--channel".into());
            px.push(format!("{i:0>1024}"));
            px.push("--samples".into());
            px.push(samples.clone());
        }
        px.push("--".into());
        calls.push(px);
        calls.push(argv(&["layer", "pixels", &addr, "--rgba", &rgba, "--"]));
        let mut verbs: Vec<&str> = calls
            .iter()
            .map(|c| Verb::split(c).expect("a layer verb").0.name())
            .collect();
        verbs.dedup();
        assert_eq!(verbs.len(), Verb::ALL.len(), "every verb: {verbs:?}");
        let logs: Vec<VerbLog> = calls
            .iter()
            .map(|c| {
                let sib = vec![addr.clone(), addr.clone()];
                VerbLog::new(
                    Some(1),
                    1,
                    vec![LoggedCall::new(logged_argv(c), sib, vec![addr.clone()])],
                )
            })
            .collect();
        let mut sizes = Vec::new();
        for (c, log) in calls.iter().zip(&logs) {
            let size = log_bytes(log);
            assert!(
                size <= VERB_LOG_MAX_BYTES,
                "{} with {} arguments: a log of {size} bytes, over the kit's limit",
                Verb::split(c).unwrap().0.name(),
                c.len() - 2
            );
            sizes.push(size);
        }
        // the kit keeps each, on a version the caller's verb made without a log
        let f = fx("vlog-longest");
        let s = f.open_file("art.psd", &layered());
        let bot = f.join(&s, "bot", ParticipantKind::Agent);
        let wide = key_of(&s, "Wide");
        claim(&s, bot, &wide);
        let unlogged = |i: usize| {
            s.acquire_lease(bot, None).expect("bot's lease");
            let o = s
                .run_tool(
                    bot,
                    &argv(&["layer", "opacity", &wide, &(100 + i).to_string()]),
                    &ToolOptions::new(),
                )
                .expect("the kit runs the verb");
            s.release_lease(bot).unwrap();
            index(&s);
            o.version_made().expect("a version")
        };
        for (i, log) in logs.iter().enumerate() {
            let v = unlogged(i);
            s.record_verb_log(bot, v, log)
                .unwrap_or_else(|e| panic!("call {i}: the kit keeps its longest log: {e}"));
        }
        // log_bytes is the kit's measure: at the limit kept, one byte over refused
        let sized = |n: usize| {
            let log = VerbLog::new(
                Some(1),
                1,
                vec![LoggedCall::new(vec!["x".repeat(n)], Vec::new(), Vec::new())],
            );
            let extra = log_bytes(&log) - n;
            VerbLog::new(
                Some(1),
                1,
                vec![LoggedCall::new(
                    vec!["x".repeat(n - extra)],
                    Vec::new(),
                    Vec::new(),
                )],
            )
        };
        let (at, over) = (sized(VERB_LOG_MAX_BYTES), sized(VERB_LOG_MAX_BYTES + 1));
        assert_eq!(
            (log_bytes(&at), log_bytes(&over)),
            (VERB_LOG_MAX_BYTES, VERB_LOG_MAX_BYTES + 1)
        );
        let v = unlogged(logs.len());
        assert!(
            matches!(
                s.record_verb_log(bot, v, &over),
                Err(SessionError::VerbTooLarge { .. })
            ),
            "one byte over the limit by log_bytes: the kit refuses it"
        );
        s.record_verb_log(bot, v, &at)
            .expect("at the limit by log_bytes: the kit keeps it");
        println!(
            "every_verbs_longest_call_keeps_a_log_within_the_kits_limit: {} calls, the largest log {} bytes of {VERB_LOG_MAX_BYTES}",
            calls.len(),
            sizes.iter().max().unwrap()
        );
    });
}

/// Calls whose log would be over the kit's limit even with their payloads digested (a batch of
/// long pixel calls) are refused before anything runs: no version, no log, the file as it was.
#[test]
fn calls_whose_log_would_be_over_the_limit_are_refused_before_running() {
    let f = fx("vlog-over");
    let s = f.open_file("art.psd", &layered());
    let bot = f.join(&s, "bot", ParticipantKind::Agent);
    let wide = key_of(&s, "Wide");
    claim(&s, bot, &wide);
    let mut one = argv(&["layer", "pixels", &wide]);
    for i in 0..PIXEL_CHANNELS_MAX {
        one.push("--channel".into());
        one.push(format!("{i:0>1000}"));
        one.push("--samples".into());
        one.push("AA==".into());
    }
    let calls = vec![one; 32];
    let base = head(&s);
    let r = command::run(&s, bot, base, &calls, &Run::new(), &ToolOptions::new());
    let why = match r {
        Err(e) => e.to_string(),
        Ok(o) => panic!("refused before running: {}", outcome(&o)),
    };
    assert!(why.contains("over the kit's limit"), "{why}");
    assert_eq!(head(&s), base, "nothing written");
    assert_eq!(s.verb_log(bot, base).unwrap(), None, "no log");
    // one channel more than a call takes: a usage error
    let mut wide_call = argv(&["layer", "pixels", &wide]);
    for i in 0..=PIXEL_CHANNELS_MAX {
        wide_call.push("--channel".into());
        wide_call.push(i.to_string());
        wide_call.push("--samples".into());
        wide_call.push("AA==".into());
    }
    let o = run_on(&s, bot, base, &[wide_call]);
    let Outcome::Ran { output, log } = &o else {
        panic!("not run: {}", outcome(&o));
    };
    assert_eq!(
        (output.exit, output.version_made(), log.is_none()),
        (2, None, true),
        "{} channels: {}",
        PIXEL_CHANNELS_MAX + 1,
        outcome(&o)
    );
    println!("calls_whose_log_would_be_over_the_limit_are_refused_before_running: {why}");
}
