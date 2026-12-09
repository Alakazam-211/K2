// `LiveText`: one text root, edited live over the hunk channel (amendment E-LIVE). The client
// keeps the server's text at the latest version it has seen and its own unacknowledged
// changes on top: at most one in flight (rule 0), the rest queued and sent, composed per undo
// group, after the ack. Incoming changes are carried through them with the kit's rules
// (`rebase.ts`), so the client's text is the server's once everything is acknowledged.
//
// Nothing typed is dropped silently: a change the server refuses (or that the client can see
// it will refuse) leaves the text, and `onRejected` hands it to the host with where it was,
// so the person can re-apply it at the new base.

import { coalesce, composeLen, utf8Len, type Hunk } from "./hunk";
import { Bias, transform } from "./position";
import {
  defaultScheduler,
  participantKind,
  type FrameScheduler,
  type InsertHereResult,
  type InsertPreview,
  type InsertRefusal,
  type Mark,
  type MarkPlacement,
  type Participant,
  type Range16,
} from "./presence";
import { Carried, rebaseOurs } from "./rebase";
import { Rope } from "./rope";
import {
  ERR,
  FRAME_MARGIN,
  FRAME_MAX,
  wireCheck,
  type CaretAt,
  type ChangeEvent,
  type ChangeKind,
  type ClientFrame,
  type CloseReason,
  type Device,
  type ErrorReport,
  type Handle,
  type RosterEntry,
  type RosterEvent,
  type ServerFrame,
  type Transport,
} from "./wire";

/** A local change's id, as `applyLocal` returns it. */
export type OpId = number;

export interface ChangeInfo {
  /** The change, on the client's text before it (UTF-8 bytes). */
  hunks: Hunk[];
  /** Who made it; `null` for the client's own edits and for a rejected change leaving. */
  by: Handle | null;
  /** The client's own `applyLocal` (already in the host's editor). */
  local: boolean;
  /** The doc's version after the change (`ChangeEvent.version`). `null` for the client's own
   * edit (not acknowledged yet), a refused change leaving, and a reload's diff. */
  version: number | null;
  /** What kind of change it is (`ChangeEvent.kind`). `null` where `version` is, and from a
   * host older than kit v0.10.1 (which sends no kind). */
  kind: ChangeKind | null;
  /** The host-given turn of the agent step that made it (`ChangeEvent.turn`): opaque, compared
   * only for equality. `null` for a person's change, an outside save, a call given none, where
   * `version` is null, and from a host before wire 3. */
  turn: string | null;
  /** The pack verb that made it (`ChangeEvent.verb`, e.g. `replace-section`). `null` for a raw
   * write, a kit tool, an outside save, an undo, redo, revert or restore, the import, where
   * `version` is null, and from a host before wire 3. */
  verb: string | null;
  /** When the host applied it, ms since the Unix epoch (`ChangeEvent.at_ms`). `null` where
   * `version` is. */
  atMs: number | null;
}

/** A `ChangeInfo`'s event fields when it is not one server change. */
const NOT_AN_EVENT = { version: null, kind: null, turn: null, verb: null, atMs: null } as const;

/** A `ChangeInfo`'s event fields for server change `ev` (`null`: not one). */
function eventFields(ev: ChangeEvent | null): Pick<ChangeInfo, "version" | "kind" | "turn" | "verb" | "atMs"> {
  if (!ev) return NOT_AN_EVENT;
  return { version: ev.version, kind: ev.kind ?? null, turn: ev.turn ?? null, verb: ev.verb ?? null, atMs: ev.at_ms };
}

/** A local change the server refused (or would): not in the text any more. */
export interface Rejection {
  id: number;
  /** The `applyLocal` ids it held (one entry composes consecutive edits of a group). */
  ops: OpId[];
  /** The change as made, on the text at `base` (UTF-8 bytes). */
  hunks: Hunk[];
  /** The version the change was made at. */
  base: number;
  /** Where it was, in the current text (moves with every change until dismissed). */
  region: { start: number; end: number };
  /** The text it would have inserted (what the person typed). */
  text: string;
  /** The refusal, when the server sent one (`MPC-E111` has `details.conflicts`). */
  error: ErrorReport | null;
  /**
   * For a change whose reply was lost (`MPC-E000`): the version it was refused at, the client
   * ID of the connection it went out on, and whether an undo or redo was unanswered on that
   * connection when it went (its change would carry the same ID: a kit v0.10.1 host says which
   * is which with `ChangeEvent.kind`; an older one can't). `presence` and `onLanded` read them.
   * `until` (kit v0.14.0, a host with writer leases): that writer went to a later lease of it
   * after the change's own ended, so only its changes at or before `until` can be this one;
   * `null`: when is unknown, so nothing after the refusal is concluded.
   */
  asOf?: { version: number; client: number | undefined; undoInFlight: boolean; until?: number | null };
}

/**
 * Where Re-apply puts a rejected change (`LiveText.placeRejection`): `hunks` on the current text,
 * as the server would apply the change had it been sent at its base and applied now (empty: it
 * is all in the text already); or why it can't: `conflict` (the change met competing text since:
 * the server refused it, or would), `cant-place` (the history doesn't reach back to its base: a
 * reload since, or more changes than the history keeps).
 */
export type Placement = { hunks: Hunk[] } | { refused: "conflict" | "cant-place" };

/**
 * @deprecated v0.9.8.2's single-hunk guard verdict, kept for one release (removed in the
 * release after): `LiveText.reapplyGuard` now answers from `placeRejection`: `ok` when the rule
 * places the change, else `conflict` or `cant-place`. The other values are never returned. Use
 * `placeRejection` and `Placement`.
 */
export type ReapplyGuard = "ok" | "conflict" | "cant-place" | "multi-hunk" | "not-insertion" | "reloaded" | "tie" | "deleted-around";

/** Whether a rejected change whose reply was lost has landed (`LiveText.presence`). */
export type Presence = "present" | "absent" | "unknown";

/** A change whose reply was lost, seen landing after all (`onLanded`). */
export interface Landed {
  rejection: Rejection;
  /** The version it landed at. */
  version: number;
}

/** A change whose reply was lost landed after the person re-applied it (`onDuplicateRisk`):
 * its text may now be in the document twice. Only a host that breaks WIRE.md's reconnect rule
 * lets this happen. */
export interface DuplicateRisk {
  rejection: Rejection;
  /** The version it landed at. */
  landed: number;
  /** The version the client was at when the person re-applied it. */
  reapplied: number;
}

export interface RemoteCaret {
  handle: Handle;
  name: string;
  colour: string;
  /** In UTF-8 bytes of the client's current text. */
  anchor: number;
  head: number;
  /** The connection this caret is on (`Device.client`), when the host sends per-connection
   * carets (kit v0.10.1); absent from an older host (one caret a participant). */
  client?: number;
  /** This connection's own caret: always `false`, since `carets()` never returns it (kept so a
   * host merging its own caret into the list can tell them apart). */
  isSelf: boolean;
  /** Another connection of this connection's own participant (the same person in another tab
   * or on another device). The host decides how to show it; the library draws nothing. */
  sameUser: boolean;
  /** The host's label for that connection (`Device.label`), when it gave one. */
  label?: string;
}

/** The reply to an `undo` or `redo` (the `undone` frame). */
export interface UndoResult {
  /** The request's wire op (`undo()` / `redo()` return it). */
  op: number;
  kind: "undo" | "redo";
  /** Steps undone or redone; 0: there was nothing to undo or redo. */
  steps: number;
  /** The doc's version after it. */
  version: number;
  /** Why there was nothing, when the kit says (`MPC-E206`, `MPC-E207`). */
  notice: ErrorReport | null;
}

/** A clock for the caret's re-send throttle (`LiveOptions.timers`). */
export interface LiveTimers {
  set(f: () => void, ms: number): unknown;
  clear(h: unknown): void;
  now(): number;
}

/** After remote changes, the caret is re-sent at most once per this many ms; a trailing re-send
 * carries the last version. */
export const CARET_RESEND_MS = 250;

const systemTimers: LiveTimers = {
  set: (f, ms) => setTimeout(f, ms),
  clear: (h) => clearTimeout(h as ReturnType<typeof setTimeout>),
  now: () => Date.now(),
};
let defaultTimers: LiveTimers = systemTimers;

/**
 * Tests only (not exported from the package): the clock a `LiveText` takes when
 * `LiveOptions.timers` isn't given, e.g. a fake network's, for replicas a component builds;
 * `null` restores the system clock. Returns the one it replaces.
 */
export function setDefaultLiveTimers(t: LiveTimers | null): LiveTimers {
  const was = defaultTimers;
  defaultTimers = t ?? systemTimers;
  return was;
}

export interface LiveOptions {
  /** The text root this replica edits (default `source`). */
  root?: string;
  /** This connection's client ID in the doc (`welcome.client`): identifies its own change in a
   * `since` reply whose ack was lost. A reconnect gives a new one: `reconnected`. */
  client?: number;
  /** This connection's participant handle, to tell its own roster entry apart. */
  self?: Handle;
  /** This connection's writer lease (`welcome.lease`, kit v0.14.0): named on the next
   * reconnect (`ConnectOptions.lease`) so the host can give this client its writer back. */
  lease?: string;
  /** The host's live wire (`welcome.wire`; absent: 2), checked against `minWire`. */
  wire?: number;
  /** The oldest live wire this replica takes (WIRE.md, Server too old; default 2: every host).
   * Below it, the replica refuses: it sends nothing, `refusal` holds the `MPC-E118` report, and
   * `onClosed` reports `server_too_old` (on the next microtask, so a listener added right after
   * construction hears it). `reconnected` checks each later welcome the same way. */
  minWire?: number;
  /** The clock for the caret's re-send throttle (default: the system's). */
  timers?: LiveTimers;
  /** The throttle's window (default `CARET_RESEND_MS`). */
  caretResendMs?: number;
  /**
   * When `onParticipants` and `onMarks` deliver: each change asks for one delivery, and
   * changes until it runs share it (at most one callback a listener per delivery, with the
   * latest snapshot). Default: `requestAnimationFrame` when the global has one, else a
   * `FRAME_MS` (16 ms) timer on `timers`. A host with no frames (an agent, a Node tool) can pass
   * `(deliver) => deliver()` for immediate delivery.
   */
  schedule?: FrameScheduler;
}

