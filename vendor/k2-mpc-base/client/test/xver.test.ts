// The cross-version rows (client/WIRE.md, Wire versions and Server too old): this client against
// a reference live host (tools/xver/host) built on an older kit's real session, over the host's
// stdio, driven the way a host's editor drives the library (`TestHost`, live-host.ts).
//
// - kit v0.20.0 (wire 3): handshake, open, edits both ways and an agent's, a caret in the
//   roster, the old host's two refusals (a frame it doesn't take; an edit its kit refuses), and a
//   dropped socket's reconnect, with exact counts; the same against this tree's own kit (the
//   control);
// - kit v0.14.0 (wire 2): refused cleanly when the client asks for wire 3 (`MPC-E118`, nothing
//   sent, no retry), and working as before with the default `minWire`.
//
// Run only by `tools/xver/xver.sh node` (it builds the hosts and sets XVER_HOST_V020,
// XVER_HOST_V014, XVER_HOST_MAIN and XVER=1); a missing host fails the row, never skips it.
// XVER_PLANT names a plant for a plant run: `ungated-frame-to-old-host` (the client sends a frame
// v0.20.0 doesn't take) and `old-wire-accepted` (the wire check planted out).

import { spawn, type ChildProcessByStdio } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { createInterface } from "node:readline";
import type { Readable, Writable } from "node:stream";
import { fileURLToPath } from "node:url";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { LiveText } from "../src/live";
import { wireCheck, wireRefusal, type ClientFrame, type CloseEvent, type ConnectOptions, type ErrorReport, type LiveTransport, type RosterEntry, type ServerFrame, type Welcome } from "../src/wire";
import { TestHost } from "./live-host";

const HERE = dirname(fileURLToPath(import.meta.url));
const MAIN_KIT = /^version = "([^"]+)"/m.exec(readFileSync(join(HERE, "../../crates/base/Cargo.toml"), "utf8"))![1];
const PLANT = process.env.XVER_PLANT ?? "";

type Msg = { ctl?: string; conn?: number; frame?: ServerFrame & Record<string, unknown>; dropped?: boolean; [k: string]: unknown };

/** One reference host process: its lines in and out. */
class HostProc {
  readonly ready: Promise<{ kit: string; wire: number | null }>;
  readonly conns = new Map<number, (m: Msg) => void>();
  private readonly ctlWaiters: Array<{ name: string; resolve: (m: Msg) => void }> = [];
  private nextConn = 1;
  private exited = false;

  constructor(private readonly child: ChildProcessByStdio<Writable, Readable, null>) {
    let readyResolve!: (r: { kit: string; wire: number | null }) => void;
    let readyReject!: (e: unknown) => void;
    this.ready = new Promise((r, j) => {
      readyResolve = r;
      readyReject = j;
    });
    // a host that can't start, or ends before its first line, fails the row at once
    child.on("error", (e) => readyReject(e));
    child.on("exit", (code) => {
      this.exited = true;
      readyReject(new Error(`the host exited (${String(code)}) before its first line`));
    });
    createInterface({ input: child.stdout }).on("line", (l) => {
      const m = JSON.parse(l) as Msg;
      if (m.ctl === "ready") return readyResolve({ kit: m.kit as string, wire: (m.wire as number | null) ?? null });
      if (m.ctl !== undefined) {
        const i = this.ctlWaiters.findIndex((w) => w.name === m.ctl);
        if (i >= 0) this.ctlWaiters.splice(i, 1)[0].resolve(m);
        return;
      }
      if (typeof m.conn === "number") this.conns.get(m.conn)?.(m);
    });
  }

  static start(path: string | undefined): HostProc {
    expect(path, "the host binary (tools/xver/xver.sh node sets XVER_HOST_*)").toBeTruthy();
    return new HostProc(spawn(path!, [], { stdio: ["pipe", "pipe", "inherit"] }));
  }

