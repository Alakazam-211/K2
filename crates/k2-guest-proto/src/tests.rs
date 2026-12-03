use super::*;

/// A small deterministic generator (xorshift64*), so the property tests need
/// no extra crate and every failure replays from its seed.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn below(&mut self, n: u64) -> u64 {
        if n == 0 {
            0
        } else {
            self.next() % n
        }
    }
    fn bytes(&mut self, max: usize) -> Vec<u8> {
        let n = self.below(max as u64 + 1) as usize;
        (0..n).map(|_| self.next() as u8).collect()
    }
    fn word(&mut self, max: usize) -> String {
        let n = 1 + self.below(max as u64) as usize;
        (0..n)
            .map(|_| (b'a' + self.below(26) as u8) as char)
            .collect()
    }
}

fn ready() -> GuestFrame {
    GuestFrame::Ready(Ready {
        proto: PROTO,
        guest_version: "0.47.2".into(),
    })
}

fn exit0() -> GuestFrame {
    GuestFrame::Exit(Exit {
        code: Some(0),
        signal: None,
        oom_in_guest: false,
        timed_out: false,
    })
}

fn stream(frames: &[GuestFrame]) -> Vec<u8> {
    frames.iter().flat_map(|f| f.encode().unwrap()).collect()
}

fn decode_all<T: Direction>(bytes: &[u8]) -> Result<Vec<T>, ProtoError> {
    let mut d = Decoder::<T>::new();
    d.push(bytes)?;
    let mut out = Vec::new();
    while let Some(f) = d.next()? {
        out.push(f);
    }
    d.finish()?;
    Ok(out)
}

// ------------------------------------------------------------ round trip

fn host_frames(r: &mut Rng) -> HostFrame {
    match r.below(7) {
        0 => HostFrame::Hello(Hello { proto: PROTO }),
        1 => HostFrame::Start(Start {
            argv: (0..1 + r.below(4)).map(|_| r.word(20)).collect(),
            env: (0..r.below(4))
                .map(|_| (r.word(10).to_uppercase(), r.word(30)))
                .collect(),
            cwd: if r.below(2) == 0 {
                String::new()
            } else {
                format!("{}/{}", r.word(8), r.word(8))
            },
            timeout_secs: r.below(100_000),
            secrets: r.below(2) == 0,
        }),
        2 => HostFrame::Secrets(Secrets {
            env: (0..r.below(4))
                .map(|_| (r.word(10).to_uppercase(), r.word(40)))
                .collect(),
        }),
        3 => HostFrame::SourceChunk(r.bytes(4096)),
        4 => HostFrame::SourceEnd,
        5 => HostFrame::Run,
        _ => HostFrame::Cancel,
    }
}

fn guest_frames(r: &mut Rng) -> GuestFrame {
    match r.below(8) {
        0 => ready(),
        1 => GuestFrame::Out(if r.below(2) == 0 { STDOUT } else { STDERR }, r.bytes(4096)),
        2 => GuestFrame::Stats(Stats {
            cpu_ms: (r.below(2) == 0).then_some(r.next()),
            peak_rss_bytes: Some(r.next()),
            disk_used_bytes: None,
        }),
        3 => GuestFrame::Exit(Exit {
            code: Some(r.next() as i32),
            signal: None,
            oom_in_guest: r.below(2) == 0,
            timed_out: false,
        }),
        4 => GuestFrame::ArtifactStart(ArtifactStart {
            name: format!("{}/{}.log", r.word(8), r.word(8)),
            size: r.below(1 << 20),
        }),
        5 => GuestFrame::ArtifactChunk(r.bytes(4096)),
        6 => GuestFrame::ArtifactEnd,
        _ => GuestFrame::Fail(Fail {
            code: "setup_failed".into(),
            message: r.word(100),
        }),
    }
}