/** A local change not yet acknowledged: `hunks` on `before`. */
interface Entry {
  hunks: Hunk[];
  /** `hunks` as the server will carry them (E-LIVE r2.3): as sent, through every change since
   * its base; reset to exactly what's sent when it's sent. `hunks` is its canonical form. */
  carried: Carried;
  before: Rope;
  group: string | undefined;
  ops: OpId[];
  /** Set once sent. */
  op?: number;
  base?: number;
  /** The as-made form, for a rejection. */
  made: { hunks: Hunk[]; base: number };
  /** The `edit` frame's hunks and base, once it went out (or was refused at the frame cap). */
  sent?: { hunks: Hunk[]; base: number };
  /** The connection's client ID when it was sent: a change applied from it carries this one. */
  sentClient?: number;
  /** The connection it was sent on, counted by `reconnected` (`LiveText.conns`). */
  sentConn?: number;
  /** In flight, but the server will refuse it (it met competing text): not in the text. */
  doomed?: Rejection;
}

/** An undo or redo held in the queue behind the edits typed before it: `flush` sends it in its
 * place, once every edit before it has gone (one socket keeps the order: no ack is awaited). */
interface Held {
  held: "undo" | "redo";
  op: number;
}

const isHeld = (q: Entry | Held): q is Held => "held" in q;
const entries = (q: Array<Entry | Held>): Entry[] => q.filter((e): e is Entry => !isHeld(e));

type Listener<T> = (v: T) => void;

/** A snapshot listener (`onParticipants`, `onMarks`) and the snapshot it last had (JSON). */
type Watcher<T> = { cb: Listener<T>; last: string };

interface Events {
  change: ChangeInfo;
  roster: RosterEntry[];
  rejected: Rejection;
  ack: { ops: OpId[]; version: number };
  reload: { reason: string; error: ErrorReport | null };
  error: ErrorReport;
  rosterEvent: RosterEvent;
  undo: UndoResult;
  closed: { reason: CloseReason; error: ErrorReport | null };
  landed: Landed;
  duplicateRisk: DuplicateRisk;
}

/** At most this many lost changes are watched for a late landing (the oldest go first). */
const WATCH_MAX = 64;

const HISTORY = 512;

/** A participant's devices, the one whose caret is the participant's (`RosterEntry.cursor`,
 * the most active connection's) first, the rest in their order. */
function mostActiveFirst(r: RosterEntry): Device[] {
  const devices = r.devices ?? [];
  const c = r.cursor;
  const same = (d: Device) =>
    !!c && !!d.cursor && d.cursor.root === c.root && d.cursor.anchor === c.anchor && d.cursor.head === c.head;
  const i = devices.findIndex(same);
  return i <= 0 ? devices : [devices[i], ...devices.slice(0, i), ...devices.slice(i + 1)];
}

export class LiveText {
  readonly root: string;
  private serverText: Rope;
  private _version: number;
  private _text: Rope;
  private inflight: Entry | null = null;
  private queue: Array<Entry | Held> = [];
  private nextOp = 1;
  private nextWire = 1;
  private nextRejection = 1;
  private sinceOp: number | null = null;
  /** The edit in flight when the `since` went out (its reply settles it). */
  private sinceFor: number | null = null;
  /** An ack that came before changes it follows (filled by `since` first). */
  private stash: { op: number; version: number; hunks: Hunk[] } | null = null;
  /** Edits already answered (late or duplicate replies are ignored). */
  private settled = new Set<number>();
  private watching = 0;
  private clientId: number | undefined;
  /** This connection's writer lease (`welcome.lease`); dropped by `bye`. */
  private leaseId: string | undefined;
  /** The in-flight edit's op when a reconnect kept its writer (`welcome.kept`): the `since`
   * reply settles it for good (the host closed the old connection before the welcome). */
  private keptFor: number | null = null;
  /** Writers this client lost to a later lease (a reconnect that didn't keep its writer, on a
   * host with leases): the version its own lease ended at (`null` when unknown), and the
   * connection from which on the cap doesn't apply (an edit sent on a later connection under
   * the same writer is that connection's own). */
  private capOf = new Map<number, { until: number | null; from: number }>();
  /** Connections so far: `reconnected` counts one more. */
  private conns = 0;
  private readonly selfHandle: Handle | undefined;
  /** The server's changes, with the client ID each came from (own acks included) and its
   * `kind` when the host sent one (kit v0.10.1; own acks have none). */
  private history: Array<{ version: number; hunks: Hunk[]; client: number | undefined; kind?: ChangeEvent["kind"] }> = [];
  /** The history holds every change after this version. */
  private historyFrom = 0;
  /**
   * The roots whose event at `version` this replica has applied (`"all"`: every root's, as for
   * a snapshot at that version). A change touching several roots is one event per root, all
   * at one version: each (root, version) is applied once, in whatever order they come.
   */
  private seenAt: Set<string> | "all" = "all";
  /** Rejections whose region can't be trusted for Re-apply: made by a reload, or open across
   * one (their regions moved through a diff, not the server's changes). */
  private reloaded = new Set<number>();
  /** Each open rejection's change as sent (`edit`'s hunks and base): what Re-apply rebases. */
  private sentOf = new Map<number, { hunks: Hunk[]; base: number }>();
  /** Client IDs whose connection went with an undo or redo unanswered. */
  private undoLostOn = new Set<number>();
  /** Changes whose reply was lost, by the client ID they went out on, watched for a late
   * landing: open (in `rejected`), dismissed, or re-applied at a version. */
  private lost = new Map<number, { rejection: Rejection; state: "open" | "dismissed" | { reapplied: number } }>();
  private _roster: RosterEntry[] = [];
  private _rejected: Rejection[] = [];
  private cursor: { anchor: number; head: number } | null = null;
  private cursorSent: string | null = null;
  /** When a caret frame last went out (the re-send throttle). */
  private cursorAt = -Infinity;
  /** The trailing re-send, when one is due. */
  private resendTimer: unknown = null;
  private readonly timers: LiveTimers;
  private readonly resendMs: number;
  private visible: boolean | null = null;
  /** The connection is gone (`disconnected`): edits wait in the queue until `reconnected`. */
  private offline = false;
  private view: { root: string; first: number; last: number } | null = null;
  /** The `snapshot` request out (its reply resets the replica). */
  private snapshotOp: number | null = null;
  /** `undo` / `redo` requests not yet answered. */
  private undoOps = new Map<number, "undo" | "redo">();
  private dead = false;
  private readonly unsub: () => void;
  /** `LiveOptions.minWire`, for each later welcome (`reconnected`). */
  private readonly minWire: number | undefined;
  /** The `MPC-E118` report when this replica refused its host's wire (`refusal`). */
  private _refusal: ErrorReport | null = null;
  private readonly schedule: FrameScheduler;
  /** A delivery of `onParticipants` / `onMarks` is scheduled. */
  private frameDue = false;
  /** A delivery is running (a change during it schedules another, after it). */
  private delivering = false;
  private readonly participantWatchers = new Set<Watcher<Participant[]>>();
  private readonly markWatchers = new Set<Watcher<Mark[]>>();
  /**
   * Per connection (`handle:client`), and per participant (`handle:`: an older host's caret,
   * and a caret-less entry): the raw caret last seen and when it last moved or changed text.
   */
  private activity = new Map<string, { caret: CaretAt | null; at: number }>();
  /** When this connection's caret last moved or it last edited (its own `Participant`). */
  private selfActiveAt: number;
  /** Rejections made by a reload (`rejectAll`) with no error: their reason is `MPC-E000`. */
  private reloadMade = new Set<number>();
  /** "Insert my text here" edits made so far (each its own undo group). */
  private insertGroups = 0;
  private readonly ls: { [K in keyof Events]: Set<Listener<Events[K]>> } = {
    change: new Set(),
    roster: new Set(),
    rejected: new Set(),
    ack: new Set(),
    reload: new Set(),
    error: new Set(),
    rosterEvent: new Set(),
    undo: new Set(),
    closed: new Set(),
    landed: new Set(),
    duplicateRisk: new Set(),
  };

  constructor(
    snapshot: { text: string; version: number },
    private readonly t: Transport,
    opts: LiveOptions = {},
  ) {
    this.root = opts.root ?? "source";
    this.clientId = opts.client;
    this.leaseId = opts.lease;
    this.selfHandle = opts.self;
    this.timers = opts.timers ?? defaultTimers;
    this.resendMs = opts.caretResendMs ?? CARET_RESEND_MS;
    this.serverText = Rope.of(snapshot.text);
    this._text = this.serverText;
    this._version = snapshot.version;
    this.historyFrom = snapshot.version;
    this.schedule = opts.schedule ?? defaultScheduler((f, ms) => this.timers.set(f, ms));
    this.selfActiveAt = this.timers.now();
    this.minWire = opts.minWire;
    const refused = wireCheck.refusal({ wire: opts.wire }, opts.minWire);
    if (refused) {
      // a host older than this replica takes: nothing goes out on it, ever
      this.dead = true;
      this.unsub = () => {};
      this._refusal = refused;
      queueMicrotask(() => this.emit("closed", { reason: "server_too_old", error: refused }));
      return;
    }
    this.unsub = t.onFrame((f) => {
      this.onFrame(f);
      this.dirty();
    });
  }

  /** The `MPC-E118` report when this replica refused its host's live wire (`minWire`), else
   * `null`. */
  get refusal(): ErrorReport | null {
    return this._refusal;
  }

  /** The client's text: the server's at `version`, with its own pending changes. */
  get text(): string {
    return this._text.toString();
  }
  /** The latest server version this client has seen. */
  get version(): number {
    return this._version;
  }
  /** Local changes not yet acknowledged (in flight plus queued). */
  get pending(): number {
    return (this.inflight ? 1 : 0) + entries(this.queue).length;
  }
  /** Rejected changes not yet dismissed or re-applied. */
  get rejected(): readonly Rejection[] {
    return this._rejected;
  }
  get roster(): readonly RosterEntry[] {
    return this._roster;
  }
  /** Participants past the doc's limit, shown only as this count. */
  get watchers(): number {
    return this.watching;
  }