  get alive(): boolean {
    return !this.exited;
  }
  conn(): number {
    return this.nextConn++;
  }
  send(o: unknown): void {
    this.child.stdin.write(JSON.stringify(o) + "\n");
  }
  ctl(o: Record<string, unknown>, reply: string): Promise<Msg> {
    return new Promise((resolve) => {
      this.ctlWaiters.push({ name: reply, resolve });
      this.send(o);
    });
  }
  async read(): Promise<{ text: string; version: number }> {
    const m = await this.ctl({ ctl: "read" }, "text");
    return { text: m.text as string, version: m.version as number };
  }
  async stats(): Promise<Record<string, Record<string, number>>> {
    return (await this.ctl({ ctl: "stats" }, "stats")).received as Record<string, Record<string, number>>;
  }
  stop(): void {
    if (!this.exited) this.child.kill();
  }
}

/** A host editor's transport to the reference host: one "socket" (host connection) at a time. */
class HostTransport implements LiveTransport {
  conn: number | null = null;
  connects = 0;
  readonly welcomes: Welcome[] = [];
  /** Host frames by type, after each welcome. */
  readonly received = new Map<string, number>();
  readonly errors: ErrorReport[] = [];
  readonly refused: Array<{ op: number; error: ErrorReport }> = [];
  /** Client frames sent, by type. */
  readonly sent = new Map<string, number>();
  private readonly frameLs = new Set<(f: ServerFrame) => void>();
  private readonly early: ServerFrame[] = [];
  private readonly closeLs = new Set<(e: CloseEvent) => void>();

  constructor(
    private readonly proc: HostProc,
    private readonly pid: string,
    private readonly name: string,
  ) {}

  connect(opts: ConnectOptions): Promise<Welcome> {
    const n = this.proc.conn();
    this.conn = n;
    this.connects++;
    return new Promise((resolve, reject) => {
      let welcomed = false;
      this.proc.conns.set(n, (m) => {
        if (m.dropped) {
          if (this.conn === n) this.conn = null;
          if (!welcomed) return reject({ reason: "network", retry: true } satisfies CloseEvent);
          for (const l of [...this.closeLs]) l({ reason: "network", retry: true });
          return;
        }
        const f = m.frame!;
        if (!welcomed && f.type === "welcome") {
          welcomed = true;
          const w = { ...(f as unknown as Record<string, unknown>) };
          delete w.type;
          this.welcomes.push(w as unknown as Welcome);
          return resolve(w as unknown as Welcome);
        }
        this.received.set(f.type, (this.received.get(f.type) ?? 0) + 1);
        if (f.type === "error") this.errors.push((f as { error: ErrorReport }).error);
        if (f.type === "refused") this.refused.push(f as unknown as { op: number; error: ErrorReport });
        // frames before the replica subscribes (the host sends its roster right after the
        // welcome) wait for it, as a host transport holds them for the replica it builds
        if (this.frameLs.size === 0) this.early.push(f);
        else for (const l of [...this.frameLs]) l(f);
      });
      this.proc.send({ ctl: "connect", conn: n, pid: this.pid, name: this.name, resume: opts.resume, prev: opts.prev });
    });
  }
  send(f: ClientFrame): void {
    if (this.conn === null) return;
    this.sent.set(f.type, (this.sent.get(f.type) ?? 0) + 1);
    this.proc.send({ conn: this.conn, frame: f });
  }
  /** A frame the library would never send, straight to the host. */
  raw(f: Record<string, unknown>): void {
    if (this.conn !== null) this.proc.send({ conn: this.conn, frame: f });
  }
  onFrame(cb: (f: ServerFrame) => void): () => void {
    this.frameLs.add(cb);
    const early = this.early.splice(0);
    if (early.length) queueMicrotask(() => early.forEach((f) => cb(f)));
    return () => this.frameLs.delete(cb);
  }
  onClose(cb: (e: CloseEvent) => void): () => void {
    this.closeLs.add(cb);
    return () => this.closeLs.delete(cb);
  }
  close(): void {
    if (this.conn !== null) this.proc.send({ ctl: "close", conn: this.conn });
    this.conn = null;
  }
}

const timers = { set: (f: () => void, ms: number) => setTimeout(f, ms), clear: (h: unknown) => clearTimeout(h as ReturnType<typeof setTimeout>), now: () => Date.now(), random: () => 0.5 };
const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));
/** Waits for `cond` (up to `ms`), then asserts it with `what`: a timeout fails at that assert. */
async function until(cond: () => boolean, what: string, ms = 10_000): Promise<void> {
  const end = Date.now() + ms;
  while (!cond() && Date.now() < end) await sleep(5);
  expect(cond(), what).toBe(true);
}

