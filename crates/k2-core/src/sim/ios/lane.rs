//! `IosLane`: the iOS Simulator on a Mac daemon (PRD §3.3, L-I), behind the
//! shared [`SimLane`] trait.
//!
//! simctl does device lifecycle, apps, URLs, location, appearance, shake and
//! logs, always with `--set` K2's own device set (`~/.k2/sim/ios/set`). The
//! helper does frames, input and the accessibility tree. Devices are named
//! `K2-<workspace_key>--<model>`. The core owns the box limits, the idle
//! reaper and the records; this lane only runs devices.

use std::collections::{BTreeSet, HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value as J};

use super::helper::{self, FrameSlot, HelperClock, HelperIo, HelperProc, ReceivedUnit, UnitQueue};
use super::simctl::{self, device_name, workspace_of, DeviceState, ProcessRunner, Runner, SimDevice, SimError, SimResult, Simctl, DEVICE_PREFIX};
use super::tree;
use crate::sim::lane::*;
use crate::stream::pixel::PixelLayers;
use crate::stream::{Bytes, EncodedSource, EncodedUnit, LayerSpec, SourceError, SourceSizes};
use crate::brand::{CLI_NAME, PRODUCT_NAME};
use crate::{cli_name, product_name};

/// Xcode versions the helper has been run against end to end (the live
/// test). Others are tried, and the helper refuses clearly if a private
/// API it needs is gone; doctor shows this list.
pub const TESTED_XCODE: &[&str] = &["26.5 (17F42)", "26.6 (17F113)"];

/// The Darwin notification the Simulator's own Shake menu posts.
const SHAKE: &str = "com.apple.UIKit.SimulatorShake";

#[derive(Debug, Clone)]
pub struct IosLaneConfig {
    /// K2's own device set.
    pub set_path: PathBuf,
    /// Where the compiled helper lives.
    pub helper_dir: PathBuf,
}

impl IosLaneConfig {
    /// The standard layout under the sim home (`~/.k2/sim`).
    pub fn under(sim_home: &Path) -> Self {
        let ios = sim_home.join("ios");
        Self { set_path: ios.join("set"), helper_dir: ios.join("bin") }
    }
}

/// Starts a helper for a booted device: `(set, udid, xcode version)`.
pub type HelperFactory = Box<dyn Fn(&Path, &str, &str) -> SimResult<Arc<dyn HelperIo>> + Send + Sync>;

#[derive(Default)]
struct Live {
    helper: Option<Arc<dyn HelperIo>>,
    /// Screen in points and pixels per point, from the helper's hello.
    screen: (f32, f32, f32),
    /// The helper's clock against ours (frame times), from the hello.
    clock: Option<HelperClock>,
    app_id: Option<String>,
    /// Where the last tap landed: what `Type` types into when nothing reports focus.
    last_tap: Option<Point>,
    /// A person's touch-down point, for raw `Touch` phases.
    touch_down: Option<(Point, Instant)>,
    /// bundle id → executable, from the installs this lane did (log predicates).
    executables: HashMap<String, String>,
}

pub struct IosLane {
    cfg: IosLaneConfig,
    simctl: Simctl,
    live: Mutex<HashMap<String, Live>>,
    factory: HelperFactory,
    xcode: Mutex<Option<String>>,
}

const TREE_TIMEOUT: Duration = Duration::from_secs(30);
const INPUT_TIMEOUT: Duration = Duration::from_secs(20);

/// Internal error → the shared error, keeping the teaching message.
pub fn lane_err(e: SimError) -> LaneError {
    let m = e.message;
    match e.code {
        "unsupported_xcode" => LaneError::unavailable(format!("sim_ios_unsupported_xcode: {m} {PRODUCT_NAME}'s helper is tested with Xcode {}.", TESTED_XCODE.join(", "))),
        "unsupported_os" | "no_xcode" | "no_runtime" | "no_swiftc" | "helper_build_failed" => LaneError::unavailable(m),
        "timeout" | "helper_timeout" => LaneError::timeout(m),
        "no_device" | "not_booted" | "helper_gone" | "helper_exited" => LaneError::not_running(m),
        "unsupported" => LaneError::unsupported(m),
        // A Mac node's policy said no (the `ios-node` lane's remote runner).
        "node_refused" => LaneError::node(NodeReason::Refused, m),
        "node_reconnecting" | "node_gone" => LaneError::not_running(m),
        "wrong_platform" | "bad_app" | "bad_request" | "bad_profile" | "unmappable" | "stale_element" | "no_app" => LaneError::invalid(m),
        _ => LaneError::tool(m),
    }
}

trait Lane<T> {
    fn lane(self) -> Result<T, LaneError>;
}
impl<T> Lane<T> for SimResult<T> {
    fn lane(self) -> Result<T, LaneError> {
        self.map_err(lane_err)
    }
}

impl IosLane {
    /// The real lane: `xcrun` for simctl, the compiled helper for the rest.
    pub fn new(cfg: IosLaneConfig) -> Self {
        let runner: Arc<dyn Runner> = Arc::new(ProcessRunner);
        let helper_dir = cfg.helper_dir.clone();
        let build_runner = runner.clone();
        let factory: HelperFactory = Box::new(move |set, udid, xcode| {
            let bin = helper::ensure_built(&helper_dir, build_runner.as_ref(), xcode)?;
            Ok(Arc::new(HelperProc::spawn(&bin, set, udid)?) as Arc<dyn HelperIo>)
        });
        Self::with(cfg, runner, factory)
    }

    /// The lane with injected seams (tests).
    pub fn with(cfg: IosLaneConfig, runner: Arc<dyn Runner>, factory: HelperFactory) -> Self {
        let simctl = Simctl::new(cfg.set_path.clone(), runner);
        Self { cfg, simctl, live: Mutex::new(HashMap::new()), factory, xcode: Mutex::new(None) }
    }

    pub fn config(&self) -> &IosLaneConfig {
        &self.cfg
    }

    fn ensure_set(&self) -> SimResult<()> {
        self.simctl.runner().ensure_dir(&self.cfg.set_path)
    }

    /// `xcodebuild -version` → "26.5 (17F42)", cached.
    pub fn xcode_version(&self) -> SimResult<String> {
        if let Some(v) = self.xcode.lock().unwrap().clone() {
            return Ok(v);
        }
        let out = self.simctl.runner().run("xcrun", &["xcodebuild".into(), "-version".into()], Duration::from_secs(30))?;
        if out.status != 0 {
            return Err(SimError::new("no_xcode", "Xcode isn't ready on this Mac (xcodebuild -version failed). Install Xcode and open it once."));
        }
        let v = parse_xcode_version(&out.stdout).ok_or_else(|| SimError::new("no_xcode", format!("unrecognised xcodebuild -version output: {:?}", out.stdout.trim())))?;
        *self.xcode.lock().unwrap() = Some(v.clone());
        Ok(v)
    }

    /// K2's devices (by name prefix; the set is K2's own anyway).
    fn k2_devices(&self) -> SimResult<Vec<SimDevice>> {
        self.ensure_set()?;
        Ok(self.simctl.devices()?.into_iter().filter(|d| d.name.starts_with(DEVICE_PREFIX)).collect())
    }

    /// The device, which must be one of K2's.
    fn owned(&self, udid: &str) -> SimResult<SimDevice> {
        self.k2_devices()?
            .into_iter()
            .find(|d| d.udid == udid)
            .ok_or_else(|| SimError::new("no_device", format!("{udid} isn't one of {PRODUCT_NAME}'s devices any more. Run {CLI_NAME} sim boot.")))
    }

    /// The live helper for a booted device, started on first need.
    fn helper(&self, udid: &str) -> SimResult<Arc<dyn HelperIo>> {
        if let Some(h) = self.live.lock().unwrap().get(udid).and_then(|l| l.helper.clone()) {
            if h.alive() {
                return Ok(h);
            }
        }
        let d = self.owned(udid)?;
        if d.state != DeviceState::Booted {
            return Err(SimError::new("not_booted", format!("{} isn't running. Run {CLI_NAME} sim boot.", d.name)));
        }
        let xcode = self.xcode_version()?;
        let h = (self.factory)(self.simctl.set_path(), udid, &xcode)?;
        let hello = h.call("hello", json!({}), Duration::from_secs(20))?;
        let replied = Instant::now();
        let f = |p: &str| hello.pointer(p).and_then(J::as_f64).unwrap_or(0.0) as f32;
        let mut live = self.live.lock().unwrap();
        let l = live.entry(udid.to_string()).or_default();
        l.helper = Some(h.clone());
        l.screen = (f("/screen/width"), f("/screen/height"), f("/screen/scale"));
        l.clock = hello.get("clock_ns").and_then(J::as_u64).map(|helper_ns| HelperClock { helper_ns, at: replied });
        Ok(h)
    }

    fn screen(&self, udid: &str) -> (f32, f32, f32) {
        self.live.lock().unwrap().get(udid).map(|l| l.screen).unwrap_or_default()
    }

    fn clock(&self, udid: &str) -> Option<HelperClock> {
        self.live.lock().unwrap().get(udid).and_then(|l| l.clock)
    }

    /// The newest runtime with the profile (a device-type id or name), or the default.
    fn pick(&self, profile: Option<&str>) -> SimResult<(simctl::Runtime, simctl::DeviceType)> {
        let runtimes = self.simctl.ios_runtimes()?;
        let newest = runtimes.first().ok_or_else(no_runtime)?;
        match profile {
            Some(p) => {
                for r in &runtimes {
                    if let Some(t) = r.device_types.iter().find(|t| t.identifier == p || t.name.eq_ignore_ascii_case(p)) {
                        return Ok((r.clone(), t.clone()));
                    }
                }
                let names: Vec<&str> = newest.device_types.iter().filter(|t| t.family == "iPhone").map(|t| t.name.as_str()).collect();
                Err(SimError::new("bad_profile", format!("No iOS device {p:?}. Try one of: {}", names.join(", "))))
            }
            None => default_type(newest).map(|t| (newest.clone(), t)).ok_or_else(no_runtime),
        }
    }

    /// Screen size from the device type's profile.plist: (w_pt, h_pt, scale).
    fn screen_of(&self, t: &simctl::DeviceType) -> Option<(u32, u32, f32)> {
        let plist = Path::new(&t.bundle_path).join("Contents/Resources/profile.plist");
        let args: Vec<String> = vec!["-convert".into(), "json".into(), "-o".into(), "-".into(), plist.to_string_lossy().into_owned()];
        let out = self.simctl.runner().run("/usr/bin/plutil", &args, Duration::from_secs(10)).ok()?;
        let v: J = serde_json::from_str(&out.stdout).ok()?;
        let scale = v.get("mainScreenScale")?.as_f64()?;
        let w = v.get("mainScreenWidth")?.as_f64()? / scale;
        let h = v.get("mainScreenHeight")?.as_f64()? / scale;
        Some((w.round() as u32, h.round() as u32, scale as f32))
    }

    fn profile(&self, r: &simctl::Runtime, t: &simctl::DeviceType, default: bool) -> DeviceProfile {
        let (w, h, s) = self.screen_of(t).unwrap_or((0, 0, 0.0));
        DeviceProfile { id: t.identifier.clone(), name: t.name.clone(), width_pt: w, height_pt: h, scale: s, os: r.name.clone(), default }
    }