  /**
   * A local edit: `hunks` on the current `text` (UTF-8 bytes, sorted, non-overlapping). Applied
   * at once (optimistic); sent when nothing else is in flight, else queued and composed with
   * the queued edits of the same `group` (an undo group token). Throws on invalid hunks.
   */
  applyLocal(hunks: readonly Hunk[], opts: { group?: string } = {}): OpId {
    if (this.dead) throw new Error("LiveText is closed");
    const bad = this._text.validate(hunks);
    if (bad) throw new Error(`invalid hunks (${bad.kind} at ${bad.index})`);
    const id = this.nextOp++;
    const hs = coalesce(hunks);
    if (hs.length === 0) return id;
    const before = this._text;
    this._text = before.apply(hs);
    this.moveRejected(hs);
    this.emit("change", { hunks: hs, by: null, local: true, ...NOT_AN_EVENT });
    const last = this.queue[this.queue.length - 1];
    if (last && !isHeld(last) && last.group === opts.group) {
      last.hunks = composeLen(last.before.length8, last.hunks, hs);
      last.carried = Carried.of(last.hunks);
      last.made = { hunks: last.hunks, base: this._version };
      last.ops.push(id);
    } else {
      this.queue.push({
        hunks: hs,
        carried: Carried.of(hs),
        before,
        group: opts.group,
        ops: [id],
        made: { hunks: hs, base: this._version },
      });
    }
    this.selfActiveAt = this.timers.now();
    this.flush();
    this.dirty();
    return id;
  }

  /**
   * Set this connection's caret or selection (UTF-8 bytes of `text`). After a remote change the
   * replica has moved the caret already, as CodeMirror moves a selection: an editor echoing that
   * position back is no move, and sends nothing while a re-send is due.
   */
  setCursor(anchor: number, head: number): void {
    if (this.dead) return;
    const c = this.cursor;
    if (c && c.anchor === anchor && c.head === head && this.resendTimer !== null) return;
    // this connection's own activity: read by `participants()`, no callback of its own
    if (!c || c.anchor !== anchor || c.head !== head) this.selfActiveAt = this.timers.now();
    this.cursor = { anchor, head };
    this.sendCursor();
  }

  /** This connection's client ID, as last given (`LiveOptions.client`, `reconnected`). */
  get client(): number | undefined {
    return this.clientId;
  }

  /** This connection's writer lease (`LiveOptions.lease`, `welcome.lease`), for the next
   * reconnect (`ConnectOptions.lease`); `undefined` from a host without leases, and after
   * `bye`. */
  get lease(): string | undefined {
    return this.leaseId;
  }

  /**
   * Say goodbye to the host before the page goes (kit v0.14.0, a host with writer leases): sends
   * `bye`, which tells the host this client holds nothing unsent and is done with its writer, so
   * the person's next connection on this device may take it (`Session::release`). Sent only when
   * that is true: nothing in flight or queued, no undo or redo unanswered, no `since` or snapshot
   * out, and no lost change watched under this writer. Returns whether it was sent; when not, the
   * host's close parks the writer for this client's own reconnect. After it the lease is dropped:
   * a later connect (a page restored from the back-forward cache) is a new connection.
   */
  bye(): boolean {
    if (this.dead || this.leaseId === undefined || this.offline) return false;
    if (this.pending > 0 || this.undoOps.size > 0 || this.sinceOp !== null || this.snapshotOp !== null) return false;
    if (this.clientId !== undefined && this.lost.get(this.clientId)?.state === "open") return false;
    this.t.send({ type: "bye" });
    this.leaseId = undefined;
    return true;
  }

  /**
   * Ask the server to undo this participant's last change. Its text arrives as a `change`
   * (never filtered out: it isn't the edit an `ack` answers); then `onUndo` with the steps
   * (0: nothing to undo), or `onError` when refused. Returns the request's op.
   */
  undo(): number {
    return this.undoRedo("undo");
  }
  redo(): number {
    return this.undoRedo("redo");
  }

  private undoRedo(kind: "undo" | "redo"): number {
    if (this.dead) throw new Error("LiveText is closed");
    const op = this.nextWire++;
    // behind the queued edits typed before it, and before those typed after (`flush`)
    if (this.queue.length > 0) this.queue.push({ held: kind, op });
    else this.sendUndo(kind, op);
    return op;
  }

  private sendUndo(kind: "undo" | "redo", op: number): void {
    this.undoOps.set(op, kind);
    this.t.send({ type: kind, op });
  }

  /** Whether this connection's view is in front (the host's `set_visible`); re-sent after a
   * reconnect. */
  setVisible(visible: boolean): void {
    if (this.dead) return;
    this.visible = visible;
    this.t.send({ type: "visible", visible });
  }

  /** The lines this connection shows (1-based, inclusive; the host's `set_view`); re-sent after
   * a reconnect. */
  setView(first: number, last: number): void {
    if (this.dead) return;
    this.view = { root: this.root, first, last };
    this.t.send({ type: "view", ...this.view });
  }

  /**
   * The transport reconnected (a new socket, so a new connection and a new client ID). Takes
   * the `welcome`: its `client` replaces this one's, the caret, visibility and view are sent
   * again, and the replica catches up: from `text` when the host sent it (resuming was
   * impossible: `reset`, pending changes go to `onRejected`), else with `since` (`resync`),
   * whose reply settles the edit in flight (listed: applied; not listed: `onRejected`,
   * `MPC-E000`, its text kept). Frames sent while disconnected were dropped, never replayed.
   */
  reconnected(w: { client: number; version?: number; text?: string; lease?: string; kept?: boolean; prevEnded?: number; wire?: number }): void {
    if (this.dead) return;
    const refused = wireCheck.refusal({ wire: w.wire }, this.minWire);
    if (refused) {
      // the new connection's host is older than this replica takes: nothing goes out on it
      this._refusal = refused;
      this.close();
      this.emit("closed", { reason: "server_too_old", error: refused });
      return;
    }
    this.offline = false;
    const old = this.clientId;
    const kept = w.kept === true && old !== undefined && w.client === old;
    if (kept) {
      // the host closed the old connection before this welcome: nothing of it lands after, so
      // the `since` reply settles the edit in flight for good, and an undo or redo unanswered
      // there either is in that reply or never applied
      this.keptFor = this.inflight?.op ?? null;
    } else {
      // an undo or redo unanswered on the old connection may still land under its ID
      if (this.undoOps.size > 0 && old !== undefined) this.undoLostOn.add(old);
      // a host with leases may give that writer to a later lease: only its changes up to the
      // version this client's own lease ended at can be this client's (unknown: nothing). That
      // holds when the host gives this client the same writer back without keeping it, too
      if (old !== undefined && this.capsOldWriter(old, w.client, w.lease)) this.capWatches(old, w.prevEnded ?? null);
    }
    this.conns += 1;
    this.leaseId = w.lease;
    this.clientId = w.client;
    this.cursorSent = null;
    this.undoOps.clear(); // their replies went with the old socket
    if (this.visible !== null) this.t.send({ type: "visible", visible: this.visible });
    if (this.view) this.t.send({ type: "view", ...this.view });
    if (w.text !== undefined && w.version !== undefined) {
      this.reset({ text: w.text, version: w.version });
      this.flush();
      this.sendCursor();
      return;
    }
    if (this.snapshotOp !== null) return this.reload(); // a read is safe to ask again
    this.resync();
    // edits made while disconnected go now, after the `since` (they were never sent)
    this.flush();
    this.sendCursor();
    this.dirty();
  }

  /**
   * The transport's connection is gone (its `onClose`): edits made from now on wait in the
   * queue, unsent, until `reconnected`, which sends them on the new connection (with its
   * client ID). An edit already handed to the transport stays in flight: the resync settles
   * it. Without this, an edit made while disconnected would be handed to the transport,
   * dropped there, and come back as `MPC-E000`.
   */
  disconnected(): void {
    this.offline = true;
  }

  /** Whether a reconnect that didn't keep this client's writer `old` (now `client`) caps the
   * watches on `old`: on a host with leases, always (whether or not `client` is `old` again). */
  private capsOldWriter(_old: number, _client: number, lease: string | undefined): boolean {
    return lease !== undefined;
  }

  /** Changes under `client` after `until` are a later lease's (`null`: from when is unknown):
   * this client's watches on it count none of them, for edits sent before this reconnect. */
  private capWatches(client: number, until: number | null): void {
    this.capOf.set(client, { until, from: this.conns + 1 });
    for (const l of this.lost.values()) {
      const a = l.rejection.asOf;
      if (a && a.client === client) a.until = until;
    }
    for (const r of this._rejected) if (r.asOf && r.asOf.client === client) r.asOf.until = until;
  }

  /** The cap on the writer edit `e` went out on, when it was sent before that writer was lost to
   * a later lease. */
  private capFor(e: Entry): { until: number | null } | undefined {
    if (e.sentClient === undefined) return undefined;
    const c = this.capOf.get(e.sentClient);
    return c !== undefined && (e.sentConn ?? 0) < c.from ? c : undefined;
  }

  /**
   * Whether a rejected change whose reply was lost (`asOf`) has landed, by the server's own
   * record, not by its text. The changes that count are those from the client ID it went out
   * on, at versions after the one it was refused at (that ID had at most this one edit in
   * flight: rule 0; edits kept since went out under the new ID; an earlier, acknowledged edit
   * from it doesn't count). `unknown` when the history doesn't cover every version since (a
   * reset, or past its length), and for any other rejection. Otherwise, when every one of
   * those changes has a `kind` (kit v0.10.1): `present` when one is an `edit` (the change
   * itself); `absent` when none is (an `undo` or `redo` from that ID is the undo that was
   * unanswered on that connection, not the change); `unknown` when one has any other kind (a
   * revert, restore, outside save or import never comes under a client's own ID: nothing is
   * concluded). When one has no `kind` (an older kit), as before kinds: `present` when there is
   * any such change, `unknown` instead when an undo or redo was unanswered on that connection
   * (its change would carry the same ID, and nothing tells the two apart); `absent` when there
   * is none. A writer's ID can go to another connection of the same person (kit v0.14.0, a host
   * with writer leases), but only after its holder said `bye` (nothing watched under it) or
   * after its lease ended: a reconnect that didn't keep its writer caps this client's watches
   * on it at the version its lease ended (`asOf.until`; `unknown` when the host didn't say).
   * Without leases a host hands each connection a fresh ID (53 random bits, never one the doc
   * has used; an ID that joined and never wrote could come again after an unload, at odds of
   * 2^-53, which is accepted).
   */
  presence(id: number): Presence {
    const r = this._rejected.find((x) => x.id === id) ?? [...this.lost.values()].find((l) => l.rejection.id === id)?.rejection;
    const a = r?.asOf;
    if (!a || a.client === undefined) return "unknown";
    if (a.version < this.historyFrom) return "unknown";
    return this.landing(a.version, a.client, a.undoInFlight, a.until);
  }