/** An editor on the reference host: its transport, its `TestHost`, and what its replica saw. */
function editor(proc: HostProc, pid: string, name: string, minWire?: number) {
  const t = new HostTransport(proc, pid, name);
  const seen = { acks: 0, remote: 0, closed: [] as CloseEvent[] };
  const h = new TestHost(t, {
    timers,
    reconnect: { minMs: 20, maxMs: 40 },
    ...(minWire !== undefined ? { minWire } : {}),
    on: { ack: () => void seen.acks++, closed: (e) => void seen.closed.push(e) },
  });
  let watched: LiveText | null = null;
  const watch = () => {
    if (h.live && h.live !== watched) {
      watched = h.live;
      h.live.onChange((c) => {
        if (!c.local) seen.remote++;
      });
    }
  };
  return { t, h, seen, watch };
}
type Editor = ReturnType<typeof editor>;

/** Type one line at the end of `e`'s text and wait for its ack. */
async function typeLine(e: Editor, line: string): Promise<void> {
  const before = e.seen.acks;
  const at = new TextEncoder().encode(e.h.text).length;
  e.h.type([{ start: at, end: at, insert: line }]);
  await until(() => e.seen.acks === before + 1 && e.h.pending === 0, `${line.trim()} acked`);
}

let procs: HostProc[] = [];
let hosts: TestHost[] = [];
beforeEach(() => {
  procs = [];
  hosts = [];
  if (PLANT === "ungated-frame-to-old-host") {
    // a future client: a frame v0.20.0 doesn't take, sent with every caret whatever the welcome lists
    const real = LiveText.prototype.setCursor;
    vi.spyOn(LiveText.prototype, "setCursor").mockImplementation(function (this: LiveText, a: number, b: number) {
      real.call(this, a, b);
      const self = this as unknown as { t: LiveTransport; dead: boolean };
      if (!self.dead) self.t.send({ type: "focus", req: 1, focus: null } as ClientFrame);
    });
  }
  if (PLANT === "old-wire-accepted") vi.spyOn(wireCheck, "refusal").mockReturnValue(null);
});
afterEach(() => {
  for (const h of hosts) h.destroy();
  for (const p of procs) p.stop();
  vi.restoreAllMocks();
});