    /// Type text as a keyboard would, checked against the field it went
    /// into; falls back to setting the value through accessibility when
    /// the keyboard path can't (a character with no US key, or HID input
    /// not arriving, as Xcode 27's Device Hub may cause, M-A17). A secret
    /// is always set, never typed key by key.
    fn type_text(&self, h: &dyn HelperIo, hint: Option<Point>, text: &str, secret: bool) -> SimResult<&'static str> {
        let mut args = json!({});
        if let Some(p) = hint {
            args = json!({"x": p.x, "y": p.y});
        }
        let target = match h.call("focus", args, INPUT_TIMEOUT) {
            Ok(v) => v.get("frame").cloned().filter(|f| f.as_array().map_or(false, |a| a.len() == 4)),
            Err(e) if e.code == "stale_element" => None,
            Err(e) => return Err(e),
        };
        let Some(frame) = target else {
            if secret {
                return Err(SimError::new("bad_request", concat!("Nothing has focus to put the secret in. Tap the field first (", cli_name!(), " sim tap e3), then type --secret.")));
            }
            return match h.call("type", json!({"text": text}), INPUT_TIMEOUT) {
                Ok(_) => Ok("typed"),
                Err(e) if e.code == "unmappable" => Err(SimError::new("unmappable", format!("{} Tap the field first so {PRODUCT_NAME} can set the text directly.", e.message))),
                Err(e) => Err(e),
            };
        };
        let read = |h: &dyn HelperIo| -> SimResult<(String, bool)> {
            let v = h.call("value", json!({"frame": frame}), INPUT_TIMEOUT)?;
            let secure = v.get("subrole").and_then(J::as_str) == Some("AXSecureTextField");
            let val = tree::effective_value(v.get("value").and_then(J::as_str).map(str::to_string), v.get("placeholder").and_then(J::as_str));
            Ok((val.unwrap_or_default(), secure))
        };
        let (old, secure) = read(h)?;
        // A secure field's value reads as bullets: append to nothing we can see.
        let want = if secure { text.to_string() } else { format!("{old}{text}") };
        if secret {
            h.call("set_value", json!({"frame": frame, "text": want}), INPUT_TIMEOUT)?;
            return Ok("set");
        }
        match h.call("type", json!({"text": text}), INPUT_TIMEOUT) {
            Ok(_) => {}
            Err(e) if e.code == "unmappable" => {
                h.call("set_value", json!({"frame": frame, "text": want}), INPUT_TIMEOUT)?;
                return Ok("set");
            }
            Err(e) => return Err(e),
        }
        if secure {
            return Ok("typed"); // bullets can't be compared; the keystrokes went in
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut seen = old.clone();
        while Instant::now() < deadline {
            seen = read(h)?.0;
            if seen == want {
                return Ok("typed");
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        if seen == old {
            // No keystroke arrived: the HID keyboard path is down. Set it instead.
            h.call("set_value", json!({"frame": frame, "text": want}), INPUT_TIMEOUT)?;
            let after = read(h)?.0;
            if after == want {
                return Ok("set");
            }
            return Err(SimError::new("type_failed", format!("Neither typing nor setting the value reached the field (it shows {after:?}).")));
        }
        Err(SimError::new(
            "type_incomplete",
            format!("Typed {} characters but the field shows {seen:?}; the app may be rewriting input. Read {CLI_NAME} sim tree.", text.chars().count()),
        ))
    }

    /// A person typing on the stream: key events straight away, no focus
    /// lookup, no read-back. Text with a character the US HID keyboard
    /// can't type (an IME commit, `é`) goes in through the pasteboard; the
    /// helper checks the whole string first, so nothing is half-typed.
    fn person_keys(&self, h: &dyn HelperIo, udid: &str, text: &str) -> SimResult<&'static str> {
        match h.call("type", json!({ "text": text }), INPUT_TIMEOUT) {
            Ok(_) => Ok("typed"),
            Err(e) if e.code == "unmappable" => self.paste(h, udid, text).map(|_| "pasted"),
            Err(e) => Err(e),
        }
    }

    /// The device pasteboard gets `text` (simctl pbcopy, over stdin), then
    /// ⌘V on the HID keyboard pastes it into the focused field.
    fn paste(&self, h: &dyn HelperIo, udid: &str, text: &str) -> SimResult<()> {
        self.simctl.pbcopy(udid, text)?;
        h.call("key", paste_args(), INPUT_TIMEOUT).map(|_| ())
    }

    fn set_last_tap(&self, udid: &str, p: Point) {
        self.live.lock().unwrap().entry(udid.to_string()).or_default().last_tap = Some(p);
    }

    fn check_point(&self, udid: &str, p: Point) -> SimResult<()> {
        let (w, h, _) = self.screen(udid);
        if w > 0.0 && (p.x < 0.0 || p.y < 0.0 || p.x > w || p.y > h) {
            return Err(SimError::new("bad_request", format!("{},{} is off the {w}x{h} pt screen", p.x, p.y)));
        }
        Ok(())
    }

    fn booted(&self, d: &SimDevice) -> SimResult<BootedDevice> {
        let (r, t) = match self.simctl.ios_runtimes()?.into_iter().find(|r| r.identifier == d.runtime) {
            Some(r) => {
                let t = r.device_types.iter().find(|t| t.identifier == d.device_type).cloned();
                (r, t)
            }
            None => (simctl::Runtime { identifier: d.runtime.clone(), name: d.runtime.clone(), version: String::new(), device_types: vec![] }, None),
        };
        let profile = match t {
            Some(t) => self.profile(&r, &t, false),
            None => DeviceProfile { id: d.device_type.clone(), name: model_of(&d.name), width_pt: 0, height_pt: 0, scale: 0.0, os: r.name.clone(), default: false },
        };
        Ok(BootedDevice { device_id: d.udid.clone(), profile, pid: None, lane_state: json!({"name": d.name}) })
    }
}

fn parse_xcode_version(s: &str) -> Option<String> {
    let mut lines = s.lines();
    let ver = lines.next()?.strip_prefix("Xcode ")?.trim().to_string();
    let build = lines.find_map(|l| l.strip_prefix("Build version ")).map(str::trim);
    Some(match build {
        Some(b) => format!("{ver} ({b})"),
        None => ver,
    })
}

fn no_runtime() -> SimError {
    SimError::new("no_runtime", "No iOS Simulator runtime is installed. Install one in Xcode (Settings → Components) or run: xcodebuild -downloadPlatform iOS")
}

/// The plainest current iPhone ("iPhone 17" over "iPhone 17 Pro").
fn default_type(r: &simctl::Runtime) -> Option<simctl::DeviceType> {
    let phones: Vec<&simctl::DeviceType> = r.device_types.iter().filter(|t| t.family == "iPhone").collect();
    let plain = phones
        .iter()
        .filter_map(|t| t.name.strip_prefix("iPhone ").and_then(|n| n.parse::<u32>().ok()).map(|n| (n, *t)))
        .max_by_key(|(n, _)| *n)
        .map(|(_, t)| t.clone());
    plain.or_else(|| phones.first().map(|t| (*t).clone()))
}

fn model_of(name: &str) -> String {
    name.split_once("--").map(|(_, m)| m.replace('-', " ")).unwrap_or_default()
}

/// Bundle ids go into a log predicate: keep them to the characters bundle ids use.
fn checked_app_id(id: &str) -> SimResult<&str> {
    if !id.is_empty() && id.len() <= 255 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_')) {
        Ok(id)
    } else {
        Err(SimError::new("bad_request", format!("{id:?} isn't a bundle id")))
    }
}

/// Reads one key from an Info.plist with `plutil` (binary or XML).
fn plist_string(runner: &dyn Runner, plist: &Path, key: &str) -> Option<String> {
    let args: Vec<String> = vec!["-extract".into(), key.into(), "raw".into(), "-o".into(), "-".into(), plist.to_string_lossy().into_owned()];
    let out = runner.run("/usr/bin/plutil", &args, Duration::from_secs(10)).ok()?;
    let v = out.stdout.trim().to_string();
    (out.status == 0 && !v.is_empty()).then_some(v)
}

/// HID keyboard usages for the non-text keys.
fn key_usage(k: Key) -> u32 {
    match k {
        Key::Enter => 0x28,
        Key::Escape => 0x29,
        Key::Backspace => 0x2A,
        Key::Tab => 0x2B,
        Key::Delete => 0x4C,
        Key::ArrowRight => 0x4F,
        Key::ArrowLeft => 0x50,
        Key::ArrowDown => 0x51,
        Key::ArrowUp => 0x52,
    }
}

/// HID usage of a lowercase letter (`a` = 0x04).
fn letter_usage(c: char) -> u32 {
    debug_assert!(c.is_ascii_lowercase(), "{c:?}");
    c as u32 - 'a' as u32 + 0x04
}

/// The helper's `key` request for a named key with Shift / Option.
fn key_args(k: Key, m: KeyMods) -> J {
    json!({ "usage": key_usage(k), "shift": m.shift, "alt": m.alt })
}

/// ⌘<letter> (⇧⌘Z for redo): what an iPhone with a hardware keyboard
/// takes for editing.
fn edit_args(op: EditOp) -> J {
    let (c, shift) = op.chord();
    json!({ "usage": letter_usage(c), "shift": shift, "cmd": true })
}

/// ⌘V.
fn paste_args() -> J {
    json!({ "usage": letter_usage('v'), "cmd": true })
}

/// Pulls the helper's newest JPEG; dropping it stops the capture.
struct IosFrames {
    helper: Arc<dyn HelperIo>,
    slot: Arc<FrameSlot>,
    width_pt: f32,
    native_px: f32,
    clock: Option<HelperClock>,
}

/// The helper's `scale` for `opts`: 1 / pixels-per-point for points
/// (fix 1a: a 402 pt, 3x iPhone streams 402 px), 1 for native, lowered
/// further by `max_width_px`. Clamped to the helper's own floor of 0.1
/// (M-12), so the two sides agree.
pub fn frame_scale(opts: FrameOpts, width_pt: f32, native_px: f32) -> f32 {
    if native_px <= 0.0 {
        return 1.0;
    }
    let mut s = match opts.size {
        FrameSize::Points if width_pt > 0.0 => width_pt / native_px,
        _ => 1.0,
    };
    if let Some(w) = opts.max_width_px {
        s = s.min(w as f32 / native_px);
    }
    s.clamp(0.1, 1.0)
}

impl IosFrames {
    fn configure(&self, opts: FrameOpts) -> SimResult<()> {
        let scale = frame_scale(opts, self.width_pt, self.native_px);
        self.helper.call("frames", json!({"on": true, "fps": opts.max_fps.clamp(1, 60), "scale": scale, "quality": 0.7}), INPUT_TIMEOUT).map(|_| ())
    }
}

impl FrameSource for IosFrames {
    fn next_frame(&mut self, wait: Duration) -> Result<Option<Frame>, LaneError> {
        match self.slot.take(wait) {
            Ok(Some(f)) => {
                // Capture time on the helper's clock (M-11): `age_ms` then
                // counts the helper's copy, encode and pipe too.
                let (captured_at, emitted_at) = match self.clock {
                    Some(c) => (c.to_instant(f.captured_ns, f.received_at), Some(c.to_instant(f.emitted_ns, f.received_at))),
                    None => (f.received_at, None),
                };
                Ok(Some(Frame {
                    width_px: f.width,
                    height_px: f.height,
                    scale: if self.width_pt > 0.0 { f.width as f32 / self.width_pt } else { 1.0 },
                    orientation: Orientation::Portrait,
                    seq: f.seq,
                    captured_at,
                    stamps: FrameStamps { emitted_at, received_at: Some(f.received_at) },
                    data: FrameData::Jpeg(f.jpeg),
                }))
            }
            Ok(None) => Ok(None),
            Err(()) => Err(LaneError::not_running("The Simulator helper stopped; the device may have shut down.")),
        }
    }