#[test]
fn encode_then_decode_is_the_identity_both_ways() {
    let mut r = Rng(0x5eed_0001);
    for _ in 0..2000 {
        let h = host_frames(&mut r);
        assert_eq!(
            decode_all::<HostFrame>(&h.encode().unwrap()).unwrap(),
            vec![h.clone()]
        );
        let g = guest_frames(&mut r);
        assert_eq!(
            decode_all::<GuestFrame>(&g.encode().unwrap()).unwrap(),
            vec![g.clone()]
        );
    }
}

#[test]
fn feeding_a_stream_in_any_split_gives_the_same_frames() {
    let mut r = Rng(0x5eed_0002);
    let frames: Vec<GuestFrame> = (0..50).map(|_| guest_frames(&mut r)).collect();
    let bytes = stream(&frames);
    for _ in 0..20 {
        let mut d = Decoder::<GuestFrame>::new();
        let mut got = Vec::new();
        let mut at = 0;
        while at < bytes.len() {
            let n = (1 + r.below(300) as usize).min(bytes.len() - at);
            d.push(&bytes[at..at + n]).unwrap();
            at += n;
            while let Some(f) = d.next().unwrap() {
                got.push(f);
            }
        }
        d.finish().unwrap();
        assert_eq!(got, frames);
    }
}

// ------------------------------------------------------------- framing

#[test]
fn an_oversized_length_is_refused_from_the_header_alone() {
    let mut b = ((FRAME_MAX + 1) as u32).to_be_bytes().to_vec();
    b.push(0x42);
    assert_eq!(
        read_frame::<GuestFrame>(&b),
        Err(ProtoError::TooLarge(FRAME_MAX as u64 + 1))
    );
    let mut d = Decoder::<GuestFrame>::new();
    d.push(&b).unwrap();
    assert!(matches!(d.next(), Err(ProtoError::TooLarge(_))));
    // Spent: every later call repeats the error.
    assert!(d.push(&[0]).is_err());
    assert!(d.next().is_err());
    let mut b = u32::MAX.to_be_bytes().to_vec();
    b.push(0x42);
    assert!(matches!(
        read_frame::<GuestFrame>(&b),
        Err(ProtoError::TooLarge(_))
    ));
}

#[test]
fn a_frame_of_exactly_frame_max_is_accepted() {
    let f = GuestFrame::ArtifactChunk(vec![7; FRAME_MAX]);
    assert_eq!(
        decode_all::<GuestFrame>(&f.encode().unwrap()).unwrap(),
        vec![f]
    );
    assert!(GuestFrame::ArtifactChunk(vec![7; FRAME_MAX + 1])
        .encode()
        .is_err());
    assert!(GuestFrame::Out(STDOUT, vec![7; FRAME_MAX])
        .encode()
        .is_err());
}

#[test]
fn a_push_over_push_max_is_refused() {
    let mut d = Decoder::<GuestFrame>::new();
    assert!(d.push(&vec![0; PUSH_MAX + 1]).is_err());
}

#[test]
fn the_decoder_never_holds_more_than_held_max() {
    // A header saying FRAME_MAX, then payload in maximal pushes, then a
    // second frame's worth: every step stays within HELD_MAX.
    let mut d = Decoder::<GuestFrame>::new();
    let mut b = (FRAME_MAX as u32).to_be_bytes().to_vec();
    b.push(0x46);
    d.push(&b).unwrap();
    assert!(d.held() <= HELD_MAX);
    d.push(&vec![0u8; FRAME_MAX - 1]).unwrap();
    assert!(d.held() <= HELD_MAX);
    // One byte short of a frame, then a maximal push: the most it can hold.
    d.push(&vec![0u8; PUSH_MAX]).unwrap();
    assert!(d.held() <= HELD_MAX, "held {}", d.held());
    // The backlog check refuses anything more before the frame is taken.
    assert!(d.push(&[0]).is_err());
}

