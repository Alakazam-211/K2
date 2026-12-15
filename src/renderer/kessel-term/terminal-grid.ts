// The grid wire types and the pure grid helpers for TerminalPane.tsx.
//
// The types mirror crates/k2-term-grid/src/grid_snapshot.rs, which
// k2-core re-exports as terminal::grid_snapshot. The helpers read or
// merge grid state and hold no component state, so they live here,
// outside the component file.

import type { K1QueuedFrame } from './k1FramePipeline'

// ── Wire types (mirror k2-core/src/terminal/grid_snapshot.rs) ───

interface CellRun {
  text: string
  fg: number | null
  bg: number | null
  bold: boolean
  italic: boolean
  underline: boolean
  inverse: boolean
  dim: boolean
  strikeout: boolean
  /** Present (true) on a row's LAST run when the row soft-wraps into
   *  the next one. Daemons that predate the field never send it —
   *  the copy handler then treats every row as unwrapped, which
   *  matches the old behavior. */
  wrapped?: boolean
  /** Terminal-column span, present only when it differs from the
   *  run's char count (double-width CJK/emoji, zero-width combining
   *  chars). Drives (a) an explicit rendered width so grid alignment
   *  doesn't depend on the webfont's CJK advance and (b) pixel-col ↔
   *  text-offset mapping (runCols.ts). Absent ⇒ one column per char
   *  — daemons that predate the field behave exactly as before. */
  cols?: number
}

interface CursorSnapshot {
  row: number
  col: number
  visible: boolean
}

interface TermGridSnapshot {
  paneId: string
  cols: number
  rows: number
  grid: CellRun[][]
  scrollback: CellRun[][]
  cursor: CursorSnapshot
  version: number
  displayOffset: number
  /** True when the child app has any mouse-reporting mode active
   *  (?1000h / ?1002h / ?1003h). When set, the wheel handler must
   *  forward wheel ticks to the PTY as encoded mouse events instead
   *  of doing local-viewport scroll (TUIs on the alt screen have no
   *  scrollback to move). Only present on full snapshots — deltas
   *  carry it forward from the previous snapshot. */
  mouseReport?: boolean
  /** True when the child requested SGR extended mouse encoding
   *  (?1006h) → emit `\x1b[<…M` rather than legacy X10 `\x1b[M`. */
  sgrMouse?: boolean
  /** True when the child is on the alternate screen (?1049h / ?47h). */
  altScreen?: boolean
}

interface DamagedRow {
  row: number
  runs: CellRun[]
}

interface TermGridDelta {
  paneId: string
  cols: number
  rows: number
  damagedRows: DamagedRow[]
  scrollbackAppended: CellRun[][]
  cursor: CursorSnapshot
  version: number
  displayOffset: number
}

/** One snapshot/delta WS message queued for the next animation-frame
 *  flush. Applying frames per-rAF instead of per-message coalesces a
 *  burst (e.g. `cat` of a big file → hundreds of deltas) into one
 *  React render per display refresh. Legacy v1 had the same batching
 *  (`scheduleRender`); v2 dropped it and re-rendered per message.
 *
 *  k1 binary frames enqueue the raw ArrayBuffer (`K1QueuedFrame`);
 *  decode runs on apply so `ws.onmessage` does not walk scrollback
 *  on the compose-input turn. JSON frames still carry a decoded payload. */
type PendingFrame =
  | { kind: 'snapshot'; payload: TermGridSnapshot }
  | { kind: 'delta'; payload: TermGridDelta }
  | K1QueuedFrame

type OutboundMsg =
  | { event: 'snapshot'; payload: TermGridSnapshot }
  | { event: 'delta'; payload: TermGridDelta }
  | { event: 'child_exit'; payload: { exit_code: number | null } }
  | { event: 'title'; payload: { title: string } }
  | { event: 'bell'; payload: null }
  // OSC 52 clipboard STORE from the child app, base64-decoded and
  // size-capped daemon-side. Broadcast to every viewer; each pane
  // applies it locally only while it is the active viewer.
  | { event: 'clipboard'; payload: { text: string } }
  | { event: 'error'; payload: { message: string } }
  // 0.37.4 Phase B — daemon-owned label events.
  | { event: 'label_initial'; payload: { label: string } }
  | { event: 'label_changed'; payload: { label: string } }
  // S7a pin-to-size — daemon-owned pin state. `pin_initial` arrives
  // once after label_initial, ONLY when the session is pinned;
  // `pin_changed` fires mid-session (cleared:true = unpinned,
  // cols/rows omitted).
  | { event: 'pin_initial'; payload: { cols: number; rows: number; set_by: string | null } }
  | { event: 'pin_changed'; payload: { cols?: number; rows?: number; cleared: boolean } }
  // S5 viewer/claimer — mode ACK (connect-time + per set_mode) and the
  // one-time "your input was dropped" hint for non-claimer connections.
  | { event: 'mode'; payload: { mode: 'viewer' | 'claimer'; capable: boolean } }
  | { event: 'input_denied'; payload: { reason: string } }
  // R1 viewer refresh answers (only ever sent after this pane's own
  // `{"action":"resync"}`): the refresh comes in about `retry_after_ms`
  // (byte budget spent, socket healthy), or it can't be sent in place.
  | { event: 'resync_deferred'; payload: { retry_after_ms: number } }
  | { event: 'resync_refused'; payload: { reason: string } }