    fn retune(&mut self, opts: FrameOpts) {
        let _ = self.configure(opts);
    }
}

impl Drop for IosFrames {
    fn drop(&mut self) {
        let _ = self.helper.call("frames", json!({"on": false}), Duration::from_secs(5));
        self.helper.frame_slot(None);
    }
}

/// An overflowed layer's automatic keyframe ask: at most one per layer per
/// this. Its viewers' gates see the seq gap and hold until the key.
pub const OVERFLOW_KEY_GAP: Duration = Duration::from_secs(1);

/// Protocol 4 (fix 1, S3b): the helper's own H.264 (VideoToolbox, straight
/// from the framebuffer) as the stream engine's source, relayed with no
/// daemon encode. The hub's layer list goes to the helper as it is
/// (explicit pixel widths; the helper scales, keeping the aspect); units
/// come off the helper's [`UnitQueue`] with their times on the daemon's
/// clock. Dropping it turns every layer off.
struct IosUnits {
    helper: Arc<dyn HelperIo>,
    units: Arc<UnitQueue>,
    clock: Option<HelperClock>,
    /// The screen in portrait points and pixels per point (the hello).
    screen: (f32, f32, f32),
    /// The newest unit is wider than tall.
    landscape: bool,
    /// The list the helper has now.
    layers: Vec<LayerSpec>,
    /// Layers on a codec the helper doesn't encode (its `codecs`).
    failed: VecDeque<(u8, String)>,
    /// Layers the queue dropped that still need their keyframe ask, and
    /// each layer's last such ask.
    overflowed: BTreeSet<u8>,
    overflow_asked: HashMap<u8, Instant>,
}

impl IosUnits {
    fn new(helper: Arc<dyn HelperIo>, units: Arc<UnitQueue>, clock: Option<HelperClock>, screen: (f32, f32, f32)) -> Self {
        // A last hub's units still in the queue belong to its layers.
        while let Ok(Some(_)) = units.take(Duration::ZERO) {}
        let _ = units.take_key_wanted();
        IosUnits { helper, units, clock, screen, landscape: false, layers: Vec::new(), failed: VecDeque::new(), overflowed: BTreeSet::new(), overflow_asked: HashMap::new() }
    }

    /// The screen in points for the newest unit's orientation.
    fn points(&self) -> (f32, f32) {
        let (w, h, _) = self.screen;
        if self.landscape {
            (h, w)
        } else {
            (w, h)
        }
    }

    /// S3a's queue asks for a keyframe on a layer it had to drop; this
    /// throttles that to one per layer per [`OVERFLOW_KEY_GAP`] (an ask
    /// that has to wait goes when the gap is up).
    fn ask_overflowed(&mut self, now: Instant) {
        self.overflowed.extend(self.units.take_key_wanted());
        let due: Vec<u8> = self.overflowed.iter().copied().filter(|l| self.overflow_asked.get(l).is_none_or(|t| now.saturating_duration_since(*t) >= OVERFLOW_KEY_GAP)).collect();
        for layer in due {
            self.overflowed.remove(&layer);
            if !self.layers.iter().any(|l| l.id == layer && l.on) {
                continue; // gone since: nothing to resume
            }
            self.overflow_asked.insert(layer, now);
            let _ = self.helper.request_keyframe(layer, None);
        }
    }

    fn unit(&mut self, r: ReceivedUnit) -> EncodedUnit {
        let pulled_at = Instant::now();
        let (captured_at, emitted_at) = r.times(self.clock);
        let h = r.unit.header;
        self.landscape = h.width > h.height;
        let (wpt, hpt) = self.points();
        EncodedUnit {
            codec: h.codec,
            key: h.key,
            source_start: h.source_start,
            layer: h.layer,
            width: h.width,
            height: h.height,
            width_pt: wpt.round() as u32,
            height_pt: hpt.round() as u32,
            seq: h.seq,
            captured_at,
            stamps: FrameStamps { emitted_at, received_at: Some(r.received_at) },
            pulled_at,
            encode: None, // the helper encoded it
            data: Bytes::from(r.unit.data),
        }
    }
}

impl EncodedSource for IosUnits {
    fn next_unit(&mut self, wait: Duration) -> Result<Option<EncodedUnit>, SourceError> {
        if let Some((layer, why)) = self.failed.pop_front() {
            return Err(SourceError::LayerFailed { layer, why });
        }
        self.ask_overflowed(Instant::now());
        match self.units.take(wait) {
            Ok(Some(r)) => Ok(Some(self.unit(r))),
            Ok(None) => Ok(None),
            Err(()) => Err(SourceError::Ended(LaneError::not_running("The Simulator helper stopped; the device may have shut down."))),
        }
    }

    fn set_layers(&mut self, layers: &[LayerSpec]) {
        // A layer on a codec the helper said it can't encode would make it
        // refuse the whole list: that layer fails (its viewers go to JPEG)
        // and the rest go as they are.
        let codecs = self.helper.codecs();
        let mut send = Vec::with_capacity(layers.len());
        for l in layers {
            if l.on && !codecs.is_empty() && !codecs.contains(&l.codec) {
                if !self.failed.iter().any(|(id, _)| *id == l.id) {
                    let have: Vec<&str> = codecs.iter().map(|c| c.as_str()).collect();
                    self.failed.push_back((l.id, format!("the Simulator helper can't encode {} (it has {})", l.codec.as_str(), have.join(", "))));
                }
                continue;
            }
            send.push(*l);
        }
        self.layers = send;
        let _ = self.helper.set_layers(&self.layers);
    }

    fn request_keyframe(&mut self, layer: u8, since: Option<Instant>) {
        let since_ns = since.and_then(|t| self.clock.map(|c| c.to_helper_ns(t)));
        let _ = self.helper.request_keyframe(layer, since_ns);
    }

    fn sizes(&self) -> Option<SourceSizes> {
        let (w, _) = self.points();
        let native = (w * self.screen.2).round() as u32;
        (w > 0.0).then(|| SourceSizes { points: w.round() as u32, native_px: (native > 0).then_some(native) })
    }
}

impl Drop for IosUnits {
    fn drop(&mut self) {
        let _ = self.helper.set_layers(&[]);
    }
}

impl IosLane {
    /// The helper's own units for the stream engine, when it negotiated
    /// protocol 4 (`K2_SIM_HELPER_ENCODE=0` holds the gate at 3) and its
    /// hello gave the screen; else `None`: protocol 3's JPEG frames through
    /// the daemon's encoder, as before.
    fn native_units(&self, udid: &str) -> SimResult<Option<IosUnits>> {
        let h = self.helper(udid)?;
        let screen = self.screen(udid);
        if h.protocol() < 4 || screen.0 <= 0.0 || screen.2 <= 0.0 {
            return Ok(None);
        }
        let Some(units) = h.units() else { return Ok(None) };
        Ok(Some(IosUnits::new(h, units, self.clock(udid), screen)))
    }
}

impl SimLane for IosLane {
    fn kind(&self) -> LaneKind {
        LaneKind::Ios
    }

    fn probe(&self) -> LaneProbe {
        let mut p = LaneProbe { lane: LaneKind::Ios, usable: false, ready: false, needs: vec![], detail: None, versions: vec![], setup: None };
        if !cfg!(target_os = "macos") {
            p.detail = Some("The iOS Simulator needs a Mac with Xcode.".into());
            return p;
        }
        let xcode = match self.xcode_version() {
            Ok(v) => v,
            Err(e) => {
                p.detail = Some(e.message);
                p.needs.push(LaneNeed::OwnerStep { what: "Install Xcode from the App Store, open it once (accept its licence and let it install its components), then point the developer tools at it (the command-line tools alone have no Simulator)".into(), command: "sudo xcode-select -s /Applications/Xcode.app".into() });
                return p;
            }
        };
        p.versions.push(("xcode".into(), xcode.clone()));
        p.versions.push(("xcode-tested".into(), TESTED_XCODE.join(", ")));
        let runtimes = match self.simctl.ios_runtimes() {
            Ok(r) => r,
            Err(e) => {
                p.detail = Some(e.message);
                return p;
            }
        };
        p.usable = true;
        match runtimes.first() {
            Some(r) => p.versions.push(("ios-runtime".into(), r.name.clone())),
            None => p.needs.push(LaneNeed::OwnerStep { what: "Install an iOS Simulator runtime".into(), command: "xcodebuild -downloadPlatform iOS".into() }),
        }
        let swiftc = self.simctl.runner().run("xcrun", &["--find".into(), "swiftc".into()], Duration::from_secs(30));
        if !matches!(swiftc, Ok(ref o) if o.status == 0) {
            p.needs.push(LaneNeed::OwnerStep { what: concat!("Install Xcode's command-line tools (", product_name!(), " builds its Simulator helper with them)").into(), command: "xcode-select --install".into() });
        }
        p.ready = p.needs.is_empty();
        let tested = TESTED_XCODE.contains(&xcode.as_str());
        p.detail = Some(if tested {
            format!("Xcode {xcode}; {PRODUCT_NAME}'s Simulator helper builds on first use")
        } else {
            format!("Xcode {xcode} is untested (tested: {}); {PRODUCT_NAME} checks the private APIs it needs at start and refuses clearly if one is gone", TESTED_XCODE.join(", "))
        });
        p
    }

    fn install(&self, _licence_accepted: &[String], progress: &(dyn Fn(u64, u64) + Sync)) -> Result<(), LaneError> {
        // Nothing to download: build the helper now so the first boot is quick.
        let xcode = self.xcode_version().lane()?;
        progress(0, 1);
        helper::ensure_built(&self.cfg.helper_dir, self.simctl.runner().as_ref(), &xcode).lane()?;
        progress(1, 1);
        Ok(())
    }

    fn profiles(&self) -> Result<Vec<DeviceProfile>, LaneError> {
        let runtimes = self.simctl.ios_runtimes().lane()?;
        let newest = runtimes.first().ok_or_else(no_runtime).lane()?;
        let default = default_type(newest).map(|t| t.identifier);
        let mut out: Vec<DeviceProfile> = newest
            .device_types
            .iter()
            .filter(|t| t.family == "iPhone") // tablets later (PRD §2.2)
            .map(|t| self.profile(newest, t, Some(&t.identifier) == default.as_ref()))
            .collect();
        out.sort_by_key(|p| !p.default);
        Ok(out)
    }

    fn boot(&self, req: &BootRequest) -> Result<BootedDevice, LaneError> {
        if simctl::fold(&req.workspace_key).is_empty() {
            return Err(LaneError::invalid("boot needs a workspace key"));
        }
        let (runtime, dtype) = self.pick(req.profile_id.as_deref()).lane()?;
        let name = device_name(&req.workspace_key, &dtype.name);
        let devices = self.k2_devices().lane()?;
        let udid = match devices.iter().find(|d| d.name == name) {
            Some(d) => d.udid.clone(),
            None => self.simctl.create(&name, &dtype.identifier, &runtime.identifier).lane()?,
        };
        let started = Instant::now();
        self.simctl.boot(&udid).lane()?;
        let left = req.boot_timeout.saturating_sub(started.elapsed()).max(Duration::from_secs(5));
        self.simctl.bootstatus(&udid, left).lane()?;
        self.live.lock().unwrap().insert(udid.clone(), Live::default());
        let d = self.owned(&udid).lane()?;
        let mut b = self.booted(&d).lane()?;
        b.profile = self.profile(&runtime, &dtype, b.profile.default);
        Ok(b)
    }