  /** `presence`'s verdict from the history (its reach checked by the caller): the changes from
   * `client` after `version`, by their kinds. */
  private landing(version: number, client: number, undoInFlight: boolean, until?: number | null): Presence {
    // the writer went to a later lease at an unknown version: nothing after the refusal is its
    if (until === null) return "unknown";
    const ks = this.history
      .filter((h) => h.version > version && (until === undefined || h.version <= until) && h.client === client)
      .map((h) => this.kindOf(h.kind));
    if (ks.length === 0) return "absent";
    // an older kit (no kind on one of them): the rule before kinds, exactly
    if (ks.includes("none")) return undoInFlight ? "unknown" : "present";
    // a revert, restore, outside save or import under a client's own ID shouldn't happen: one
    // that does is not read as the edit, nor as not the edit (conservative)
    if (ks.includes("other")) return "unknown";
    return ks.includes("edit") ? "present" : "absent";
  }

  /**
   * How a change from a lost change's client ID counts for its landing, by its `kind`: `edit`
   * (the lost change: rule 0), `undo` (an undo or redo: not the change), `other` (any other
   * kind: never under a client's own ID; nothing concluded), `none` (no kind: an older kit).
   */
  private kindOf(kind: ChangeEvent["kind"] | null | undefined): "edit" | "undo" | "other" | "none" {
    if (kind === undefined || kind === null) return "none";
    if (kind === "edit") return "edit";
    if (kind === "undo" || kind === "redo") return "undo";
    return "other";
  }

  /**
   * The person re-applied a change whose reply was lost (as a new edit, now): if the original
   * lands after all, `onDuplicateRisk` says so.
   */
  noteReapplied(id: number): void {
    for (const l of this.lost.values()) if (l.rejection.id === id) l.state = { reapplied: this._version };
  }

  /** Ask the host for the root's text now (`snapshot`) and `reset` to it: the answer to
   * `onReload`. */
  reload(): void {
    if (this.dead) return;
    this.snapshotOp = this.nextWire++;
    this.t.send({ type: "snapshot", op: this.snapshotOp });
  }

  /**
   * Remote carets, mapped to the current text. From a host that sends per-connection carets
   * (`RosterEntry.devices`, `cursor` events with `client`; kit v0.10.1): one caret a connection,
   * every other connection of this participant's own included (`sameUser`), never this
   * connection's (`LiveOptions.client`, `welcome.client`); a participant's carets come most
   * active first, so the first with a handle is the one an older host showed. Without a
   * client ID this connection can't tell its own, and hides every connection of its own
   * participant. From an older host (no `devices`): one caret a participant, its own skipped.
   */
  carets(): RemoteCaret[] {
    const out: RemoteCaret[] = [];
    const push = (r: RosterEntry, c: CaretAt | null | undefined, extra: Partial<RemoteCaret>) => {
      if (!c || c.root !== this.root) return;
      const v = c.version ?? this._version;
      const anchor = this.mapFromVersion(c.anchor, v);
      const head = this.mapFromVersion(c.head, v);
      if (anchor === null || head === null) return;
      out.push({ handle: r.handle, name: r.name, colour: r.colour, anchor, head, isSelf: false, sameUser: false, ...extra });
    };
    for (const r of this._roster) {
      const own = r.self === true || r.handle === this.selfHandle;
      if (!r.devices) {
        if (!own) push(r, r.cursor, {});
        continue;
      }
      for (const d of mostActiveFirst(r)) {
        if (own && (this.clientId === undefined || d.client === this.clientId)) continue;
        push(r, d.cursor, { client: d.client, sameUser: own, ...(d.label !== undefined ? { label: d.label } : {}) });
      }
    }
    return out;
  }

  /** Forget a rejection (the host showed it, or the person declined it). */
  dismiss(id: number): void {
    for (const l of this.lost.values()) if (l.rejection.id === id && l.state === "open") l.state = "dismissed";
    this._rejected = this._rejected.filter((r) => r.id !== id);
    this.forget(id);
    this.dirty();
  }

  /**
   * Where Re-apply puts rejection `id` (`Placement`), by the server's rule: its change as sent
   * (the `edit` frame's hunks, on the text at the frame's base) rebased through every change
   * since that base, as `edit_at_base` would (`rebaseOurs`), then through this replica's own
   * pending changes (ours after: the server applies those first). `null`: no such rejection.
   * Presence (`presence`) is the caller's, before this: a change that may have landed must be
   * found absent first.
   *
   * Refused: `conflict` when either rebase meets competing text, or the change never went out (a
   * queued change leaves only by meeting competing text); `cant-place` when the history doesn't
   * cover every version since the base (a reload since, or past its length). Never placed by
   * its region.
   */
  placeRejection(id: number): Placement | null {
    const r = this._rejected.find((x) => x.id === id);
    if (!r) return null;
    if (this.reloaded.has(id)) return { refused: "cant-place" };
    const sent = this.sentOf.get(id);
    if (!sent) return { refused: "conflict" };
    if (sent.base < this.historyFrom) return { refused: "cant-place" };
    // the history after the base: one entry per version, every version to this one
    const at = this.history.findIndex((h) => h.version > sent.base);
    const since = at < 0 ? [] : this.history.slice(at);
    if (since.length !== this._version - sent.base || (since.length > 0 && since[0].version !== sent.base + 1)) {
      return { refused: "cant-place" };
    }
    const placed = rebaseOurs(sent.hunks, since.map((h) => h.hunks));
    if ("conflict" in placed) return { refused: "conflict" };
    let c = Carried.of(placed.ok);
    for (const e of [...(this.inflight && !this.inflight.doomed ? [this.inflight] : []), ...entries(this.queue)]) {
      const t = c.through(e.hunks, 0);
      if ("conflict" in t) return { refused: "conflict" };
      c = t.ok;
    }
    return { hunks: c.hunks() };
  }

  /**
   * @deprecated Use `placeRejection` (removed in the release after this one). `ok` when the rule
   * places the change (or nothing is left to apply), else why not (`conflict`, `cant-place`);
   * `null`: no such rejection. v0.9.8.2's other reasons are never returned.
   */
  reapplyGuard(id: number): ReapplyGuard | null {
    const p = this.placeRejection(id);
    if (!p) return null;
    return "refused" in p ? p.refused : "ok";
  }

  /**
   * Re-apply rejection `id` where the server would put it (`placeRejection`), as a new local
   * edit; the rejection is dismissed. `null`, the rejection kept, when it's refused; `null`, the
   * rejection dismissed, when nothing is left to apply. Presence is the caller's, before this.
   */
  reapply(id: number, opts: { group?: string } = {}): OpId | null {
    const p = this.placeRejection(id);
    if (!p || "refused" in p) return null;
    this.dismiss(id);
    if (p.hunks.length === 0) return null;
    return this.applyLocal(p.hunks, opts);
  }

  // ---- presence and marks as data (PRESENCE.md)

  /**
   * Everyone in the doc, one entry a connection, in roster order (a participant's connections
   * most active first, as `carets()`), every offset in UTF-16 code units of the current text:
   *
   * - this connection: once, `isSelf: true`, `caret: null`, no selections (the host draws its
   *   own caret), where its participant is in the roster (absent until the roster lists it);
   * - this participant's other connections: `sameUser: true`, with their carets (from a host
   *   that sends per-connection carets, and when this connection knows its client ID);
   * - everyone else: one entry a connection with a caret (`carets()`), or one caret-less entry
   *   (no `client`) for a participant with none to show; from an older host, one entry a
   *   participant.
   *
   * A snapshot: the host reads it, or listens with `onParticipants`.
   */
  participants(): Participant[] {
    const byHandle = new Map<Handle, RemoteCaret[]>();
    for (const c of this.carets()) {
      const l = byHandle.get(c.handle);
      if (l) l.push(c);
      else byHandle.set(c.handle, [c]);
    }
    const out: Participant[] = [];
    for (const r of this._roster) {
      const own = r.self === true || r.handle === this.selfHandle;
      const who = { handle: r.handle, name: r.name, colour: r.colour, kind: participantKind(r.kind), rawKind: r.kind };
      const person = this.activity.get(`${r.handle}:`)?.at ?? 0;
      if (own) {
        out.push({
          ...who,
          ...(this.clientId !== undefined ? { client: this.clientId } : {}),
          isSelf: true,
          sameUser: false,
          caret: null,
          selections: [],
          lastActiveAt: this.selfActiveAt,
          away: r.away,
        });
      }
      const cs = byHandle.get(r.handle) ?? [];
      for (const c of cs) {
        const caret: Range16 = { anchor: this.to16(c.anchor), head: this.to16(c.head) };
        const key = c.client !== undefined ? `${r.handle}:${c.client}` : `${r.handle}:`;
        out.push({
          ...who,
          ...(c.client !== undefined ? { client: c.client } : {}),
          isSelf: false,
          sameUser: c.sameUser,
          ...(c.label !== undefined ? { label: c.label } : {}),
          caret,
          selections: [{ ...caret }],
          lastActiveAt: this.activity.get(key)?.at ?? person,
          away: r.away,
        });
      }
      if (!own && cs.length === 0) {
        out.push({ ...who, isSelf: false, sameUser: false, caret: null, selections: [], lastActiveAt: person, away: r.away });
      }
    }
    return out;
  }

  /**
   * `participants()` when it changes: at most one callback a delivery (`LiveOptions.schedule`;
   * by default one an animation frame), with the snapshot as it is then, and none when it is
   * the same as the last this listener had (the first comparison is with the snapshot when it
   * subscribed: read `participants()` for the start). This connection's own activity (its
   * entry's `lastActiveAt`: the person typing or moving the caret) is no change by itself: it
   * rides along with a callback made for another reason. Returns an unsubscribe.
   */
  onParticipants(cb: Listener<Participant[]>): () => void {
    return this.watch(this.participantWatchers, cb, () => this.participants(), (ps) => this.participantsKey(ps));
  }