#[test]
fn a_drained_decoder_gives_memory_back() {
    let mut d = Decoder::<GuestFrame>::new();
    d.push(
        &GuestFrame::ArtifactChunk(vec![1; FRAME_MAX])
            .encode()
            .unwrap(),
    )
    .unwrap();
    assert!(d.held() >= FRAME_MAX);
    assert!(matches!(d.next(), Ok(Some(GuestFrame::ArtifactChunk(_)))));
    assert_eq!(d.pending(), 0);
    assert!(d.held() <= KEEP_IDLE, "held {}", d.held());
}

#[test]
fn a_stream_that_ends_inside_a_frame_is_truncated() {
    let b = ready().encode().unwrap();
    for cut in 1..b.len() {
        assert_eq!(
            decode_all::<GuestFrame>(&b[..cut]),
            Err(ProtoError::Truncated),
            "cut at {cut}"
        );
    }
}

#[test]
fn each_direction_refuses_the_other_directions_kinds() {
    let h = HostFrame::Run.encode().unwrap();
    assert_eq!(
        decode_all::<GuestFrame>(&h),
        Err(ProtoError::UnknownKind(0x06))
    );
    let g = exit0().encode().unwrap();
    assert_eq!(
        decode_all::<HostFrame>(&g),
        Err(ProtoError::UnknownKind(0x44))
    );
    for k in [0x00u8, 0x08, 0x40, 0x48, 0x4a, 0xff] {
        let b = [0, 0, 0, 0, k];
        assert_eq!(
            read_frame::<GuestFrame>(&b),
            Err(ProtoError::UnknownKind(k))
        );
    }
}

fn raw(kind: u8, payload: &[u8]) -> Vec<u8> {
    let mut b = (payload.len() as u32).to_be_bytes().to_vec();
    b.push(kind);
    b.extend_from_slice(payload);
    b
}