    fn adopt(&self, dev: &DeviceRef) -> Result<Option<BootedDevice>, LaneError> {
        let d = match self.k2_devices().lane()?.into_iter().find(|d| d.udid == dev.device_id) {
            Some(d) if d.state == DeviceState::Booted => d,
            _ => return Ok(None),
        };
        self.live.lock().unwrap().entry(d.udid.clone()).or_default();
        self.booted(&d).lane().map(Some)
    }

    fn stop(&self, dev: &DeviceRef) -> Result<(), LaneError> {
        self.owned(&dev.device_id).lane()?;
        // Dropping the helper closes its stdin; it also exits when the device stops.
        self.live.lock().unwrap().remove(&dev.device_id);
        self.simctl.shutdown(&dev.device_id).lane()
    }

    fn erase(&self, workspace_key: &str, data_dir: &Path) -> Result<(), LaneError> {
        let ws = simctl::fold(workspace_key);
        if ws.is_empty() {
            return Err(LaneError::invalid("erase needs a workspace key"));
        }
        for d in self.k2_devices().lane()?.into_iter().filter(|d| workspace_of(&d.name) == Some(ws.as_str())) {
            self.live.lock().unwrap().remove(&d.udid);
            if d.state != DeviceState::Shutdown {
                self.simctl.shutdown(&d.udid).lane()?;
            }
            self.simctl.delete(&d.udid).lane()?;
        }
        self.simctl.runner().remove_dir_all(data_dir).lane()
    }

    fn install_app(&self, dev: &DeviceRef, artifact: &Path) -> Result<InstallOutcome, LaneError> {
        let plist = artifact.join("Info.plist");
        let runner = self.simctl.runner().clone();
        if artifact.extension().and_then(|e| e.to_str()) != Some("app") || !runner.is_dir(artifact) || !runner.is_file(&plist) {
            return Err(LaneError::invalid(format!(
                "{} isn't an iOS .app bundle (a folder ending in .app with an Info.plist). Build for the Simulator, then pass the .app from the build folder.",
                artifact.display()
            )));
        }
        let app_id = plist_string(runner.as_ref(), &plist, "CFBundleIdentifier").ok_or_else(|| LaneError::invalid(format!("{} has no CFBundleIdentifier", plist.display())))?;
        checked_app_id(&app_id).lane()?;
        let version = plist_string(runner.as_ref(), &plist, "CFBundleShortVersionString");
        let exe = plist_string(runner.as_ref(), &plist, "CFBundleExecutable");
        self.owned(&dev.device_id).lane()?;
        let replaced = self.simctl.has_app(&dev.device_id, &app_id).lane()?;
        self.simctl.install(&dev.device_id, artifact).lane()?;
        if let Some(exe) = exe {
            self.live.lock().unwrap().entry(dev.device_id.clone()).or_default().executables.insert(app_id.clone(), exe);
        }
        Ok(InstallOutcome { app_id, version, replaced })
    }

    fn launch(&self, dev: &DeviceRef, app_id: &str) -> Result<(), LaneError> {
        let app_id = checked_app_id(app_id).lane()?;
        self.simctl.launch(&dev.device_id, app_id).lane()?;
        self.live.lock().unwrap().entry(dev.device_id.clone()).or_default().app_id = Some(app_id.to_string());
        Ok(())
    }

    fn terminate(&self, dev: &DeviceRef, app_id: &str) -> Result<(), LaneError> {
        self.simctl.terminate(&dev.device_id, checked_app_id(app_id).lane()?).lane()
    }

    fn tree(&self, dev: &DeviceRef) -> Result<RawTree, LaneError> {
        let t = Instant::now();
        let h = self.helper(&dev.device_id).lane()?;
        let reply = h.call("tree", json!({"grid": "auto"}), TREE_TIMEOUT).lane()?;
        let root = tree::from_helper(&reply).lane()?;
        let (w, hh, _) = self.screen(&dev.device_id);
        let app_id = self.live.lock().unwrap().get(&dev.device_id).and_then(|l| l.app_id.clone());
        Ok(RawTree { width_pt: w, height_pt: hh, app_id, title: None, roots: vec![root], took_ms: t.elapsed().as_millis() as u64 })
    }

    fn act(&self, dev: &DeviceRef, action: &Action) -> Result<(), LaneError> {
        let id = dev.device_id.as_str();
        match action {
            Action::OpenUrl { url } => self.simctl.open_url(id, url).lane(),
            Action::Location { lat, lon } => {
                if !(-90.0..=90.0).contains(lat) || !(-180.0..=180.0).contains(lon) {
                    return Err(LaneError::invalid(format!("{lat},{lon} isn't a latitude,longitude")));
                }
                self.simctl.location(id, *lat, *lon).lane()
            }
            Action::Appearance { appearance } => self.simctl.appearance(id, *appearance == Appearance::Dark).lane(),
            Action::Rotate { orientation: Orientation::Portrait } => Ok(()),
            Action::Rotate { .. } => Err(LaneError::unsupported("Rotating isn't available on the iOS lane yet; the device stays in portrait.")),
            Action::Button { button } => match button {
                Button::Home => self.helper(id).lane()?.call("button", json!({"name": "home"}), INPUT_TIMEOUT).map(|_| ()).lane(),
                Button::Lock => self.helper(id).lane()?.call("button", json!({"name": "lock"}), INPUT_TIMEOUT).map(|_| ()).lane(),
                Button::DevMenu => self.simctl.notify(id, SHAKE).lane(),
                Button::Back => Err(LaneError::unsupported(concat!("iPhones have no Back button. Tap the app's own back control (find it with ", cli_name!(), " sim tree), or swipe right from the left edge."))),
                Button::VolumeUp | Button::VolumeDown | Button::AppSwitch => Err(LaneError::unsupported(format!("{button:?} isn't available on the iOS lane yet."))),
            },
            Action::Tap { at } => {
                let h = self.helper(id).lane()?;
                self.check_point(id, *at).lane()?;
                h.call("tap", json!({"x": at.x, "y": at.y}), INPUT_TIMEOUT).lane()?;
                self.set_last_tap(id, *at);
                Ok(())
            }
            Action::LongPress { at, hold } => {
                let h = self.helper(id).lane()?;
                self.check_point(id, *at).lane()?;
                h.call("tap", json!({"x": at.x, "y": at.y, "hold_ms": hold.as_millis() as u64}), INPUT_TIMEOUT).lane()?;
                self.set_last_tap(id, *at);
                Ok(())
            }
            Action::Swipe { from, to, duration } => {
                let h = self.helper(id).lane()?;
                self.check_point(id, *from).lane()?;
                self.check_point(id, *to).lane()?;
                h.call("swipe", json!({"x1": from.x, "y1": from.y, "x2": to.x, "y2": to.y, "ms": duration.as_millis() as u64}), INPUT_TIMEOUT).map(|_| ()).lane()
            }
            Action::Touch { phase, at } => {
                let h = self.helper(id).lane()?;
                let down = !matches!(phase, TouchPhase::Up);
                let args = json!({"down": down, "x": at.x, "y": at.y});
                // Fix 3: a gesture's down and moves don't wait for the
                // helper's reply; its up does, and reports any move the
                // helper refused since the down.
                let fast = crate::sim::manager::input_fast();
                match phase {
                    TouchPhase::Down if fast => {
                        let _ = h.take_input_error(); // a new gesture starts clean
                        h.notify("touch", args).lane()?;
                    }
                    TouchPhase::Move if fast => h.notify("touch", args).lane()?,
                    _ => {
                        h.call("touch", args, INPUT_TIMEOUT).lane()?;
                    }
                }
                let refused = if matches!(phase, TouchPhase::Up) { h.take_input_error() } else { None };
                let mut live = self.live.lock().unwrap();
                let l = live.entry(id.to_string()).or_default();
                match phase {
                    TouchPhase::Down => l.touch_down = Some((*at, Instant::now())),
                    TouchPhase::Move => {}
                    TouchPhase::Up => {
                        // A short, still press is a tap: remember where, for Type.
                        if let Some((p, _)) = l.touch_down.take() {
                            if (p.x - at.x).abs() < 10.0 && (p.y - at.y).abs() < 10.0 {
                                l.last_tap = Some(*at);
                            }
                        }
                    }
                }
                match refused {
                    Some(e) => Err(lane_err(e)),
                    None => Ok(()),
                }
            }
            // The helper sends one finger; pinch waits until two-finger
            // Indigo messages are proven on a real Simulator.
            Action::TwoTouch { .. } => Err(LaneError::unsupported("Pinch isn't available on this device yet.")),
            Action::Key { key, mods } => self.helper(id).lane()?.call("key", key_args(*key, *mods), INPUT_TIMEOUT).map(|_| ()).lane(),
            Action::Edit { op } => self.helper(id).lane()?.call("key", edit_args(*op), INPUT_TIMEOUT).map(|_| ()).lane(),
            Action::Keystrokes { text } => {
                let h = self.helper(id).lane()?;
                self.person_keys(h.as_ref(), id, text.expose()).map(|_| ()).lane()
            }
            Action::Paste { text } => {
                let h = self.helper(id).lane()?;
                self.paste(h.as_ref(), id, text.expose()).lane()
            }
            Action::Type { text } => {
                let h = self.helper(id).lane()?;
                let hint = self.live.lock().unwrap().get(id).and_then(|l| l.last_tap);
                self.type_text(h.as_ref(), hint, text.expose(), text.secret).map(|_| ()).lane()
            }
        }
    }

    fn screenshot(&self, dev: &DeviceRef) -> Result<Frame, LaneError> {
        let h = self.helper(&dev.device_id).lane()?;
        let runner = self.simctl.runner().clone();
        runner.ensure_dir(&dev.data_dir).lane()?;
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let path = dev.data_dir.join(format!(".shot-{}-{nanos}.png", std::process::id()));
        let v = h.call("image", json!({"path": path.to_string_lossy(), "scale": 1.0}), INPUT_TIMEOUT).lane();
        let bytes = runner.read(&path);
        let _ = runner.remove_file(&path);
        let v = v?;
        let bytes = bytes.map_err(|e| LaneError::tool(format!("the helper wrote no screenshot: {}", e.message)))?;
        let (wpt, _, scale) = self.screen(&dev.device_id);
        let w = v.get("width").and_then(J::as_u64).unwrap_or(0) as u32;
        Ok(Frame {
            width_px: w,
            height_px: v.get("height").and_then(J::as_u64).unwrap_or(0) as u32,
            scale: if wpt > 0.0 { w as f32 / wpt } else { scale },
            orientation: Orientation::Portrait,
            seq: 0,
            captured_at: Instant::now(),
            stamps: Default::default(),
            data: FrameData::Png(bytes),
        })
    }

    fn frames(&self, dev: &DeviceRef, opts: FrameOpts) -> Result<Box<dyn FrameSource>, LaneError> {
        let h = self.helper(&dev.device_id).lane()?;
        let (w, _, scale) = self.screen(&dev.device_id);
        let slot = Arc::new(FrameSlot::default());
        h.frame_slot(Some(slot.clone()));
        let src = IosFrames { helper: h.clone(), slot, width_pt: w, native_px: w * scale, clock: self.clock(&dev.device_id) };
        src.configure(opts).lane()?;
        Ok(Box::new(src))
    }