  /**
   * The open rejected changes as data, oldest first, offsets in UTF-16 code units of the current
   * text: each with its reason, its Re-apply state (`presence`, `placement`) and what can be
   * done with it now (`canReapply`, `canInsertHere`). The actions: `reapply(id)`, `dismiss(id)`,
   * `insertHere(id)`. A snapshot; `onMarks` listens.
   */
  marks(): Mark[] {
    return this._rejected.map((r) => {
      const may = mayHaveApplied(r);
      const presence: Presence = may ? this.presence(r.id) : "absent";
      const p = this.placeRejection(r.id);
      const placement: MarkPlacement = !p ? "cant-place" : "refused" in p ? p.refused : p.hunks.length === 0 ? "in-text" : "ok";
      const from = this.to16(r.region.start);
      const reason = r.error
        ? { code: r.error.id, message: r.error.message }
        : this.reloadMade.has(r.id)
          ? { code: ERR.NOT_APPLIED, message: "the change wasn't applied (the replica started again from the server's text)" }
          : { code: ERR.WRITE_CONFLICT, message: "write conflict: the change met competing text" };
      return {
        id: r.id,
        range: { from, to: Math.max(from, this.to16(r.region.end)) },
        text: r.text,
        reason,
        error: r.error,
        mayHaveApplied: may,
        presence,
        placement,
        canReapply: presence === "absent" && placement === "ok",
        canInsertHere: "byte" in this.insertPlan(r.id),
        removed: r.hunks.some((h) => h.start < h.end),
      };
    });
  }

  /** `marks()` when it changes, batched as `onParticipants`. Returns an unsubscribe. */
  onMarks(cb: Listener<Mark[]>): () => void {
    return this.watch(this.markWatchers, cb, () => this.marks(), (m) => JSON.stringify(m));
  }

  /**
   * Where "Insert my text here" would put rejection `id`'s typed text: at the change's place as
   * the replica tracked it (`Rejection.region.start`), in UTF-16 code units of the current
   * text. Unlike Re-apply it doesn't follow the server's rule, and never deletes (`removed`:
   * the change also removed text, which isn't put back). Refused for a change of more than one
   * hunk (no one place), with no typed text, or whose reply was lost unless the record shows it
   * never landed (`presence`, checked first). Changes nothing.
   */
  insertHerePreview(id: number): InsertPreview {
    const plan = this.insertPlan(id);
    if (!("byte" in plan)) return plan;
    return { at: this.to16(plan.byte), text: plan.r.text, removed: plan.r.hunks.some((h) => h.start < h.end) };
  }

  /**
   * Insert rejection `id`'s typed text where `insertHerePreview` says, as a new local edit in
   * its own undo group (`opts.group`, default a fresh one: never composed with the edits
   * around it), and dismiss the rejection. Refused as the preview is; a change whose reply was
   * lost and that landed (`already-present`) is dismissed, nothing inserted. The host checks
   * its own conditions first (edit rights, no composition in progress).
   */
  insertHere(id: number, opts: { group?: string } = {}): InsertHereResult {
    const plan = this.insertPlan(id);
    if (!("byte" in plan)) {
      if (plan.refused === "already-present") this.dismiss(id);
      return plan;
    }
    const { r, byte } = plan;
    const at = this.to16(byte);
    const group = opts.group ?? `insert-here-${++this.insertGroups}`;
    const op = this.applyLocal([{ start: byte, end: byte, insert: r.text }], { group });
    if (mayHaveApplied(r)) this.noteReapplied(id);
    this.dismiss(id);
    return { op, at, text: r.text };
  }

  /** "Insert my text here"'s checks, in the editor's order: the rejection and its text, one
   * hunk, then (a lost reply) the record; `byte`: where it goes, in bytes of the text. */
  private insertPlan(id: number): { r: Rejection; byte: number } | { refused: InsertRefusal } {
    const r = this._rejected.find((x) => x.id === id);
    if (!r || !r.text) return { refused: "unavailable" };
    if (r.hunks.length > 1) return { refused: "multi-hunk" };
    if (mayHaveApplied(r)) {
      const p = this.presence(id);
      if (p === "present") return { refused: "already-present" };
      if (p !== "absent") return { refused: "cant-tell" };
    }
    const byte = r.region.start;
    if (!this._text.isBoundary(byte)) return { refused: "unavailable" };
    return { r, byte };
  }

  /** UTF-8 offset `byte` of the current text in UTF-16 code units, through the rope's index
   * (no scan of the text); clamped to the text, and to the character it falls inside. */
  private to16(byte: number): number {
    const t = this._text;
    let b = Math.max(0, Math.min(byte, t.length8));
    for (;;) {
      const i = t.byteToIndex(b);
      if (i >= 0) return i;
      b--;
    }
  }

  /** What `onParticipants` compares: the snapshot without this connection's own
   * `lastActiveAt`, so the person's own typing and caret moves never call back by themselves
   * (the value rides along with a callback made for another reason). */
  private participantsKey(ps: Participant[]): string {
    return JSON.stringify(ps.map((p) => (p.isSelf ? { ...p, lastActiveAt: 0 } : p)));
  }

  private watch<T>(set: Set<Watcher<T>>, cb: Listener<T>, now: () => T, key: (v: T) => string): () => void {
    const w: Watcher<T> = { cb, last: key(now()) };
    set.add(w);
    return () => {
      set.delete(w);
    };
  }

  /** Something the snapshots read may have changed: ask for a delivery (one at a time). */
  private dirty(): void {
    if (this.dead || this.participantWatchers.size + this.markWatchers.size === 0) return;
    if (this.delivering) {
      this.frameDue = true; // after this delivery
      return;
    }
    if (this.frameDue) return;
    this.frameDue = true;
    this.schedule(() => this.deliver());
  }

  /** One delivery: each listener whose snapshot changed gets the latest, once. */
  private deliver(): void {
    if (!this.frameDue || this.delivering) return;
    this.frameDue = false;
    if (this.dead) return;
    this.delivering = true;
    try {
      this.deliverTo(this.participantWatchers, () => this.participants(), (ps) => this.participantsKey(ps));
      this.deliverTo(this.markWatchers, () => this.marks(), (m) => JSON.stringify(m));
    } finally {
      this.delivering = false;
    }
    if (this.frameDue) {
      // changed during a callback: one more delivery, scheduled as usual
      this.frameDue = false;
      this.dirty();
    }
  }

  private deliverTo<T>(set: Set<Watcher<T>>, now: () => T, keyOf: (v: T) => string): void {
    if (set.size === 0) return;
    const v = now();
    const key = keyOf(v);
    for (const w of [...set]) {
      if (w.last === key || !set.has(w)) continue;
      w.last = key;
      w.cb(v);
    }
  }

  /** After a roster change: each connection's caret, and when it last moved (a caret re-sent
   * at a later version without moving doesn't count). */
  private trackActivity(): void {
    const now = this.timers.now();
    const keep = new Set<string>();
    const note = (key: string, c: CaretAt | null | undefined) => {
      keep.add(key);
      const caret = c ?? null;
      const was = this.activity.get(key);
      if (!was || this.caretKey(was.caret) !== this.caretKey(caret)) this.activity.set(key, { caret, at: now });
      else was.caret = caret;
    };
    for (const r of this._roster) {
      note(`${r.handle}:`, r.devices ? null : r.cursor);
      for (const d of r.devices ?? []) note(`${r.handle}:${d.client}`, d.cursor);
    }
    for (const k of [...this.activity.keys()]) if (!keep.has(k)) this.activity.delete(k);
  }

  /** A caret as compared for activity: where it is in the current text. */
  private caretKey(c: CaretAt | null): string {
    if (!c) return "-";
    if (c.root !== this.root) return `${c.root}`;
    const v = c.version ?? this._version;
    const a = this.mapFromVersion(c.anchor, v);
    const h = this.mapFromVersion(c.head, v);
    return a === null || h === null ? `@${v}:${c.anchor}:${c.head}` : `${a}:${h}`;
  }

  /** A participant's connection changed the text: it is active now. */
  private touch(pid: Handle, client: number): void {
    const now = this.timers.now();
    for (const k of [`${pid}:${client}`, `${pid}:`]) {
      const a = this.activity.get(k);
      if (a) a.at = now;
    }
  }

  /**
   * Start again from a fresh snapshot (after `onReload`). Pending changes were already
   * handed to `onRejected`.
   */
  reset(snapshot: { text: string; version: number }): void {
    if (this.dead) return;
    this.rejectAll(null);
    // every open region now moves by a diff of the texts, not the server's changes
    for (const r of this._rejected) this.reloaded.add(r.id);
    const old = this._text.toString();
    this.serverText = Rope.of(snapshot.text);
    this._text = this.serverText;
    this._version = snapshot.version;
    this.seenAt = "all"; // the snapshot has every root's change at its version
    this.history = [];
    this.historyFrom = snapshot.version;
    this.sinceOp = null;
    this.sinceFor = null;
    this.stash = null;
    this.snapshotOp = null;
    const d = diffText(old, snapshot.text);
    if (d.length) {
      this.moveRejected(d);
      this.moveCursor(d);
      this.emit("change", { hunks: d, by: null, local: false, ...NOT_AN_EVENT });
    }
    this.dirty();
  }

  close(): void {
    this.dead = true;
    this.clearResend();
    this.unsub();
  }