/** The cross-version scenario against the host at `path`, whose kit must be `kit`. */
async function scenario(path: string | undefined, kit: string) {
  const proc = HostProc.start(path);
  procs.push(proc);
  const ready = await proc.ready;
  // 1. the handshake: the host names its kit, and each welcome its wire and features
  expect(ready.kit, "the host's kit").toBe(kit);
  const a = editor(proc, "ada", "Ada");
  const b = editor(proc, "bob", "Bob");
  hosts.push(a.h, b.h);
  await until(() => a.h.state === "live" && b.h.state === "live", "both editors live");
  a.watch();
  b.watch();
  for (const w of [...a.t.welcomes, ...b.t.welcomes]) {
    expect(w.wire, "welcome.wire").toBe(3);
    expect(w.features, "welcome.features").toEqual(["view_address"]);
  }
  // 2. open: both replicas hold the host's text
  const opened = await proc.read();
  expect([a.h.text, b.h.text], "both replicas open at the host's text").toEqual([opened.text, opened.text]);
  // 3. presence: Ada's caret reaches Bob's roster, with exactly the two of them
  let bobRoster: readonly RosterEntry[] = [];
  b.h.live!.onRoster((r) => (bobRoster = r));
  a.h.live!.setCursor(2, 2);
  const caretIn = () => bobRoster.some((m) => m.handle === "ada" && m.cursor !== null);
  for (const end = Date.now() + 10_000; !caretIn() && Date.now() < end; ) await sleep(5);
  if (!caretIn()) {
    // what each side had, for the failure's message
    const stats = await proc.stats();
    expect(caretIn(), `Ada's caret in Bob's roster (Ada sent ${JSON.stringify([...a.t.sent])}; Bob got ${JSON.stringify([...b.t.received])}; Bob's roster ${JSON.stringify(bobRoster)}; the host got ${JSON.stringify(stats)})`).toBe(true);
  }
  expect(bobRoster.map((m) => m.handle).sort(), "the roster: the two editors").toEqual(["ada", "bob"]);
  // 4. edits both ways, then an agent's, one at a time so each has its own ack
  for (let i = 0; i < 20; i++) {
    await typeLine(a, `a${i}\n`);
    await typeLine(b, `b${i}\n`);
  }
  for (let i = 0; i < 5; i++) {
    const r = await proc.ctl({ ctl: "agent_write", insert: `agent${i}\n` }, "agent_wrote");
    expect(r.version, "the agent's write applied").toBeGreaterThan(0);
  }
  await until(() => a.h.text.includes("agent4\n") && b.h.text.includes("agent4\n"), "the agent's writes on both replicas");
  // 5. the old host's refusals: a frame it doesn't take, and an edit its kit refuses; the
  //    connection stays either way
  const e0 = a.t.errors.length;
  a.t.raw({ type: "watch" });
  await until(() => a.t.errors.length > e0, "the unknown frame answered with an error");
  expect(a.t.errors[e0].id, "the unknown frame's error").toBe("MPC-E113");
  const v = (await proc.read()).version;
  a.t.raw({ type: "edit", op: 999_999, root: "source", base: v, hunks: [{ start: 1_000_000, end: 1_000_000, insert: "x" }] });
  await until(() => a.t.refused.some((r) => r.op === 999_999), "the bad edit refused");
  const badEdit = a.t.refused.find((r) => r.op === 999_999)!.error.id;
  expect(badEdit, "the bad edit's error is the kit's").toMatch(/^MPC-E1\d\d$/);
  await typeLine(a, "after-refusals\n");
  // 6. a dropped socket: Ada reconnects (resume, prev), types meanwhile, and catches up
  const aConn = a.t.conn!;
  proc.send({ ctl: "close", conn: aConn });
  await until(() => a.h.state !== "live", "Ada's socket dropped");
  const queuedAt = new TextEncoder().encode(a.h.text).length;
  a.h.type([{ start: queuedAt, end: queuedAt, insert: "queued\n" }]);
  await until(() => a.h.state === "live" && a.h.pending === 0, "Ada back, the queued line acked");
  const end = await proc.read();
  await until(() => a.h.text === end.text && b.h.text === end.text, "every replica converged");
  const stats = await proc.stats();
  return { proc, a, b, end, stats, badEdit };
}

describe("xver: this client against a reference host on an older kit", () => {
  for (const [label, env, kit] of [
    ["kit v0.20.0 (wire 3)", "XVER_HOST_V020", "0.20.0"],
    ["this tree's kit (the control)", "XVER_HOST_MAIN", MAIN_KIT],
  ] as const) {
    it(`works end to end with ${label}`, { timeout: 120_000 }, async () => {
      const { proc, a, b, end, badEdit } = await scenario(process.env[env], kit);
      // exact counts: nothing passes by doing nothing
      expect(a.t.connects, "Ada's connects: the first and the reconnect").toBe(2);
      expect(b.t.connects, "Bob's connects").toBe(1);
      expect(a.t.welcomes.length + b.t.welcomes.length, "welcomes").toBe(3);
      expect(a.t.welcomes[1].text, "the reconnect resumed (no text)").toBeUndefined();
      expect(a.seen.acks, "Ada's acks: 20 lines, one after the refusals, the queued one").toBe(22);
      expect(b.seen.acks, "Bob's acks").toBe(20);
      expect(b.seen.remote, "Bob saw Ada's 22 changes and the agent's 5").toBe(27);
      expect(a.seen.remote, "Ada saw Bob's 20 changes and the agent's 5").toBe(25);
      expect(a.t.refused.length, "refusals: the bad edit only").toBe(1);
      expect(a.t.errors.length + b.t.errors.length, "the old host refused no frame but the deliberate one").toBe(1);
      expect(end.text.split("\n").filter((l) => /^(a|b)\d+$/.test(l)).length, "the 40 lines in the doc").toBe(40);
      expect(proc.alive, "the host still runs").toBe(true);
      console.log(`xver ${label}: kit ${kit}; connects A=${a.t.connects} B=${b.t.connects}; acks A=${a.seen.acks} B=${b.seen.acks}; remote A=${a.seen.remote} B=${b.seen.remote}; refused ${a.t.refused.length} (${badEdit}); errors ${a.t.errors.length + b.t.errors.length} (${a.t.errors.map((e) => e.id).join(",")}); version ${end.version}`);
    });
  }
});