    /// Protocol 4: the helper's own units ([`IosUnits`]); protocol 3: its
    /// JPEG frames through the daemon's encoder (the default).
    fn stream_source(&self, dev: &DeviceRef, opts: FrameOpts, base: FrameSize) -> Result<Box<dyn EncodedSource>, LaneError> {
        if let Some(u) = self.native_units(&dev.device_id).lane()? {
            return Ok(Box::new(u));
        }
        Ok(Box::new(PixelLayers::new(self.frames(dev, opts)?, opts, base)))
    }

    fn logs(&self, dev: &DeviceRef, q: &LogQuery) -> Result<Vec<String>, LaneError> {
        let predicate = match &q.app_id {
            Some(id) => {
                let id = checked_app_id(id).lane()?;
                let exe = self.live.lock().unwrap().get(&dev.device_id).and_then(|l| l.executables.get(id).cloned());
                let process = exe.filter(|e| checked_app_id(e).is_ok()).unwrap_or_else(|| id.rsplit('.').next().unwrap_or(id).to_string());
                Some(format!("subsystem BEGINSWITH \"{id}\" OR process == \"{process}\""))
            }
            None => None,
        };
        self.owned(&dev.device_id).lane()?;
        let since = q.since.unwrap_or(Duration::from_secs(120)).as_secs();
        let raw = self.simctl.log_show(&dev.device_id, since, predicate.as_deref()).lane()?;
        Ok(bound_logs(&raw, q))
    }

    fn alive(&self, dev: &DeviceRef) -> bool {
        matches!(self.k2_devices(), Ok(ds) if ds.iter().any(|d| d.udid == dev.device_id && d.state == DeviceState::Booted))
    }
}

/// Drops `log show`'s headers, applies `grep`, and keeps the most recent
/// lines inside both caps, oldest first. (The core redacts.)
pub fn bound_logs(raw: &str, q: &LogQuery) -> Vec<String> {
    let needle = q.grep.as_ref().map(|g| g.to_lowercase());
    let lines: Vec<&str> = raw
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with("Timestamp") && !l.starts_with("Filtering the log data"))
        .filter(|l| needle.as_ref().map_or(true, |n| l.to_lowercase().contains(n)))
        .collect();
    let mut kept: Vec<String> = Vec::new();
    let mut bytes = 0usize;
    for l in lines.iter().rev() {
        if kept.len() >= q.max_lines || bytes + l.len() + 1 > q.max_bytes {
            break;
        }
        bytes += l.len() + 1;
        kept.push(l.to_string());
    }
    kept.reverse();
    kept
}

#[cfg(test)]
mod tests {
    use super::super::simctl::{FakeRunner, Output};
    use super::*;
    use std::sync::Mutex as M;