  onChange(cb: Listener<ChangeInfo>): () => void {
    return this.on("change", cb);
  }
  onRoster(cb: Listener<RosterEntry[]>): () => void {
    return this.on("roster", cb);
  }
  /** A local change left the text, refused: the host should show it and offer re-apply. */
  onRejected(cb: Listener<Rejection>): () => void {
    return this.on("rejected", cb);
  }
  /** Local changes the server applied. */
  onAck(cb: Listener<{ ops: OpId[]; version: number }>): () => void {
    return this.on("ack", cb);
  }
  /** The client can't continue from its version (`MPC-E112`, or a divergence): fetch a
   * snapshot and call `reset`. */
  onReload(cb: Listener<{ reason: string; error: ErrorReport | null }>): () => void {
    return this.on("reload", cb);
  }
  /** Every roster delta as the host sent it (claims and notes included). */
  onRosterEvent(cb: Listener<RosterEvent>): () => void {
    return this.on("rosterEvent", cb);
  }
  /** A refused undo, redo or other request that wasn't typed text, and the host's `error`
   * frames. */
  onError(cb: Listener<ErrorReport>): () => void {
    return this.on("error", cb);
  }
  /** The reply to `undo()` / `redo()`: how many steps (0: nothing to undo). */
  onUndo(cb: Listener<UndoResult>): () => void {
    return this.on("undo", cb);
  }
  /** A `closed` frame came through the transport (most hosts report it via
   * `LiveTransport.onClose` instead). */
  /** A change whose reply was lost (`MPC-E000`) landed after all: it left `rejected`. */
  onLanded(cb: Listener<Landed>): () => void {
    return this.on("landed", cb);
  }
  /** A change whose reply was lost landed after the person re-applied it: it may be in the
   * text twice. */
  onDuplicateRisk(cb: Listener<DuplicateRisk>): () => void {
    return this.on("duplicateRisk", cb);
  }
  onClosed(cb: Listener<{ reason: CloseReason; error: ErrorReport | null }>): () => void {
    return this.on("closed", cb);
  }

  // ---- frames

  private onFrame(f: ServerFrame): void {
    if (this.dead) return;
    switch (f.type) {
      case "ack":
        return this.onAckFrame(f.op, f.version, f.hunks);
      case "refused":
        return this.onRefused(f.op, f.error);
      case "change":
        // while a `since` is out, its reply covers every change up to then
        if (this.sinceOp === null) this.onEvent(f.event);
        return;
      case "events":
        return this.onEvents(f.op, f.events);
      case "roster":
        this._roster = f.entries.map((e) => this.stamp(e));
        this.trackActivity();
        this.emit("roster", this._roster);
        return;
      case "roster_event":
        return this.foldRosterEvent(f.event);
      case "snapshot":
        if (f.op !== this.snapshotOp) return;
        this.snapshotOp = null;
        this.reset({ text: f.text, version: f.version });
        this.sendCursor();
        return;
      case "undone":
        return this.onUndone(f.op, f.steps, f.version, f.notice ?? null);
      case "error":
        this.emit("error", f.error);
        return;
      case "closed":
        this.emit("closed", { reason: f.reason, error: f.error ?? null });
        return;
      case "welcome":
        return; // the transport's (`LiveTransport.connect`); a reconnect is `reconnected`
    }
  }

  private onUndone(op: number, steps: number, version: number, notice: ErrorReport | null): void {
    const kind = this.undoOps.get(op);
    if (!kind) return;
    this.undoOps.delete(op);
    // its changes come first; one missing means lost frames
    if (version > this._version) this.askSince();
    this.emit("undo", { op, kind, steps, version, notice });
  }

  /**
   * Ask for the changes since this client's version (`events_since`): after a gap, an ack
   * past the next version, or when the host suspects lost frames (a reconnect). The reply
   * also settles the change in flight: sent after it, it lists it if it was applied.
   */
  resync(): void {
    if (this.dead) return;
    // a `since` already out may have lost its reply: a new one replaces it
    this.sinceOp = this.nextWire++;
    this.sinceFor = this.inflight?.op ?? null;
    this.t.send({ type: "since", op: this.sinceOp, version: this._version });
  }

  private askSince(): void {
    if (this.sinceOp === null) this.resync();
  }

  private onAckFrame(op: number, version: number, hunks: Hunk[]): void {
    const e = this.inflight;
    if (!e || e.op !== op) return; // settled already (e.g. by a `since` reply)
    // changes before ours haven't reached this client: fill the gap first (an ack that
    // applied nothing is at the server's version then, so any version ahead is a gap)
    if (version > this._version + (hunks.length > 0 ? 1 : 0)) {
      this.stash = { op, version, hunks };
      return this.askSince();
    }
    this.settleInflight(e, version, hunks);
  }

  /** The change in flight was applied as `hunks`, now at `version` (or nothing applied). */
  private settleInflight(e: Entry, version: number, hunks: Hunk[]): void {
    this.inflight = null;
    this.settled.add(e.op!);
    if (this.stash?.op === e.op) this.stash = null;
    if (e.doomed) return this.diverged("the server applied a change the client saw conflict");
    const after = e.before.apply(e.hunks);
    if (hunks.length > 0) {
      const at = this.placeOf(version, this.root);
      if (at === "seen" || at === "gap") return this.diverged(`ack at ${version} after ${this._version}`);
      const got = this.serverText.apply(hunks);
      if (!got.equals(after)) return this.diverged("the server's rebase differs from the client's");
      this.serverText = got;
      this.advance(version, this.root, hunks, e.sentClient ?? this.clientId);
    } else if (!after.equals(this.serverText)) {
      return this.diverged("the server applied nothing where the client changed text");
    }
    this.emit("ack", { ops: e.ops, version: this._version });
    this.flush();
  }

  private onRefused(op: number, error: ErrorReport): void {
    this.undoOps.delete(op);
    if (op === this.snapshotOp) {
      this.snapshotOp = null;
      this.emit("error", error);
      return;
    }
    if (op === this.sinceOp) {
      this.sinceOp = null;
      this.sinceFor = null;
      return this.reloadNeeded("the changes since aren't available", error);
    }
    const e = this.inflight;
    if (!e || e.op !== op) {
      if (!this.settled.has(op)) this.emit("error", error);
      return;
    }
    this.refuseInflight(e, error);
  }

  private refuseInflight(e: Entry, error: ErrorReport): void {
    this.inflight = null;
    // a kept reconnect's `since` settles this edit for good (read once)
    const definitive = this.keptFor !== null && this.keptFor === e.op;
    this.keptFor = null;
    this.settled.add(e.op!);
    if (this.stash?.op === e.op) this.stash = null;
    if (error.id === ERR.BASE_EXPIRED) {
      this.queue.unshift(e);
      return this.reloadNeeded("base expired", error);
    }
    if (e.doomed) {
      e.doomed.error = error;
      this._rejected.push(e.doomed);
      this.emit("rejected", e.doomed);
    } else {
      // not foreseen (a rate limit, a bad hunk, a conflict the client didn't see): take it out
      const rej = this.rejection(e, error);
      if (error.id === ERR.NOT_APPLIED && !definitive) {
        const client = e.sentClient;
        rej.asOf = { version: this._version, client, undoInFlight: client !== undefined && this.undoLostOn.has(client) };
        const capped = this.capFor(e);
        if (capped) rej.asOf.until = capped.until;
        if (client !== undefined) {
          this.lost.set(client, { rejection: rej, state: "open" });
          if (this.lost.size > WATCH_MAX) this.lost.delete(this.lost.keys().next().value!);
        }
      }
      const inv = e.before.invert(e.hunks);
      const reg = this.regionOf(e);
      this.recarry(inv, this.serverText, [{ rej, ...reg }], null);
    }
    this.flush();
  }

  private onEvents(op: number, events: ChangeEvent[]): void {
    if (op !== this.sinceOp) return;
    const forOp = this.sinceFor;
    this.sinceOp = null;
    this.sinceFor = null;
    for (const ev of events) {
      const at = this.placeOf(ev.version, ev.root);
      if (at === "seen") continue;
      const e = this.inflight;
      if (e && e.op === forOp && at !== "gap" && ev.root === this.root && this.isOwn(ev, e)) {
        this.settleInflight(e, ev.version, coalesce(ev.hunks));
        continue;
      }
      this.onEvent(ev);
      if (this.sinceOp !== null) return; // a gap inside the reply: asked again
    }
    // sent after the change in flight, the reply would list it had it been applied: it wasn't
    const e = this.inflight;
    const st = this.stash;
    if (e && st && st.op === e.op && st.hunks.length === 0 && this._version >= st.version) {
      // its ack said nothing applied (already in the text): settled, now that the gap is filled
      this.settleInflight(e, this._version, []);
    } else if (e && e.op === forOp) {
      this.refuseInflight(e, {
        id: ERR.NOT_APPLIED,
        message: "the change wasn't applied (its reply was lost)",
      });
    }
    this.stash = null;
  }

  /** Whether `ev` is the change in flight, as the server applied it. Applied, it carries the
   * client ID of the connection it was sent on (`sentClient`), which a reconnect since
   * replaced: either ID is this client's for this edit. */
  private isOwn(ev: ChangeEvent, e: Entry): boolean {
    if (this.stash && this.stash.op === e.op) return this.stash.hunks.length > 0 && ev.version === this.stash.version;
    // only an edit is the edit in flight (an undo or redo can carry the same hunks); an older
    // kit sends no kind (`kindOf`: none), and is read by client ID and hunks as before kinds
    const k = this.kindOf(ev.kind);
    if (k !== "edit" && k !== "none") return false;
    // the ID it went out on counts only up to the end of its lease, when a later one took it
    const sent = e.sentClient;
    const capped = this.capFor(e);
    const sentCounts = sent !== undefined && (!capped || (capped.until !== null && ev.version <= capped.until));
    // a later lease's change under the writer it went out on (given back to this client
    // without being kept, or to another connection): never this edit
    if (capped && !sentCounts && ev.client === sent) return false;
    const ids = [sentCounts ? sent : undefined, this.clientId].filter((c): c is number => c !== undefined);
    if (ids.length > 0 && !ids.includes(ev.client)) return false;
    const hs = coalesce(ev.hunks);
    return hs.length === e.hunks.length && hs.every((h, i) => sameHunk(h, e.hunks[i]));
  }

  private onEvent(ev: ChangeEvent): void {
    const at = this.placeOf(ev.version, ev.root);
    if (at === "seen") return; // this root's event at that version is in already
    if (at === "gap") return this.askSince();
    if (ev.root !== this.root) {
      this.advance(ev.version, ev.root, [], ev.client, ev.kind);
      this.resendCursor(); // the version moved: a caret sent at the last one is behind
      return;
    }
    const bad = this.serverText.validate(ev.hunks);
    if (bad) return this.diverged(`an incoming change doesn't fit (${bad.kind})`);
    const hs = coalesce(ev.hunks);
    this.advance(ev.version, ev.root, hs, ev.client, ev.kind);
    const old = this.serverText;
    this.serverText = old.apply(hs);
    this.recarry(hs, this.serverText, [], ev.pid, ev);
    if (hs.length > 0) this.touch(ev.pid, ev.client);
    this.checkLanded(ev);
    this.resendCursor();
  }