describe("xver: a wire-2 host (kit v0.14.0)", () => {
  it("is refused cleanly when the client asks for wire 3", { timeout: 60_000 }, async () => {
    const proc = HostProc.start(process.env.XVER_HOST_V014);
    procs.push(proc);
    expect((await proc.ready).kit, "the host's kit").toBe("0.14.0");
    const a = editor(proc, "ada", "Ada", 3);
    hosts.push(a.h);
    await until(() => a.t.welcomes.length === 1, "the welcome");
    const w = a.t.welcomes[0];
    expect(w.wire, "a wire-2 welcome has no wire").toBeUndefined();
    await sleep(200);
    expect(a.seen.closed.map((e) => e.reason), "closed once: server too old").toEqual(["server_too_old"]);
    expect(a.seen.closed[0].error?.id, "the refusal's id").toBe("MPC-E118");
    expect(a.h.state, "the editor closed").toBe("closed");
    expect(a.t.connects, "no retry").toBe(1);
    expect([...a.t.sent.values()].reduce((x, y) => x + y, 0), "nothing sent after the welcome").toBe(0);
    expect(wireRefusal(w, 3)?.id, "wireRefusal(welcome, 3)").toBe("MPC-E118");
    expect(wireRefusal(w), "wireRefusal(welcome) with the default").toBeNull();
    // LiveText refuses the same way when built on that welcome with minWire 3
    const sent: ClientFrame[] = [];
    const t = { send: (f: ClientFrame) => void sent.push(f), onFrame: () => () => {} };
    const live = new LiveText({ text: "x", version: 1 }, t, { wire: w.wire, minWire: 3 });
    const closed: string[] = [];
    live.onClosed((e) => closed.push(e.reason));
    live.setCursor(0, 0);
    await sleep(0);
    expect(live.refusal?.id, "LiveText.refusal").toBe("MPC-E118");
    expect(closed, "LiveText's onClosed").toEqual(["server_too_old"]);
    expect(sent, "LiveText sent nothing").toEqual([]);
    // the rest keeps working: a wire-3 host takes the same client
    const p3 = HostProc.start(process.env.XVER_HOST_V020);
    procs.push(p3);
    const b = editor(p3, "bob", "Bob", 3);
    hosts.push(b.h);
    await until(() => b.h.state === "live", "a wire-3 host still opens with minWire 3");
    await typeLine(b, "still-live\n");
    console.log(`xver refusal: wire ${String(w.wire)}; closed ${a.seen.closed.map((e) => `${e.reason}/${e.error?.id}`).join(",")}; connects ${a.t.connects}; sent ${[...a.t.sent.values()].reduce((x, y) => x + y, 0)}`);
  });

  it("works as before with the default minWire", { timeout: 60_000 }, async () => {
    const proc = HostProc.start(process.env.XVER_HOST_V014);
    procs.push(proc);
    expect((await proc.ready).kit, "the host's kit").toBe("0.14.0");
    const a = editor(proc, "ada", "Ada");
    hosts.push(a.h);
    await until(() => a.h.state === "live", "a wire-2 host opens with the default minWire");
    a.watch();
    for (let i = 0; i < 3; i++) await typeLine(a, `old${i}\n`);
    const end = await proc.read();
    expect(a.h.text, "converged with the wire-2 host").toBe(end.text);
    expect(a.seen.acks, "acks").toBe(3);
    expect(a.t.errors.length, "no error frames").toBe(0);
    console.log(`xver wire 2, default minWire: acks ${a.seen.acks}; version ${end.version}`);
  });
});