    const RUNTIMES: &str = r#"{"runtimes":[{"identifier":"com.apple.CoreSimulator.SimRuntime.iOS-26-5","name":"iOS 26.5","version":"26.5","platform":"iOS","isAvailable":true,
      "supportedDeviceTypes":[{"name":"iPhone 17 Pro","identifier":"t17p","productFamily":"iPhone","bundlePath":"/p/17p"},{"name":"iPhone 17","identifier":"t17","productFamily":"iPhone","bundlePath":"/p/17"},
      {"name":"iPhone 16","identifier":"t16","productFamily":"iPhone","bundlePath":"/p/16"},{"name":"iPad Air 11-inch (M3)","identifier":"tpad","productFamily":"iPad","bundlePath":"/p/pad"}]}]}"#;

    /// A simctl stand-in with a little device state.
    struct World {
        devices: M<Vec<(String, String, &'static str)>>, // udid, name, state
        next: M<u32>,
    }

    fn lane_with(world: Arc<World>, xcode: &'static str) -> (IosLane, Arc<FakeRunner>) {
        lane_with_factory(world, xcode, Box::new(|_, _, _| Err(SimError::new("no_helper_in_this_test", ""))))
    }

    fn lane_with_factory(world: Arc<World>, xcode: &'static str, factory: HelperFactory) -> (IosLane, Arc<FakeRunner>) {
        let w = world.clone();
        let fake = Arc::new(FakeRunner {
            calls: M::new(vec![]),
            answer: Box::new(move |prog, a| {
                let ok = |s: String| Ok(Output { status: 0, stdout: s, stderr: String::new() });
                if prog == "/usr/bin/plutil" {
                    if a[0] == "-convert" {
                        return ok(r#"{"mainScreenWidth":1206,"mainScreenHeight":2622,"mainScreenScale":3}"#.into());
                    }
                    return ok(match a[1].as_str() {
                        "CFBundleIdentifier" => "dev.k2.simfixture".into(),
                        "CFBundleExecutable" => "K2Fixture".into(),
                        "CFBundleShortVersionString" => "1.0".into(),
                        _ => String::new(),
                    });
                }
                if a[0] == "xcodebuild" {
                    return ok(format!("Xcode {xcode}\nBuild version 17F42\n"));
                }
                if a[0] == "--find" || a[0] == "simctl" && a.get(1).map(String::as_str) == Some("help") {
                    return ok("/x\n".into());
                }
                let verb = a.get(3).map(String::as_str).unwrap_or("");
                let mut devs = w.devices.lock().unwrap();
                let set_state = |devs: &mut Vec<(String, String, &'static str)>, id: &str, s: &'static str| {
                    for d in devs.iter_mut() {
                        if d.0 == id {
                            d.2 = s;
                        }
                    }
                };
                match (verb, a.get(5).map(String::as_str)) {
                    ("list", Some("runtimes")) => ok(RUNTIMES.into()),
                    ("list", Some("devices")) => {
                        let list: Vec<J> = devs
                            .iter()
                            .map(|(u, n, s)| json!({"udid": u, "name": n, "state": s, "isAvailable": true, "deviceTypeIdentifier": "t17"}))
                            .collect();
                        ok(json!({"devices": {"com.apple.CoreSimulator.SimRuntime.iOS-26-5": list}}).to_string())
                    }
                    ("create", _) => {
                        let mut n = w.next.lock().unwrap();
                        *n += 1;
                        let u = format!("00000000-0000-0000-0000-{:012}", *n);
                        devs.push((u.clone(), a[4].clone(), "Shutdown"));
                        ok(format!("{u}\n"))
                    }
                    ("boot", _) => {
                        set_state(&mut devs, &a[4], "Booted");
                        ok(String::new())
                    }
                    ("shutdown", _) => {
                        set_state(&mut devs, &a[4], "Shutdown");
                        ok(String::new())
                    }
                    ("delete", _) => {
                        devs.retain(|d| d.0 != a[4]);
                        ok(String::new())
                    }
                    ("get_app_container", _) => Ok(Output { status: 1, stdout: String::new(), stderr: "not installed".into() }),
                    ("spawn", _) => ok("Timestamp               Ty Process[PID:TID]\n2026-10-27 a K2Fixture: hello\n2026-10-27 b K2Fixture: saved\n".into()),
                    _ => ok(String::new()),
                }
            }),
        });
        let cfg = IosLaneConfig { set_path: std::env::temp_dir().join(format!("k2-ios-lane-set-{}", std::process::id())), helper_dir: PathBuf::from("/k2/sim/ios/bin") };
        (IosLane::with(cfg, fake.clone(), factory), fake)
    }

    fn world() -> Arc<World> {
        Arc::new(World { devices: M::new(vec![("USER-DEVICE".into(), "iPhone 17".into(), "Booted")]), next: M::new(0) })
    }

    fn req(key: &str, profile: Option<&str>) -> BootRequest {
        BootRequest {
            workspace_id: format!("id-{key}"),
            workspace_key: key.into(),
            profile_id: profile.map(str::to_string),
            data_dir: std::env::temp_dir().join(format!("k2-ios-data-{key}-{}", std::process::id())),
            boot_timeout: Duration::from_secs(60),
            grant_exempt: false,
        }
    }

    fn dref(b: &BootedDevice, key: &str) -> DeviceRef {
        let r = req(key, None);
        DeviceRef { workspace_id: r.workspace_id, workspace_key: key.into(), device_id: b.device_id.clone(), data_dir: r.data_dir, lane_state: b.lane_state.clone() }
    }

    #[test]
    fn boot_creates_a_named_device_in_k2s_set_and_reuses_it() {
        let w = world();
        let (lane, fake) = lane_with(w.clone(), "26.5");
        let d = lane.boot(&req("ab12", None)).unwrap();
        assert_eq!((d.profile.name.as_str(), d.profile.id.as_str(), d.profile.os.as_str()), ("iPhone 17", "t17", "iOS 26.5"));
        assert_eq!((d.profile.width_pt, d.profile.height_pt, d.profile.scale), (402, 874, 3.0));
        let again = lane.boot(&req("ab12", None)).unwrap();
        assert_eq!(again.device_id, d.device_id);
        let creates = fake.calls.lock().unwrap().iter().filter(|(_, a)| a.get(3).map(String::as_str) == Some("create")).count();
        assert_eq!(creates, 1);
        assert!(w.devices.lock().unwrap().iter().any(|x| x.1 == "K2-ab12--iPhone-17"));
        for (prog, a) in fake.calls.lock().unwrap().iter().filter(|(p, a)| p == "xcrun" && a[0] == "simctl") {
            assert_eq!(&a[..2], &["simctl", "--set"], "{prog} {a:?}");
            assert_eq!(a[2], lane.config().set_path.to_string_lossy(), "{a:?}");
        }
        let pro = lane.boot(&req("ab12", Some("t17p"))).unwrap();
        assert_ne!(pro.device_id, d.device_id, "a different model is its own device");
        assert_eq!(lane_err_code(lane.boot(&req("ab12", Some("Nokia 3310"))).unwrap_err()), "sim_invalid");
    }

    fn lane_err_code(e: LaneError) -> &'static str {
        e.code()
    }

    #[test]
    fn the_persons_own_simulators_are_never_touched() {
        let (lane, _) = lane_with(world(), "26.5");
        let foreign = DeviceRef { workspace_id: "x".into(), workspace_key: "x".into(), device_id: "USER-DEVICE".into(), data_dir: PathBuf::from("/nope"), lane_state: J::Null };
        assert_eq!(lane.stop(&foreign).unwrap_err().code(), "sim_not_running");
        assert_eq!(lane.adopt(&foreign).unwrap(), None);
        assert!(!lane.alive(&foreign));
        assert_eq!(lane.install_app(&foreign, Path::new("/tmp/none.app")).unwrap_err().code(), "sim_invalid");
    }

    #[test]
    fn adopt_stop_and_erase_follow_the_device() {
        let w = world();
        let (lane, fake) = lane_with(w.clone(), "26.5");
        let b = lane.boot(&req("ws1", None)).unwrap();
        let r = dref(&b, "ws1");
        assert!(lane.alive(&r));
        assert_eq!(lane.adopt(&r).unwrap().unwrap().device_id, b.device_id);
        lane.stop(&r).unwrap();
        assert!(!lane.alive(&r));
        assert_eq!(lane.adopt(&r).unwrap(), None, "a stopped device isn't adopted");
        assert!(w.devices.lock().unwrap().iter().any(|d| d.0 == b.device_id), "stop keeps the device and its data");
        std::fs::create_dir_all(&r.data_dir).unwrap();
        lane.erase("ws1", &r.data_dir).unwrap();
        assert!(!w.devices.lock().unwrap().iter().any(|d| d.0 == b.device_id));
        assert!(!r.data_dir.exists());
        assert!(w.devices.lock().unwrap().iter().any(|d| d.0 == "USER-DEVICE"), "erase never touches other devices");
        assert!(!fake.calls.lock().unwrap().iter().any(|(_, a)| a.iter().any(|x| x == "USER-DEVICE")));
    }

    #[test]
    fn install_checks_the_bundle_and_reads_its_id() {
        let (lane, _) = lane_with(world(), "26.5");
        let b = lane.boot(&req("ws2", None)).unwrap();
        let r = dref(&b, "ws2");
        let tmp = std::env::temp_dir().join(format!("k2-ios-install-{}", std::process::id()));
        let app = tmp.join("K2Fixture.app");
        std::fs::create_dir_all(&app).unwrap();
        assert_eq!(lane.install_app(&r, &app).unwrap_err().code(), "sim_invalid", "no Info.plist");
        std::fs::write(app.join("Info.plist"), "<plist/>").unwrap();
        let got = lane.install_app(&r, &app).unwrap();
        assert_eq!((got.app_id.as_str(), got.version.as_deref(), got.replaced), ("dev.k2.simfixture", Some("1.0"), false));
        assert_eq!(lane.install_app(&r, &tmp).unwrap_err().code(), "sim_invalid", "not a .app");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn logs_are_bounded_and_keep_the_newest() {
        let raw = "Timestamp  Ty Process\nFiltering the log data using \"x\"\nl1 boot\nl2 Saved\nl3 saved again\nl4 other\n";
        let q = |grep: Option<&str>, lines: usize, bytes: usize| LogQuery { app_id: None, since: None, grep: grep.map(str::to_string), max_lines: lines, max_bytes: bytes };
        assert_eq!(bound_logs(raw, &q(Some("SAVED"), 1, 1000)), vec!["l3 saved again".to_string()]);
        assert_eq!(bound_logs(raw, &q(None, 100, 1000)).len(), 4);
        assert_eq!(bound_logs(raw, &q(None, 100, 9)), vec!["l4 other".to_string()]);
    }

    #[test]
    fn log_predicates_refuse_injection() {
        let (lane, _) = lane_with(world(), "26.5");
        let b = lane.boot(&req("ws3", None)).unwrap();
        let r = dref(&b, "ws3");
        let q = |app: &str| LogQuery { app_id: Some(app.into()), since: None, grep: None, max_lines: 50, max_bytes: 10_000 };
        assert_eq!(lane.logs(&r, &q("x\" OR 1==1 OR \"")).unwrap_err().code(), "sim_invalid");
        assert_eq!(lane.launch(&r, "a;rm").unwrap_err().code(), "sim_invalid");
        assert_eq!(lane.logs(&r, &q("dev.k2.simfixture")).unwrap().len(), 2);
    }

    #[test]
    fn ios_has_no_back_button_and_says_what_to_do() {
        let (lane, _) = lane_with(world(), "26.5");
        let r = DeviceRef { workspace_id: "x".into(), workspace_key: "x".into(), device_id: "x".into(), data_dir: PathBuf::new(), lane_state: J::Null };
        let e = lane.act(&r, &Action::Button { button: Button::Back }).unwrap_err();
        assert_eq!(e.code(), "sim_unsupported");
        assert!(e.message().contains(&format!("{} sim tree", crate::brand::CLI_NAME)));
        assert!(lane.act(&r, &Action::Rotate { orientation: Orientation::Portrait }).is_ok());
    }

    #[test]
    fn probe_names_xcode_and_flags_an_untested_one() {
        let (lane, _) = lane_with(world(), "26.5");
        let p = lane.probe();
        if cfg!(target_os = "macos") {
            assert!(p.usable && p.ready, "{p:?}");
            assert!(p.versions.contains(&("xcode".to_string(), "26.5 (17F42)".to_string())), "{p:?}");
            assert!(p.detail.as_deref().unwrap().contains("first use"));
            let (lane, _) = lane_with(world(), "99.0");
            let p = lane.probe();
            assert!(p.detail.as_deref().unwrap().contains("untested"), "{p:?}");
        } else {
            assert!(!p.usable);
        }
    }

    #[test]
    fn unsupported_xcode_is_a_clear_unavailable_error() {
        let e = lane_err(SimError::new("unsupported_xcode", "Xcode 28.0 (1A1) lacks what K2's Simulator helper needs: AXPTranslator."));
        assert_eq!(e.code(), "sim_unavailable");
        assert!(e.message().starts_with("sim_ios_unsupported_xcode:") && e.message().contains("28.0") && e.message().contains("26.5"), "{}", e.message());
        assert_eq!(lane_err(SimError::new("no_swiftc", "x")).code(), "sim_unavailable");
        assert_eq!(lane_err(SimError::new("helper_timeout", "x")).code(), "sim_timeout");
    }

    #[test]
    fn xcode_versions_parse() {
        assert_eq!(parse_xcode_version("Xcode 26.5\nBuild version 17F42\n").as_deref(), Some("26.5 (17F42)"));
        assert_eq!(parse_xcode_version("Xcode 27.0\n").as_deref(), Some("27.0"));
        assert_eq!(parse_xcode_version("garbage"), None);
    }

    /// A helper that plays a text field: typing appends unless `hid_dead`.
    struct FakeField {
        value: M<String>,
        hid_dead: bool,
        focused: bool,
        calls: M<Vec<String>>,
    }
    impl HelperIo for FakeField {
        fn call(&self, op: &str, args: J, _t: Duration) -> SimResult<J> {
            self.calls.lock().unwrap().push(op.to_string());
            match op {
                "focus" if self.focused || args.get("x").is_some() => Ok(json!({"ok": true, "role": "AXTextField", "frame": [40, 245, 321, 34]})),
                "focus" => Err(SimError::new("stale_element", "nothing has focus")),
                "value" => {
                    let v = self.value.lock().unwrap().clone();
                    Ok(json!({"ok": true, "role": "AXTextField", "value": if v.is_empty() { "Email".to_string() } else { v }, "placeholder": "Email"}))
                }
                "type" => {
                    let t = args["text"].as_str().unwrap();
                    if t.chars().any(|c| !c.is_ascii()) {
                        return Err(SimError::new("unmappable", "no US-keyboard key for U+00E9"));
                    }
                    if !self.hid_dead {
                        self.value.lock().unwrap().push_str(t);
                    }
                    Ok(json!({"ok": true}))
                }
                "set_value" => {
                    *self.value.lock().unwrap() = args["text"].as_str().unwrap().to_string();
                    Ok(json!({"ok": true}))
                }
                _ => Err(SimError::new("bad_op", op.to_string())),
            }
        }
        fn frame_slot(&self, _s: Option<Arc<FrameSlot>>) {}
        fn alive(&self) -> bool {
            true
        }
    }

    fn field(v: &str, hid_dead: bool) -> FakeField {
        FakeField { value: M::new(v.into()), hid_dead, focused: true, calls: M::new(vec![]) }
    }

    #[test]
    fn typing_appends_and_is_checked_against_the_field() {
        let (lane, _) = lane_with(world(), "26.5");
        let f = field("", false);
        assert_eq!(lane.type_text(&f, None, "a@k2.dev", false).unwrap(), "typed");
        assert_eq!(*f.value.lock().unwrap(), "a@k2.dev", "placeholder is not taken as the old value");
        let f = field("x", false);
        lane.type_text(&f, None, "y", false).unwrap();
        assert_eq!(*f.value.lock().unwrap(), "xy");
    }

    #[test]
    fn a_dead_keyboard_path_falls_back_to_setting_the_value() {
        let (lane, _) = lane_with(world(), "26.5");
        let f = field("x", true);
        assert_eq!(lane.type_text(&f, None, "yz", false).unwrap(), "set");
        assert_eq!(*f.value.lock().unwrap(), "xyz");
    }

    #[test]
    fn characters_without_a_us_key_are_set_not_typed() {
        let (lane, _) = lane_with(world(), "26.5");
        let f = field("", false);
        assert_eq!(lane.type_text(&f, None, "café", false).unwrap(), "set");
        assert_eq!(*f.value.lock().unwrap(), "café");
        let mut nofocus = field("", false);
        nofocus.focused = false;
        let e = lane.type_text(&nofocus, None, "café", false).unwrap_err();
        assert!(e.message.contains("Tap the field first"), "{}", e.message);
        assert_eq!(lane.type_text(&nofocus, Some(Point { x: 200.0, y: 262.0 }), "café", false).unwrap(), "set", "the last tap finds the field");
    }

    #[test]
    fn secrets_are_never_typed_key_by_key() {
        let (lane, _) = lane_with(world(), "26.5");
        let f = field("", false);
        assert_eq!(lane.type_text(&f, None, "hunter2", true).unwrap(), "set");
        assert!(!f.calls.lock().unwrap().contains(&"type".to_string()));
        let mut nofocus = field("", false);
        nofocus.focused = false;
        assert_eq!(lane.type_text(&nofocus, None, "hunter2", true).unwrap_err().code, "bad_request");
        assert!(!nofocus.calls.lock().unwrap().contains(&"type".to_string()));
    }

    #[test]
    fn default_profile_is_the_plain_newest_iphone() {
        let r = simctl::parse_ios_runtimes(RUNTIMES).unwrap();
        assert_eq!(default_type(&r[0]).unwrap().name, "iPhone 17");
        assert_eq!(model_of("K2-ws--iPhone-17-Pro"), "iPhone 17 Pro");
        let (lane, _) = lane_with(world(), "26.5");
        let p = lane.profiles().unwrap();
        assert_eq!(p[0].name, "iPhone 17");
        assert!(p[0].default && p.iter().filter(|p| p.default).count() == 1);
        assert!(!p.iter().any(|p| p.name.contains("iPad")));
    }

    /// A helper that records each call; `type` refuses non-ASCII like the
    /// real one (it checks the whole string before typing anything).
    struct FakeKeys {
        calls: M<Vec<(String, J)>>,
    }
    impl HelperIo for FakeKeys {
        fn call(&self, op: &str, args: J, _t: Duration) -> SimResult<J> {
            self.calls.lock().unwrap().push((op.to_string(), args.clone()));
            match op {
                "type" if args["text"].as_str().unwrap().chars().any(|c| !c.is_ascii()) => Err(SimError::new("unmappable", "no US-keyboard key for U+65E5")),
                "type" | "key" => Ok(json!({"ok": true})),
                _ => Err(SimError::new("bad_op", op.to_string())),
            }
        }
        fn frame_slot(&self, _s: Option<Arc<FrameSlot>>) {}
        fn alive(&self) -> bool {
            true
        }
    }

    fn pbcopies(fake: &FakeRunner) -> Vec<Vec<String>> {
        fake.calls.lock().unwrap().iter().filter(|(_, a)| a.get(3).map(String::as_str) == Some("pbcopy")).map(|(_, a)| a.clone()).collect()
    }

    #[test]
    fn a_persons_typing_goes_straight_to_the_keyboard_with_no_read_back() {
        let (lane, fake) = lane_with(world(), "26.5");
        let h = FakeKeys { calls: M::new(vec![]) };
        assert_eq!(lane.person_keys(&h, "UDID-1", "h").unwrap(), "typed");
        let calls = h.calls.lock().unwrap().clone();
        assert_eq!(calls, vec![("type".to_string(), json!({"text": "h"}))], "one call: no focus lookup, no value read");
        assert!(pbcopies(&fake).is_empty());
    }

    #[test]
    fn ime_text_and_pastes_go_through_the_device_pasteboard_then_cmd_v() {
        let (lane, fake) = lane_with(world(), "26.5");
        let h = FakeKeys { calls: M::new(vec![]) };
        assert_eq!(lane.person_keys(&h, "UDID-1", "日本語").unwrap(), "pasted");
        let calls = h.calls.lock().unwrap().clone();
        assert_eq!(calls[0].0, "type");
        assert_eq!(calls[1], ("key".to_string(), json!({"usage": 0x19, "cmd": true})), "⌘V after the pasteboard is set");
        let pb = pbcopies(&fake);
        assert_eq!(pb.len(), 1);
        let a = &pb[0];
        assert_eq!(&a[..2], &["simctl", "--set"]);
        assert_eq!(a[2], lane.config().set_path.to_string_lossy(), "K2's own device set");
        assert_eq!(&a[3..5], &["pbcopy", "UDID-1"]);
        assert_eq!(a[5], "<stdin>日本語", "the text rides stdin, never argv");
        assert_eq!(a.len(), 6);
        // A paste never types key by key.
        let h = FakeKeys { calls: M::new(vec![]) };
        lane.paste(&h, "UDID-1", "line 1\nline 2").unwrap();
        assert_eq!(h.calls.lock().unwrap().iter().map(|c| c.0.as_str()).collect::<Vec<_>>(), vec!["key"]);
        assert_eq!(pbcopies(&fake)[1][5], "<stdin>line 1\nline 2");
    }

    #[test]
    fn keys_carry_shift_and_option_and_edit_chords_are_command_letters() {
        assert_eq!(key_args(Key::ArrowLeft, KeyMods { shift: true, alt: false }), json!({"usage": 0x50, "shift": true, "alt": false}));
        assert_eq!(key_args(Key::Backspace, KeyMods { shift: false, alt: true }), json!({"usage": 0x2A, "shift": false, "alt": true}));
        assert_eq!(edit_args(EditOp::SelectAll), json!({"usage": 0x04, "shift": false, "cmd": true}));
        assert_eq!(edit_args(EditOp::Undo), json!({"usage": 0x1D, "shift": false, "cmd": true}));
        assert_eq!(edit_args(EditOp::Redo), json!({"usage": 0x1D, "shift": true, "cmd": true}));
        assert_eq!(edit_args(EditOp::Cut), json!({"usage": 0x1B, "shift": false, "cmd": true}));
        assert_eq!(edit_args(EditOp::Copy), json!({"usage": 0x06, "shift": false, "cmd": true}));
        assert_eq!(paste_args(), json!({"usage": 0x19, "cmd": true}));
    }

    /// A helper that records each call and keeps the frame slot (a 402 pt,
    /// 3x iPhone; `clock_ns` as the real hello reports it).
    struct FakeStream {
        calls: M<Vec<(String, J)>>,
        slot: M<Option<Arc<FrameSlot>>>,
        refused: M<Option<SimError>>,
    }
    const HELLO_CLOCK_NS: u64 = 7_000_000_000;
    impl HelperIo for FakeStream {
        fn call(&self, op: &str, args: J, _t: Duration) -> SimResult<J> {
            self.calls.lock().unwrap().push((op.to_string(), args));
            match op {
                "hello" => Ok(json!({"ok": true, "screen": {"width": 402.0, "height": 874.0, "scale": 3.0}, "clock_ns": HELLO_CLOCK_NS})),
                _ => Ok(json!({"ok": true})),
            }
        }
        fn notify(&self, op: &str, args: J) -> SimResult<()> {
            self.calls.lock().unwrap().push((format!("notify:{op}"), args));
            Ok(())
        }
        fn take_input_error(&self) -> Option<SimError> {
            self.refused.lock().unwrap().take()
        }
        fn frame_slot(&self, s: Option<Arc<FrameSlot>>) {
            *self.slot.lock().unwrap() = s;
        }
        fn alive(&self) -> bool {
            true
        }
    }

    fn streaming_lane() -> (IosLane, Arc<FakeStream>, DeviceRef) {
        let h = Arc::new(FakeStream { calls: M::new(vec![]), slot: M::new(None), refused: M::new(None) });
        let h2 = h.clone();
        let (lane, _) = lane_with_factory(world(), "26.5", Box::new(move |_, _, _| Ok(h2.clone() as Arc<dyn HelperIo>)));
        let b = lane.boot(&req("pts", None)).unwrap();
        let r = dref(&b, "pts");
        (lane, h, r)
    }

    fn frames_calls(h: &FakeStream) -> Vec<J> {
        h.calls.lock().unwrap().iter().filter(|(op, a)| op == "frames" && a["on"] == true).map(|(_, a)| a.clone()).collect()
    }

    /// Fix 1a: the hub's points request becomes the helper's 1/3 scale on
    /// a 3x screen, and a retune passes the viewers' new rate through.
    #[test]
    fn points_frames_ask_the_helper_for_one_pixel_per_point_and_retune_passes_the_rate() {
        let (lane, h, r) = streaming_lane();
        let mut src = lane.frames(&r, FrameOpts::points(30)).unwrap();
        let first = frames_calls(&h);
        assert_eq!(first.len(), 1, "{first:?}");
        assert!((first[0]["scale"].as_f64().unwrap() - 1.0 / 3.0).abs() < 1e-6, "{first:?}");
        assert_eq!(first[0]["fps"], 30);
        src.retune(FrameOpts::points(60));
        let all = frames_calls(&h);
        assert_eq!(all.len(), 2);
        assert_eq!(all[1]["fps"], 60);
        assert!((all[1]["scale"].as_f64().unwrap() - 1.0 / 3.0).abs() < 1e-6);
        drop(src);
        assert!(h.calls.lock().unwrap().iter().any(|(op, a)| op == "frames" && a["on"] == false), "dropping the source stops the helper's frames");
    }

    #[test]
    fn the_frame_scale_follows_size_then_the_width_cap_and_the_helpers_floor() {
        let pts = FrameOpts::points(30);
        assert!((frame_scale(pts, 402.0, 1206.0) - 1.0 / 3.0).abs() < 1e-6);
        assert_eq!(frame_scale(FrameOpts::default(), 402.0, 1206.0), 1.0, "native");
        let capped = FrameOpts { max_width_px: Some(201), ..pts };
        assert!((frame_scale(capped, 402.0, 1206.0) - 201.0 / 1206.0).abs() < 1e-6, "the width cap lowers it further");
        let tiny = FrameOpts { max_width_px: Some(10), ..pts };
        assert_eq!(frame_scale(tiny, 402.0, 1206.0), 0.1, "never below the helper's floor (M-12)");
        assert_eq!(frame_scale(pts, 402.0, 0.0), 1.0, "no screen size yet: native");
    }

    /// M0: a frame's capture time is the helper's callback on the daemon's
    /// clock (never after the daemon read it), with the emit and read times.
    #[test]
    fn frames_carry_the_helpers_capture_and_emit_times() {
        let (lane, h, r) = streaming_lane();
        let mut src = lane.frames(&r, FrameOpts::points(30)).unwrap();
        let slot = h.slot.lock().unwrap().clone().expect("the lane gave the helper a slot");
        let received_at = Instant::now() + Duration::from_secs(1);
        slot.put(helper::HelperFrame {
            seq: 1,
            width: 402,
            height: 874,
            captured_ns: HELLO_CLOCK_NS + 10_000_000,
            emitted_ns: HELLO_CLOCK_NS + 25_000_000,
            received_at,
            jpeg: vec![0xff, 0xd8],
        });
        let f = src.next_frame(Duration::from_secs(1)).unwrap().expect("a frame");
        let emitted = f.stamps.emitted_at.expect("emit time");
        assert_eq!(emitted.duration_since(f.captured_at), Duration::from_millis(15), "the helper's own gap is kept");
        assert_eq!(f.stamps.received_at, Some(received_at));
        assert!(f.captured_at <= received_at);
        assert!((f.scale - 1.0).abs() < 1e-6, "points-sized: one pixel per point");
    }

    /// Fix 3: a touch's down and moves go fire-and-forget; its up waits for
    /// the helper and reports a move the helper refused since the down.
    #[test]
    fn touch_down_and_moves_are_fire_and_forget_and_up_reports_a_refused_move() {
        let (lane, h, r) = streaming_lane();
        let t = |phase: TouchPhase, x: f32| Action::Touch { phase, at: Point { x, y: 100.0 } };
        lane.act(&r, &t(TouchPhase::Down, 10.0)).unwrap();
        lane.act(&r, &t(TouchPhase::Move, 20.0)).unwrap();
        lane.act(&r, &t(TouchPhase::Move, 30.0)).unwrap();
        lane.act(&r, &t(TouchPhase::Up, 30.0)).unwrap();
        let ops: Vec<String> = h.calls.lock().unwrap().iter().filter(|(op, _)| op.ends_with("touch")).map(|(op, a)| format!("{op} {}", a["x"])).collect();
        assert_eq!(ops, vec!["notify:touch 10.0", "notify:touch 20.0", "notify:touch 30.0", "touch 30.0"]);
        // A move the helper refused surfaces at the gesture's up.
        lane.act(&r, &t(TouchPhase::Down, 10.0)).unwrap();
        *h.refused.lock().unwrap() = Some(SimError::new("no_device", "touch: the device went away"));
        lane.act(&r, &t(TouchPhase::Move, 20.0)).expect("a move doesn't wait to hear");
        let e = lane.act(&r, &t(TouchPhase::Up, 20.0)).expect_err("the up reports it");
        assert_eq!(e.code(), "sim_not_running");
        assert!(e.message().contains("went away"), "{}", e.message());
        // A stale refusal from an earlier gesture is dropped at the next down.
        *h.refused.lock().unwrap() = Some(SimError::new("helper_error", "old"));
        lane.act(&r, &t(TouchPhase::Down, 10.0)).unwrap();
        lane.act(&r, &t(TouchPhase::Up, 10.0)).expect("a clean gesture");
    }

    use crate::stream::Codec;
    use k2_simvideo::link::{Unit, UnitHeader};

    /// A protocol 4 (or 3) helper: it keeps the units queue and records the
    /// layer lists, keyframe asks and `frames` starts (the same 402 pt, 3x
    /// iPhone as [`FakeStream`]).
    struct FakeP4 {
        protocol: u32,
        codecs: Vec<Codec>,
        queue: Arc<UnitQueue>,
        layers: M<Vec<Vec<LayerSpec>>>,
        keys: M<Vec<(u8, Option<u64>)>>,
        frames_on: M<u32>,
    }
    impl HelperIo for FakeP4 {
        fn call(&self, op: &str, args: J, _t: Duration) -> SimResult<J> {
            if op == "frames" && args["on"] == true {
                *self.frames_on.lock().unwrap() += 1;
            }
            match op {
                "hello" => Ok(json!({"ok": true, "screen": {"width": 402.0, "height": 874.0, "scale": 3.0}, "clock_ns": HELLO_CLOCK_NS})),
                _ => Ok(json!({"ok": true})),
            }
        }
        fn frame_slot(&self, _s: Option<Arc<FrameSlot>>) {}
        fn alive(&self) -> bool {
            true
        }
        fn protocol(&self) -> u32 {
            self.protocol
        }
        fn codecs(&self) -> Vec<Codec> {
            self.codecs.clone()
        }
        fn set_layers(&self, layers: &[LayerSpec]) -> SimResult<()> {
            self.layers.lock().unwrap().push(layers.to_vec());
            Ok(())
        }
        fn request_keyframe(&self, layer: u8, since_ns: Option<u64>) -> SimResult<()> {
            self.keys.lock().unwrap().push((layer, since_ns));
            Ok(())
        }
        fn units(&self) -> Option<Arc<UnitQueue>> {
            (self.protocol >= 4).then(|| self.queue.clone())
        }
    }

    fn p4_lane(protocol: u32, codecs: Vec<Codec>, queue: UnitQueue) -> (IosLane, Arc<FakeP4>, DeviceRef) {
        let h = Arc::new(FakeP4 { protocol, codecs, queue: Arc::new(queue), layers: M::new(vec![]), keys: M::new(vec![]), frames_on: M::new(0) });
        let h2 = h.clone();
        let (lane, _) = lane_with_factory(world(), "26.5", Box::new(move |_, _, _| Ok(h2.clone() as Arc<dyn HelperIo>)));
        let b = lane.boot(&req("p4", None)).unwrap();
        let r = dref(&b, "p4");
        (lane, h, r)
    }

    fn h264_layer(id: u8, max_width: u32, fps: u32) -> LayerSpec {
        LayerSpec { id, codec: Codec::H264, max_width, fps, bitrate: 8_000_000, quality: None, on: true }
    }

    /// A unit as the helper's reader would queue it (read a second from now,
    /// so no time is clamped to the read).
    fn received(layer: u8, seq: u64, key: bool, (width, height): (u32, u32), data: Vec<u8>) -> ReceivedUnit {
        let header = UnitHeader {
            codec: Codec::H264,
            key,
            source_start: key && seq == 1,
            discardable: false,
            layer,
            source: 0,
            width,
            height,
            seq,
            captured_ns: HELLO_CLOCK_NS + 10_000_000 * seq,
            emitted_ns: HELLO_CLOCK_NS + 10_000_000 * seq + 4_000_000,
        };
        ReceivedUnit { unit: Unit { header, data }, received_at: Instant::now() + Duration::from_secs(1) }
    }

    /// S3b: on protocol 4 the hub's source is the helper's own units. The
    /// layer list goes as it is, sizes come from the hello (points, and
    /// native = points x scale) before any unit, a unit maps with its times
    /// on the daemon's clock and no daemon encode, its bytes are the read's
    /// buffer, a landscape unit swaps the points, and dropping it turns
    /// every layer off. No protocol 3 frames are asked for.
    #[test]
    fn a_protocol_4_helper_is_the_hubs_source_and_its_units_map_without_a_copy() {
        let (lane, h, r) = p4_lane(4, vec![Codec::H264, Codec::Jpeg], UnitQueue::default());
        let mut src = lane.stream_source(&r, FrameOpts::points(30), FrameSize::Points).unwrap();
        assert_eq!(*h.frames_on.lock().unwrap(), 0, "no protocol 3 frames");
        assert_eq!(src.sizes(), Some(SourceSizes { points: 402, native_px: Some(1206) }), "from the hello, before any unit");
        let list = vec![h264_layer(0, 1206, 60), LayerSpec { id: 1, codec: Codec::Jpeg, max_width: 402, fps: 15, bitrate: 0, quality: None, on: true }, LayerSpec { on: false, ..h264_layer(2, 402, 8) }];
        src.set_layers(&list);
        assert_eq!(h.layers.lock().unwrap().last(), Some(&list), "the hub's list as it is");

        let data = b"\0\0\0\x01\x67sps\0\0\0\x01\x68pps\0\0\0\x01\x65idr".to_vec();
        let ru = received(0, 1, true, (1206, 2622), data.clone());
        let ptr = ru.unit.data.as_ptr();
        let read_at = ru.received_at;
        h.queue.push(ru);
        let u = src.next_unit(Duration::from_secs(1)).unwrap().expect("a unit");
        assert_eq!((u.codec, u.key, u.source_start, u.layer, u.seq), (Codec::H264, true, true, 0, 1));
        assert_eq!((u.width, u.height, u.width_pt, u.height_pt), (1206, 2622, 402, 874));
        assert!(u.encode.is_none(), "the helper encoded it");
        assert_eq!(&u.data[..], &data[..]);
        assert_eq!(u.data.as_ptr(), ptr, "the read's buffer, not a copy");
        let emitted = u.stamps.emitted_at.expect("emit time");
        assert_eq!(emitted.duration_since(u.captured_at), Duration::from_millis(4), "the helper's capture to emit");
        assert_eq!(u.stamps.received_at, Some(read_at));
        let clock = lane.clock(&r.device_id).expect("the hello's clock");
        assert_eq!(u.captured_at, clock.at + Duration::from_millis(10), "capture on the daemon's clock");
        assert!(u.pulled_at <= Instant::now());

        // Rotated: the picture is wider than tall, so are the points.
        h.queue.push(received(0, 2, true, (2622, 1206), vec![0, 0, 0, 1, 0x65]));
        let u = src.next_unit(Duration::from_secs(1)).unwrap().expect("a unit");
        assert_eq!((u.width_pt, u.height_pt), (874, 402));
        assert_eq!(src.sizes(), Some(SourceSizes { points: 874, native_px: Some(2622) }));
        assert!(src.next_unit(Duration::ZERO).unwrap().is_none(), "a still screen: nothing");
        assert!(h.keys.lock().unwrap().is_empty(), "no keyframe asked for");
        drop(src);
        assert_eq!(h.layers.lock().unwrap().last(), Some(&vec![]), "dropping it turns every layer off");
    }

    /// The hub's `since` (its clock) becomes the helper's `since_ns`: the
    /// inverse of the clock map; no `since` is the next frame.
    #[test]
    fn a_keyframe_ask_maps_since_onto_the_helpers_clock() {
        let (lane, h, r) = p4_lane(4, vec![Codec::H264], UnitQueue::default());
        let mut src = lane.stream_source(&r, FrameOpts::points(30), FrameSize::Points).unwrap();
        src.set_layers(&[h264_layer(3, 402, 60)]);
        let c = lane.clock(&r.device_id).expect("clock");
        src.request_keyframe(3, Some(c.at + Duration::from_millis(20)));
        src.request_keyframe(3, None);
        let mut want = vec![(3, Some(HELLO_CLOCK_NS + 20_000_000)), (3, None)];
        if let Some(t) = c.at.checked_sub(Duration::from_millis(7)) {
            src.request_keyframe(3, Some(t));
            want.push((3, Some(HELLO_CLOCK_NS - 7_000_000)));
        }
        assert_eq!(*h.keys.lock().unwrap(), want);
    }

    /// S3a's queue drops a layer that overflows until its next key and
    /// wants a keyframe: the source asks at most once a second per layer,
    /// late rather than never, and not for a layer that has gone.
    #[test]
    fn an_overflow_asks_for_a_keyframe_at_most_once_a_second_per_layer() {
        let (lane, h, r) = p4_lane(4, vec![Codec::H264], UnitQueue::new(2, 1 << 20));
        let mut src = lane.native_units(&r.device_id).unwrap().expect("protocol 4");
        src.set_layers(&[h264_layer(0, 402, 60), h264_layer(1, 402, 15)]);
        let q = h.queue.clone();
        let keys = || h.keys.lock().unwrap().clone();
        let sz = (402, 874);
        q.push(received(0, 1, true, sz, vec![1]));
        q.push(received(0, 2, false, sz, vec![2]));
        q.push(received(0, 3, false, sz, vec![3])); // full: layer 0 drops to its next key
        assert_eq!(src.next_unit(Duration::ZERO).unwrap().map(|u| u.seq), Some(1));
        assert_eq!(keys(), vec![(0, None)], "the first ask goes at once");
        q.push(received(0, 4, true, sz, vec![4])); // the key fits: layer 0 resumes
        q.push(received(0, 5, false, sz, vec![5])); // full again, inside the second
        assert_eq!(src.next_unit(Duration::ZERO).unwrap().map(|u| u.seq), Some(2));
        assert_eq!(keys().len(), 1, "throttled");
        // Another layer's overflow is its own.
        q.push(received(1, 1, true, sz, vec![6]));
        q.push(received(1, 2, false, sz, vec![7])); // full: layer 1 drops
        assert_eq!(src.next_unit(Duration::ZERO).unwrap().map(|u| u.seq), Some(4));
        assert_eq!(keys(), vec![(0, None), (1, None)], "layer 1 asks at once");
        // A second on, the waiting ask goes.
        src.ask_overflowed(Instant::now() + OVERFLOW_KEY_GAP);
        assert_eq!(keys(), vec![(0, None), (1, None), (0, None)], "late, not never");
        src.ask_overflowed(Instant::now() + OVERFLOW_KEY_GAP);
        assert_eq!(keys().len(), 3, "nothing more wanted");
        // An overflow on a layer the hub has since dropped asks nothing.
        while src.next_unit(Duration::ZERO).unwrap().is_some() {}
        src.set_layers(&[h264_layer(0, 402, 60)]);
        q.push(received(3, 1, true, sz, vec![8]));
        q.push(received(3, 2, false, sz, vec![9]));
        q.push(received(1, 3, true, sz, vec![10])); // full: layer 1's key is lost
        src.ask_overflowed(Instant::now() + 3 * OVERFLOW_KEY_GAP);
        assert_eq!(keys().len(), 3, "layer 1 is gone");
        assert_eq!(q.dropped(), 4, "0/3, 0/5, 1/2 and 1/3");
    }

    /// A layer on a codec the helper doesn't encode fails on its own (the
    /// hub moves its viewers to JPEG); the rest of the list still goes.
    #[test]
    fn a_codec_the_helper_lacks_fails_that_layer_alone() {
        let (lane, h, r) = p4_lane(4, vec![Codec::Jpeg], UnitQueue::default());
        let mut src = lane.stream_source(&r, FrameOpts::points(30), FrameSize::Points).unwrap();
        let jpeg = LayerSpec { id: 1, codec: Codec::Jpeg, max_width: 402, fps: 15, bitrate: 0, quality: None, on: true };
        src.set_layers(&[h264_layer(0, 402, 60), jpeg]);
        assert_eq!(h.layers.lock().unwrap().last(), Some(&vec![jpeg]));
        match src.next_unit(Duration::ZERO) {
            Err(SourceError::LayerFailed { layer: 0, why }) => assert!(why.contains("h264") && why.contains("jpeg"), "{why}"),
            other => panic!("want layer 0 failed, got {:?}", other.map(|u| u.map(|u| u.seq))),
        }
        assert!(src.next_unit(Duration::ZERO).unwrap().is_none(), "once");
    }

    /// The rollback (`K2_SIM_HELPER_ENCODE=0` holds the gate at 3, helper.rs)
    /// and a protocol 3 helper: S2's path, protocol 3 JPEG frames through
    /// the daemon's encoder; the helper never gets a layer list.
    #[test]
    fn a_protocol_3_helper_streams_jpeg_frames_through_the_daemon() {
        let (lane, h, r) = p4_lane(3, vec![], UnitQueue::default());
        assert!(lane.native_units(&r.device_id).unwrap().is_none());
        let mut src = lane.stream_source(&r, FrameOpts::points(30), FrameSize::Points).unwrap();
        assert_eq!(*h.frames_on.lock().unwrap(), 1, "the protocol 3 frames, opened at points");
        assert_eq!(src.sizes(), None, "a pixel source knows its sizes at its first frame");
        src.set_layers(&[h264_layer(0, 402, 30)]);
        assert!(src.next_unit(Duration::from_millis(30)).unwrap().is_none());
        assert!(h.layers.lock().unwrap().is_empty(), "no layers to a protocol 3 helper");
        assert!(h.keys.lock().unwrap().is_empty());
    }
}