  /**
   * A change from the client ID a lost change went out on, after it was refused: that change
   * landing (the ID had at most that edit in flight). Open, it leaves `rejected` (`onLanded`);
   * re-applied, its text may be in twice (`onDuplicateRisk`). With a `kind` (kit v0.10.1), only
   * an `edit` is the change, and only when `presence` would say `present` (an `undo` or `redo`
   * is the unanswered undo's, and the change stays watched; any other kind, or an earlier
   * change from that ID without a kind, concludes nothing). Without a `kind` (an older kit), as
   * before kinds: any change is the lost one, unless an undo or redo was unanswered on that
   * connection (the change may be the undo's: nothing is concluded, `presence` says
   * `unknown`).
   */
  private checkLanded(ev: ChangeEvent): void {
    const l = this.lost.get(ev.client);
    if (!l) return;
    const a = l.rejection.asOf!;
    if (ev.version <= a.version) return;
    // a later lease of that writer: never the lost change
    if (a.until === null || (a.until !== undefined && ev.version > a.until)) return;
    const k = this.kindOf(ev.kind);
    if (k === "none") {
      if (a.undoInFlight) return;
    } else if (k !== "edit" || a.version < this.historyFrom || this.landing(a.version, ev.client, a.undoInFlight, a.until) !== "present") {
      return;
    }
    this.lost.delete(ev.client);
    if (typeof l.state === "object") {
      this.emit("duplicateRisk", { rejection: l.rejection, landed: ev.version, reapplied: l.state.reapplied });
      return;
    }
    this._rejected = this._rejected.filter((r) => r !== l.rejection);
    this.forget(l.rejection.id);
    this.emit("landed", { rejection: l.rejection, version: ev.version });
  }

  // ---- the roster

  /** A caret without a version is in the text at the version this client has now. */
  private stamp(e: RosterEntry): RosterEntry {
    const at = (c: CaretAt | null | undefined) => (c && c.version === undefined ? { ...c, version: this._version } : c);
    if (e.cursor && e.cursor.version === undefined) e = { ...e, cursor: at(e.cursor) };
    if (e.devices?.some((d) => d.cursor && d.cursor.version === undefined)) {
      e = { ...e, devices: e.devices.map((d) => ({ ...d, cursor: at(d.cursor) ?? null })) };
    }
    return e;
  }

  private foldRosterEvent(ev: RosterEvent): void {
    this.emit("rosterEvent", ev);
    const list = [...this._roster];
    const at = (who: Handle) => list.findIndex((r) => r.handle === who);
    const set = (who: Handle, patch: Partial<RosterEntry>) => {
      const i = at(who);
      if (i >= 0) list[i] = this.stamp({ ...list[i], ...patch });
    };
    switch (ev.kind) {
      case "snapshot":
        list.length = 0;
        for (const m of ev.members) list.push(this.stamp({ ...m, self: m.handle === this.selfHandle }));
        this.watching = ev.watching ?? 0;
        break;
      case "joined":
        if (at(ev.who) < 0) {
          list.push({
            handle: ev.who,
            name: ev.participant.name,
            colour: ev.participant.colour,
            kind: ev.participant.kind,
            role: "viewer",
            away: false,
            cursor: null,
            self: ev.who === this.selfHandle,
          });
        }
        break;
      case "left": {
        const i = at(ev.who);
        if (i >= 0) list.splice(i, 1);
        break;
      }
      case "role":
        set(ev.who, { role: ev.role });
        break;
      case "away":
        set(ev.who, { away: ev.away });
        break;
      case "cursor": {
        // the kit gives the version beside the caret; the host may put it inside
        const cursor = ev.cursor ? { ...ev.cursor, version: ev.cursor.version ?? ev.version } : null;
        // the participant's caret, as before (the host's last event a flush is that caret)
        const patch: Partial<RosterEntry> = { cursor };
        if (ev.client !== undefined) {
          // one connection's caret (kit v0.10.1): kept per (handle, client); a connection with
          // no caret (gone, or dropped it) leaves the list
          const i = at(ev.who);
          const was = i >= 0 ? (list[i].devices ?? []) : [];
          const k = was.findIndex((d) => d.client === ev.client);
          const client = ev.client;
          if (!cursor) patch.devices = was.filter((d) => d.client !== client);
          else if (k >= 0) patch.devices = was.map((d, j) => (j === k ? { ...d, cursor } : d));
          else patch.devices = [...was, { client, cursor }];
        }
        set(ev.who, patch);
        break;
      }
      case "watching":
        this.watching = ev.count;
        break;
      default:
        return; // rights, claims and notes: onRosterEvent only
    }
    this._roster = list;
    this.trackActivity();
    this.emit("roster", list);
  }

  // ---- the pending chain

  /**
   * Carry change `x` (on the text the chain's first entry was on) through the chain: each
   * entry is rebased past it as the server would (ours after), and `x` past each entry as the
   * mirror (incoming before). An entry that meets competing text leaves the text: in flight,
   * it is marked doomed (its refusal is coming); queued, it is rejected now. `x` ends as the
   * change from the old text to the new one, which is emitted.
   */
  private recarry(
    x: Hunk[],
    newBase: Rope,
    regions: Array<{ rej: Rejection; start: number; end: number }>,
    by: Handle | null,
    ev: ChangeEvent | null = null,
  ): void {
    const oldText = this._text;
    let base = newBase;
    const chain: Array<Entry | Held> = [];
    if (this.inflight && !this.inflight.doomed) chain.push(this.inflight);
    chain.push(...this.queue);
    const keep: Array<Entry | Held> = [];
    for (const e of chain) {
      if (isHeld(e)) {
        keep.push(e); // an undo or redo keeps its place
        continue;
      }
      // ours through x as the server carries it (as sent: r2.3); x through ours' gap form
      const r = e.carried.through(x, 0);
      if ("ok" in r) {
        const nx = Carried.of(x).mirrored(e.carried.gaps()).hunks();
        e.carried = r.ok;
        const hs = r.ok.hunks();
        for (const g of regions) {
          g.start = transform(g.start, hs, Bias.Before);
          g.end = transform(g.end, hs, Bias.After);
        }
        e.hunks = hs;
        e.before = base;
        base = base.apply(e.hunks);
        x = nx;
        keep.push(e);
        continue;
      }
      // competing text: e leaves; later entries see "undo e, then x"
      const oldAfter = e.before.apply(e.hunks);
      const rej = this.rejection(e, null);
      const reg = this.regionOf(e);
      // the region in the new base: e's range carried through x
      regions.push({
        rej,
        start: transform(reg.start, x, Bias.Before),
        end: transform(reg.end, x, Bias.After),
      });
      x = composeLen(oldAfter.length8, e.before.invert(e.hunks), x);
      if (e === this.inflight) e.doomed = rej;
    }
    this.queue = keep.filter((e) => e !== this.inflight);
    this._text = base;
    if (chain.length === 0 && regions.length === 0) {
      // nothing pending was carried: `x` is the incoming change itself and the text is the
      // server's, so the full check would recompute `newBase`. Its length is checked instead.
      if (base.length8 !== oldText.length8 + grow8(x)) return this.diverged("the carried change doesn't reproduce the text");
    } else {
      const check = oldText.apply(x);
      if (!check.equals(base)) return this.diverged("the carried change doesn't reproduce the text");
    }
    if (x.length) {
      this.moveRejected(x);
      this.moveCursor(x);
      this.emit("change", { hunks: x, by, local: false, ...eventFields(ev) });
    }
    for (const g of regions) {
      g.rej.region = { start: g.start, end: Math.max(g.start, g.end) };
      if (g.rej !== this.inflight?.doomed) {
        this._rejected.push(g.rej);
        this.emit("rejected", g.rej);
      }
    }
  }

  /** Send the next queued entry when nothing is in flight. */
  private flush(): void {
    while (!this.offline && this.queue.length) {
      const next = this.queue[0];
      if (isHeld(next)) {
        this.queue.shift(); // every edit before it has gone
        this.sendUndo(next.held, next.op);
        continue;
      }
      if (this.inflight) break;
      const e = this.queue.shift() as Entry;
      if (e.hunks.length === 0) {
        this.emit("ack", { ops: e.ops, version: this._version });
        continue;
      }
      e.op = this.nextWire++;
      e.base = this._version;
      e.sent = { hunks: e.hunks, base: this._version };
      e.carried = Carried.of(e.hunks); // the server carries exactly what's sent
      e.sentClient = this.clientId;
      e.sentConn = this.conns;
      this.inflight = e;
      const frame: ClientFrame = {
        type: "edit",
        op: e.op,
        root: this.root,
        base: this._version,
        hunks: e.hunks,
        ...(e.group !== undefined ? { group: e.group } : {}),
      };
      const bytes = frameBytes(frame, FRAME_MAX - FRAME_MARGIN);
      if (bytes !== null) {
        // never sent: over the frame cap, refused here as the host would (MPC-E113)
        this.refuseInflight(e, {
          id: ERR.BAD_EDIT,
          message: `bad edit: the edit is ${bytes} bytes of JSON, over the ${FRAME_MAX - FRAME_MARGIN}-byte limit for one frame`,
          details: { bytes, limit: FRAME_MAX - FRAME_MARGIN, frame_max: FRAME_MAX },
        });
        continue;
      }
      this.t.send(frame);
    }
    this.sendCursor();
  }

  private sendCursor(): void {
    if (!this.cursor || this.inflight || this.queue.length) return;
    const len = this._text.length8;
    const a = Math.min(this.cursor.anchor, len);
    const h = Math.min(this.cursor.head, len);
    const key = `${this._version}:${a}:${h}`;
    if (key === this.cursorSent) return;
    this.cursorSent = key;
    this.cursorAt = this.timers.now();
    this.clearResend();
    this.t.send({ type: "cursor", root: this.root, version: this._version, anchor: a, head: h });
  }