// ── Helpers ───────────────────────────────────────────────────────
// (hexToCss / runStyle / renderRowRuns / TerminalRow moved to
// rowRender.tsx — the column-anchored row renderer — so the row
// contract is unit-testable without the pane's I/O mocks.)

/** Join all run text in a row into a single plain string. Used
 *  for link detection (which operates on raw text). */
function rowToText(row: CellRun[]): string {
  let out = ''
  for (const run of row) out += run.text
  return out
}

/** Nearest enclosing rendered-row element for a DOM node inside the
 *  grid, or null when the node isn't inside a row (e.g. the
 *  selection boundary sits on the pane container). */
function rowDivFor(node: Node | null): HTMLElement | null {
  if (!node) return null
  const el =
    node.nodeType === Node.ELEMENT_NODE
      ? (node as Element)
      : node.parentElement
  return (el?.closest('[data-abs-row]') as HTMLElement | null) ?? null
}

/** Text-column offset of a DOM boundary (node, offset) measured from
 *  the start of a row div. Range.toString() walks the row's text
 *  nodes for us, so this stays correct however the runs are split. */
function colWithin(rowDiv: Element, node: Node, offset: number): number {
  const r = document.createRange()
  r.selectNodeContents(rowDiv)
  try {
    r.setEnd(node, offset)
  } catch {
    return 0
  }
  return r.toString().length
}

/** Whether a snapshot's visible grid contains any non-blank cell.
 *  Used by the [v2-perf] instrumentation to detect when the child
 *  process actually paints something (e.g. shell prompt). Empty
 *  initial snapshots are expected on cold spawn — the daemon's Term
 *  has no content until the child writes its first bytes. */
function isGridEmpty(snap: TermGridSnapshot): boolean {
  for (const row of snap.grid) {
    for (const run of row) {
      if (run.text && run.text.trim().length > 0) return false
    }
  }
  return true
}

/** Merge a delta into a prior snapshot. Pure. Returns `prev`
 *  unchanged if no prior snapshot exists yet (delta arrived
 *  before the initial snapshot — shouldn't happen per protocol,
 *  but guard anyway). */
function mergeDelta(
  prev: TermGridSnapshot | null,
  delta: TermGridDelta,
): TermGridSnapshot | null {
  if (!prev) return prev
  const nextGrid: CellRun[][] = prev.grid.slice()
  while (nextGrid.length < delta.rows) nextGrid.push([])
  if (nextGrid.length > delta.rows) nextGrid.length = delta.rows
  for (const dr of delta.damagedRows) {
    if (dr.row < 0 || dr.row >= delta.rows) continue
    nextGrid[dr.row] = dr.runs
  }
  const nextScrollback =
    delta.scrollbackAppended.length > 0
      ? prev.scrollback.concat(delta.scrollbackAppended)
      : prev.scrollback
  return {
    paneId: prev.paneId,
    cols: delta.cols,
    rows: delta.rows,
    grid: nextGrid,
    scrollback: nextScrollback,
    cursor: delta.cursor,
    version: delta.version,
    displayOffset: delta.displayOffset,
    // Mouse-mode bits are sticky state the daemon only re-sends on
    // full snapshots; carry the last-known values forward so the
    // wheel handler keeps routing correctly across delta ticks.
    mouseReport: prev.mouseReport,
    sgrMouse: prev.sgrMouse,
    altScreen: prev.altScreen,
  }
}

export type {
  CellRun,
  CursorSnapshot,
  DamagedRow,
  OutboundMsg,
  PendingFrame,
  TermGridDelta,
  TermGridSnapshot,
}
export { colWithin, isGridEmpty, mergeDelta, rowDivFor, rowToText }