#[test]
fn json_payloads_are_strict() {
    // Unknown field.
    let b = raw(0x41, br#"{"proto":1,"guest_version":"x","extra":1}"#);
    assert!(matches!(
        read_frame::<GuestFrame>(&b),
        Err(ProtoError::BadPayload(0x41, _))
    ));
    // Missing field.
    let b = raw(0x41, br#"{"proto":1}"#);
    assert!(matches!(
        read_frame::<GuestFrame>(&b),
        Err(ProtoError::BadPayload(0x41, _))
    ));
    // Wrong type, trailing bytes, not JSON.
    for p in [
        &br#"{"proto":"1","guest_version":"x"}"#[..],
        br#"{"proto":1,"guest_version":"x"} x"#,
        b"\xff\xfe",
    ] {
        assert!(matches!(
            read_frame::<GuestFrame>(&raw(0x41, p)),
            Err(ProtoError::BadPayload(0x41, _))
        ));
    }
    // Another protocol.
    let b = raw(0x41, br#"{"proto":2,"guest_version":"x"}"#);
    assert_eq!(read_frame::<GuestFrame>(&b), Err(ProtoError::Version(2)));
    // Deep nesting in an unknown field is refused, not walked forever.
    let deep = format!(
        r#"{{"proto":1,"guest_version":"x","z":{}{}}}"#,
        "[".repeat(10_000),
        "]".repeat(10_000)
    );
    assert!(read_frame::<GuestFrame>(&raw(0x41, deep.as_bytes())).is_err());
}

#[test]
fn empty_kinds_take_no_payload_and_out_needs_a_stream() {
    assert!(matches!(
        read_frame::<GuestFrame>(&raw(0x47, b"x")),
        Err(ProtoError::BadPayload(0x47, _))
    ));
    assert!(matches!(
        read_frame::<HostFrame>(&raw(0x06, b"x")),
        Err(ProtoError::BadPayload(0x06, _))
    ));
    assert!(matches!(
        read_frame::<GuestFrame>(&raw(0x42, b"")),
        Err(ProtoError::BadPayload(0x42, _))
    ));
    assert!(matches!(
        read_frame::<GuestFrame>(&raw(0x42, b"\x03hi")),
        Err(ProtoError::BadPayload(0x42, _))
    ));
    assert!(GuestFrame::Out(3, vec![]).encode().is_err());
}

#[test]
fn bounds_are_checked_on_both_ends() {
    let long = "a".repeat(VERSION_MAX + 1);
    assert_eq!(
        GuestFrame::Ready(Ready {
            proto: PROTO,
            guest_version: long.clone()
        })
        .encode(),
        Err(ProtoError::Bound("guest_version"))
    );
    let p = format!(r#"{{"proto":1,"guest_version":"{long}"}}"#);
    assert_eq!(
        read_frame::<GuestFrame>(&raw(0x41, p.as_bytes())),
        Err(ProtoError::Bound("guest_version"))
    );

    let start = |argv: Vec<String>, env: Vec<(String, String)>, cwd: &str| {
        HostFrame::Start(Start {
            argv,
            env,
            cwd: cwd.into(),
            timeout_secs: 1,
            secrets: false,
        })
        .encode()
    };
    assert!(start(vec![], vec![], "").is_err());
    assert!(start(vec!["a\0b".into()], vec![], "").is_err());
    assert!(start(vec!["x".into()], vec![("A=B".into(), "v".into())], "").is_err());
    assert!(start(vec!["x".into()], vec![("".into(), "v".into())], "").is_err());
    assert!(start(vec!["x".into()], vec![], "/abs").is_err());
    assert!(start(vec!["x".into()], vec![], "a/../b").is_err());
    assert!(start(vec!["x".into()], vec![("A".into(), "v".into())], "src/app").is_ok());

    let exit_none = GuestFrame::Exit(Exit {
        code: None,
        signal: None,
        oom_in_guest: false,
        timed_out: false,
    });
    assert!(exit_none.encode().is_err());
    for code in ["", "Bad", "has space", &"x".repeat(CODE_MAX + 1)] {
        assert!(
            GuestFrame::Fail(Fail {
                code: code.into(),
                message: String::new()
            })
            .encode()
            .is_err(),
            "{code:?}"
        );
    }
}

#[test]
fn secrets_never_show_their_values_in_debug() {
    let s = Secrets {
        env: vec![("TOKEN".into(), "hunter2-value".into())],
    };
    let d = format!("{s:?} {:?}", HostFrame::Secrets(s.clone()));
    assert!(d.contains("TOKEN"));
    assert!(!d.contains("hunter2"));
}

// --------------------------------------------------------------- names

#[test]
fn artifact_names_are_plain_relative_paths() {
    for ok in ["a", "out/report.xml", "target/debug/app", "x.y-z_1/A B"] {
        assert_eq!(check_artifact_name(ok), Ok(()), "{ok}");
    }
    let long_component = "a".repeat(NAME_COMPONENT_MAX + 1);
    let long_name = format!("{}/x", "a/".repeat(NAME_MAX / 2));
    for bad in [
        "",
        "/etc/passwd",
        "../x",
        "a/../b",
        "a/./b",
        ".",
        "..",
        "a//b",
        "a/",
        "a\\b",
        "a\0b",
        "a\nb",
        "a\u{7f}b",
        long_component.as_str(),
        long_name.as_str(),
    ] {
        assert!(
            matches!(check_artifact_name(bad), Err(ProtoError::Name(_))),
            "{bad:?}"
        );
    }
}

// ------------------------------------------------------------- session

fn artifact(name: &str, data: &[u8]) -> Vec<GuestFrame> {
    vec![
        GuestFrame::ArtifactStart(ArtifactStart {
            name: name.into(),
            size: data.len() as u64,
        }),
        GuestFrame::ArtifactChunk(data.to_vec()),
        GuestFrame::ArtifactEnd,
    ]
}

#[test]
fn a_whole_job_checks_out_and_exit_is_last() {
    let mut f = vec![
        ready(),
        GuestFrame::Out(STDOUT, b"hi\n".to_vec()),
        GuestFrame::Stats(Stats::default()),
    ];
    f.extend(artifact("out/a.txt", b"abc"));
    f.extend(artifact("out/b.txt", b""));
    f.push(exit0());
    let ev = check_guest_stream(&stream(&f), Caps::default()).unwrap();
    assert_eq!(ev.len(), f.len());
    match ev.last().unwrap() {
        Event::Exit(x) => assert_eq!(x.guest_claims().code, Some(0)),
        e => panic!("{e:?}"),
    }
}

#[test]
fn nothing_may_follow_exit_or_fail() {
    for tail in [
        ready(),
        GuestFrame::Out(STDOUT, vec![1]),
        exit0(),
        GuestFrame::ArtifactEnd,
    ] {
        let b = stream(&[ready(), exit0(), tail.clone()]);
        assert_eq!(
            check_guest_stream(&b, Caps::default()),
            Err(ProtoError::Order("after the end")),
            "{tail:?}"
        );
    }
    let fail = GuestFrame::Fail(Fail {
        code: "no_source".into(),
        message: String::new(),
    });
    assert!(check_guest_stream(&stream(&[ready(), fail.clone()]), Caps::default()).is_ok());
    assert!(check_guest_stream(&stream(&[ready(), fail, exit0()]), Caps::default()).is_err());
    // Trailing garbage after the end is refused too.
    let mut b = stream(&[ready(), exit0()]);
    b.push(0);
    assert!(check_guest_stream(&b, Caps::default()).is_err());
}

#[test]
fn order_rules() {
    let c = Caps::default();
    // Ready first.
    assert!(check_guest_stream(&stream(&[exit0()]), c).is_err());
    assert!(check_guest_stream(
        &stream(&[GuestFrame::Out(STDOUT, vec![]), ready(), exit0()]),
        c
    )
    .is_err());
    // Ready once.
    assert!(check_guest_stream(&stream(&[ready(), ready(), exit0()]), c).is_err());
    // No output once artifacts start.
    let mut f = vec![ready()];
    f.extend(artifact("a", b"x"));
    f.push(GuestFrame::Out(STDOUT, vec![1]));
    f.push(exit0());
    assert!(check_guest_stream(&stream(&f), c).is_err());
    // A chunk outside an artifact; Exit inside one.
    assert!(check_guest_stream(
        &stream(&[ready(), GuestFrame::ArtifactChunk(vec![1]), exit0()]),
        c
    )
    .is_err());
    let f = vec![
        ready(),
        GuestFrame::ArtifactStart(ArtifactStart {
            name: "a".into(),
            size: 1,
        }),
        exit0(),
    ];
    assert!(check_guest_stream(&stream(&f), c).is_err());
    // A stream with no end.
    assert_eq!(
        check_guest_stream(&stream(&[ready()]), c),
        Err(ProtoError::Truncated)
    );
    assert_eq!(check_guest_stream(&[], c), Err(ProtoError::Truncated));
}

#[test]
fn artifacts_must_match_their_declared_size() {
    let c = Caps::default();
    let longer = vec![
        ready(),
        GuestFrame::ArtifactStart(ArtifactStart {
            name: "a".into(),
            size: 2,
        }),
        GuestFrame::ArtifactChunk(vec![1, 2, 3]),
    ];
    assert_eq!(
        check_guest_stream(&stream(&longer), c),
        Err(ProtoError::Cap("artifact longer than its size"))
    );
    let shorter = vec![
        ready(),
        GuestFrame::ArtifactStart(ArtifactStart {
            name: "a".into(),
            size: 2,
        }),
        GuestFrame::ArtifactChunk(vec![1]),
        GuestFrame::ArtifactEnd,
    ];
    assert_eq!(
        check_guest_stream(&stream(&shorter), c),
        Err(ProtoError::Order("artifact shorter than its size"))
    );
}

#[test]
fn caps_hold() {
    let small = Caps {
        out_bytes: 10,
        artifacts: 2,
        artifact_bytes: 5,
        stats_frames: 1,
    };
    let out = vec![
        ready(),
        GuestFrame::Out(STDOUT, vec![0; 6]),
        GuestFrame::Out(STDERR, vec![0; 5]),
        exit0(),
    ];
    assert_eq!(
        check_guest_stream(&stream(&out), small),
        Err(ProtoError::Cap("output"))
    );
    let stats = vec![
        ready(),
        GuestFrame::Stats(Stats::default()),
        GuestFrame::Stats(Stats::default()),
        exit0(),
    ];
    assert_eq!(
        check_guest_stream(&stream(&stats), small),
        Err(ProtoError::Cap("stats frames"))
    );
    let mut f = vec![ready()];
    for n in ["a", "b", "c"] {
        f.extend(artifact(n, b""));
    }
    f.push(exit0());
    assert_eq!(
        check_guest_stream(&stream(&f), small),
        Err(ProtoError::Cap("artifact count"))
    );
    let big = vec![
        ready(),
        GuestFrame::ArtifactStart(ArtifactStart {
            name: "a".into(),
            size: 6,
        }),
    ];
    assert_eq!(
        check_guest_stream(&stream(&big), small),
        Err(ProtoError::Cap("artifact bytes"))
    );
    let huge = vec![
        ready(),
        GuestFrame::ArtifactStart(ArtifactStart {
            name: "a".into(),
            size: u64::MAX,
        }),
    ];
    assert_eq!(
        check_guest_stream(&stream(&huge), Caps::default()),
        Err(ProtoError::Cap("artifact bytes"))
    );
    let mut dup = vec![ready()];
    dup.extend(artifact("a", b""));
    dup.extend(artifact("a", b""));
    assert_eq!(
        check_guest_stream(&stream(&dup), Caps::default()),
        Err(ProtoError::Name("duplicate"))
    );
}

#[test]
fn a_failed_session_refuses_everything_after() {
    let mut s = GuestSession::new(Caps::default());
    assert!(s.feed(exit0()).is_err());
    assert!(s.ended());
    assert!(s.feed(ready()).is_err());
}

// ------------------------------------------------------------ fuzz-ish

/// Random and mutated input never panics, and every error is a value.
/// (The real fuzzing is `fuzz/`; this keeps a floor in every test run.)
#[test]
fn random_and_mutated_streams_never_panic() {
    let mut r = Rng(0x5eed_0003);
    let mut f = vec![ready(), GuestFrame::Out(STDOUT, b"x".to_vec())];
    f.extend(artifact("o/a", b"abc"));
    f.push(exit0());
    let good = stream(&f);
    for _ in 0..20_000 {
        let b = match r.below(3) {
            0 => r.bytes(256),
            _ => {
                let mut b = good.clone();
                for _ in 0..1 + r.below(4) {
                    let i = r.below(b.len() as u64) as usize;
                    match r.below(3) {
                        0 => b[i] = r.next() as u8,
                        1 => b.truncate(i),
                        _ => b.insert(i, r.next() as u8),
                    }
                    if b.is_empty() {
                        break;
                    }
                }
                b
            }
        };
        let _ = check_guest_stream(&b, Caps::default());
        let _ = decode_all::<HostFrame>(&b);
    }
}

/// The committed fuzz corpus replays in every test run (Steward, 12-03).
#[test]
fn the_fuzz_corpus_replays() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fuzz/corpus/guest_stream");
    let mut n = 0;
    for e in std::fs::read_dir(&dir).expect("fuzz/corpus/guest_stream is committed") {
        let p = e.unwrap().path();
        if p.is_file() {
            let b = std::fs::read(&p).unwrap();
            let _ = check_guest_stream(&b, Caps::default());
            n += 1;
        }
    }
    assert!(n > 0, "the corpus is empty");
}