  /**
   * Remote changes moved the version: send the caret again at it (the host may have dropped the
   * last one as behind, and an idle person would stay unseen). At most one per `resendMs`, the
   * last version always going out in a trailing re-send; never while an edit is pending (its
   * ack sends the caret).
   */
  private resendCursor(): void {
    if (!this.cursor || this.resendTimer !== null) return;
    const wait = this.cursorAt + this.resendMs - this.timers.now();
    if (wait <= 0) return this.sendCursor();
    this.resendTimer = this.timers.set(() => {
      this.resendTimer = null;
      if (!this.dead) this.sendCursor();
    }, wait);
  }

  private clearResend(): void {
    if (this.resendTimer === null) return;
    this.timers.clear(this.resendTimer);
    this.resendTimer = null;
  }

  /** The caret through a change that isn't the person's own typing, as CodeMirror maps a
   * selection, so an editor's echo of it is the same bytes. */
  private moveCursor(hs: readonly Hunk[]): void {
    const c = this.cursor;
    if (!c) return;
    if (c.anchor === c.head) {
      const p = mapPos(c.anchor, hs, -1);
      this.cursor = { anchor: p, head: p };
      return;
    }
    const lo = mapPos(Math.min(c.anchor, c.head), hs, 1);
    const hi = mapPos(Math.max(c.anchor, c.head), hs, -1);
    this.cursor = c.anchor < c.head ? { anchor: lo, head: hi } : { anchor: hi, head: lo };
  }

  private rejection(e: Entry, error: ErrorReport | null): Rejection {
    const id = this.nextRejection++;
    if (e.sent) this.sentOf.set(id, e.sent);
    return {
      id,
      ops: e.ops,
      hunks: e.made.hunks,
      base: e.made.base,
      region: { start: 0, end: 0 },
      text: e.hunks.map((h) => h.insert).join(""),
      error,
    };
  }

  /** The span of an entry's hunks, on `before`. */
  private regionOf(e: Entry): { start: number; end: number } {
    const first = e.hunks[0];
    const last = e.hunks[e.hunks.length - 1];
    return { start: first ? first.start : 0, end: last ? last.end : 0 };
  }

  private rejectAll(error: ErrorReport | null): void {
    const all = [...(this.inflight && !this.inflight.doomed ? [this.inflight] : []), ...entries(this.queue)];
    const held = this.queue.filter(isHeld);
    if (this.inflight?.doomed) {
      this.reloaded.add(this.inflight.doomed.id);
      this._rejected.push(this.inflight.doomed);
      this.emit("rejected", this.inflight.doomed);
    }
    this.inflight = null;
    this.queue = [];
    // an undo or redo held behind them goes now, in their place (offline: on the reconnect)
    for (const q of held) {
      if (this.offline) this.queue.push(q);
      else this.sendUndo(q.held, q.op);
    }
    if (all.length === 0) return;
    const old = this._text.toString();
    for (const e of all) {
      const rej = this.rejection(e, error);
      rej.region = { start: 0, end: 0 }; // no place: Re-apply refuses it (`reloaded`)
      this.reloaded.add(rej.id);
      if (!error) this.reloadMade.add(rej.id);
      this._rejected.push(rej);
      this.emit("rejected", rej);
    }
    this._text = this.serverText;
    const d = diffText(old, this._text.toString());
    if (d.length) {
      this.moveRejected(d);
      this.moveCursor(d);
      this.emit("change", { hunks: d, by: null, local: false, ...NOT_AN_EVENT });
    }
  }

  private reloadNeeded(reason: string, error: ErrorReport | null): void {
    this.rejectAll(error);
    this.emit("reload", { reason, error });
  }

  private diverged(reason: string): void {
    this.reloadNeeded(`diverged: ${reason}`, null);
  }

  // ---- positions

  private moveRejected(hs: readonly Hunk[]): void {
    const doomed = this.inflight?.doomed;
    for (const r of doomed ? [...this._rejected, doomed] : this._rejected) {
      const start = transform(r.region.start, hs, Bias.Before);
      r.region = { start, end: Math.max(start, transform(r.region.end, hs, Bias.After)) };
    }
  }

  /**
   * Where an event for `root` at `version` stands: `seen` (that root's event at that version is
   * applied, or the version is behind), `same` (the current version, another root's event came
   * first), `next`, or `gap` (a version is missing: ask `since`).
   */
  private placeOf(version: number, root: string): "seen" | "same" | "next" | "gap" {
    if (version < this._version) return "seen";
    if (version === this._version) return this.seenAt === "all" || this.seenAt.has(root) ? "seen" : "same";
    return version === this._version + 1 ? "next" : "gap";
  }

  /** `root`'s change at `version` (`placeOf`: `next` or `same`) is applied: the version, the
   * roots seen at it, and the history (one entry per version: this root's hunks, `[]` until
   * they come). */
  private advance(version: number, root: string, hunks: Hunk[], client: number | undefined, kind?: ChangeEvent["kind"]): void {
    if (version !== this._version) {
      this._version = version;
      this.seenAt = new Set([root]);
      this.pushHistory(version, hunks, client, kind);
      return;
    }
    if (this.seenAt !== "all") this.seenAt.add(root);
    const last = this.history[this.history.length - 1];
    if (last && last.version === version) {
      if (root === this.root) last.hunks = hunks;
    } else this.pushHistory(version, hunks, client, kind);
  }

  private forget(id: number): void {
    this.reloaded.delete(id);
    this.sentOf.delete(id);
    this.reloadMade.delete(id);
  }

  private pushHistory(version: number, hunks: Hunk[], client: number | undefined, kind: ChangeEvent["kind"]): void {
    this.history.push(kind === undefined ? { version, hunks, client } : { version, hunks, client, kind });
    if (this.history.length > HISTORY) {
      this.history.splice(0, this.history.length - HISTORY);
      this.historyFrom = this.history[0].version - 1;
    }
  }

  /** A position in the root's text at `version`, in the client's current text (or `null`). */
  private mapFromVersion(pos: number, version: number): number | null {
    return this.mapFrom(pos, version, Bias.After);
  }

  /** As `mapFromVersion`, with `bias` through the server's changes since `version`. */
  private mapFrom(pos: number, version: number, bias: Bias): number | null {
    if (version > this._version) return null;
    if (version < this._version) {
      const i = this.history.findIndex((h) => h.version === version + 1);
      if (i < 0) return null;
      for (const h of this.history.slice(i)) pos = transform(pos, h.hunks, bias);
    }
    if (this.inflight && !this.inflight.doomed) pos = transform(pos, this.inflight.hunks, Bias.Before);
    for (const e of entries(this.queue)) pos = transform(pos, e.hunks, Bias.Before);
    return pos;
  }

  private on<K extends keyof Events>(k: K, cb: Listener<Events[K]>): () => void {
    this.ls[k].add(cb);
    return () => {
      this.ls[k].delete(cb);
    };
  }

  private emit<K extends keyof Events>(k: K, v: Events[K]): void {
    for (const cb of [...this.ls[k]]) cb(v);
  }
}

/** One hunk turning `a` into `b` (common prefix and suffix kept), in UTF-8 bytes of `a`. */
export function diffText(a: string, b: string): Hunk[] {
  if (a === b) return [];
  let p = 0;
  const n = Math.min(a.length, b.length);
  while (p < n && a.charCodeAt(p) === b.charCodeAt(p)) p++;
  if (p > 0 && isHigh(a.charCodeAt(p - 1))) p--;
  let s = 0;
  while (s < n - p && a.charCodeAt(a.length - 1 - s) === b.charCodeAt(b.length - 1 - s)) s++;
  if (s > 0 && isLow(a.charCodeAt(a.length - s))) s--;
  const start = utf8Len(a.slice(0, p));
  return [
    {
      start,
      end: start + utf8Len(a.slice(p, a.length - s)),
      insert: b.slice(p, b.length - s),
    },
  ];
}

/**
 * Where byte `pos` goes through `hunks` (sorted, non-overlapping), as CodeMirror's
 * `ChangeSet.mapPos(pos, assoc)` maps it in `MapMode.Simple` with one section per hunk: before a
 * hunk, unchanged; at its start, or inside it with `assoc` -1, its start; inside it with
 * `assoc` 1, the end of its insert; at an insertion, before it (-1) or after it (1); at the end
 * of a deletion or replacement, after it. (A selection range maps its start with 1, its end
 * and an empty caret with -1: `SelectionRange.map`.)
 */
export function mapPos(pos: number, hunks: readonly Hunk[], assoc: -1 | 1): number {
  let delta = 0;
  for (const h of hunks) {
    if (h.start > pos) break;
    const len = h.end - h.start;
    if (h.end > pos || (h.end === pos && assoc < 0 && len === 0)) {
      return pos === h.start || assoc < 0 ? h.start + delta : h.start + delta + utf8Len(h.insert);
    }
    delta += utf8Len(h.insert) - len;
  }
  return pos + delta;
}

/** How many UTF-8 bytes `hunks` add to the text they apply to (negative: remove). */
function grow8(hunks: readonly Hunk[]): number {
  let n = 0;
  for (const h of hunks) n += utf8Len(h.insert) - (h.end - h.start);
  return n;
}

/** A frame's JSON size in UTF-8 bytes when it is over `limit`, else `null` (cheap for small
 * frames: a JSON string is at most 6 bytes per UTF-16 unit). */
export function frameBytes(frame: ClientFrame | ServerFrame, limit: number): number | null {
  if (frame.type === "edit") {
    let units = 0;
    for (const h of frame.hunks) units += h.insert.length;
    if (units * 6 + frame.hunks.length * 64 + 512 <= limit) return null;
  }
  const n = utf8Len(JSON.stringify(frame));
  return n > limit ? n : null;
}

const isHigh = (c: number) => c >= 0xd800 && c < 0xdc00;
const isLow = (c: number) => c >= 0xdc00 && c < 0xe000;

const sameHunk = (a: Hunk, b: Hunk) => a.start === b.start && a.end === b.end && a.insert === b.insert;

/** A rejected change whose reply was lost, with a record to check (what a host shows as
 * "may have applied": Re-apply checks `presence` first, HOST.md). */
const mayHaveApplied = (r: Rejection) => r.error?.id === ERR.NOT_APPLIED && r.asOf !== undefined;
