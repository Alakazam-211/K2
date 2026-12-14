// The live editor's public API (moved out of ./mount.ts, which re-exports it): the option,
// handle, event, strings and result types, the default strings, the error codes and the error.

import type { Extension } from "@codemirror/state";
import type { EditorView } from "@codemirror/view";
import type { FrameScheduler, Hunk, Rejection } from "@k2/mpc-client";
import type {
  CloseEvent,
  CloseReason,
  ErrorReport,
  Handle,
  LiveTransport,
  Rights,
  RosterEntry,
} from "@k2/mpc-client";
import { CLOSED_WORDS, ROLLED_BACK_NOTE } from "./close-words";
import type { ClaimEvent, RemovedTextNote } from "./notes";

export type ConnectionState = "connecting" | "live" | "reconnecting" | "closed";
export type LabelMode = "always" | "active" | "hover";

export interface EditorStrings {
  connecting: string;
  reconnecting: string;
  retryNow: string;
  readOnly: string;
  closed: Record<CloseReason, string>;
  notApplied: string;
  reapply: string;
  dismiss: string;
  you: string;
  /** The name on this person's own caret in another tab or on another device. */
  youElsewhere: string;
  /** The same, when the host labelled that connection (`{label}`). */
  youOn: string;
  roster: string;
  rejections: string;
  offline: string;
  /** On a rejection whose reply was lost: it may have landed after all. */
  mayHaveApplied: string;
  /** The same, when the host said it applied it, or the text stands at its place. */
  looksPresent: string;
  /** After Re-apply found the change already in the text (nothing re-applied). */
  alreadyPresent: string;
  /** A change whose reply was lost went through after all. */
  landed: string;
  /** A change the person re-applied had also gone through: it may be in twice. */
  duplicateRisk: string;
  /** After Re-apply couldn't tell (nothing re-applied). */
  cantTell: string;
  /** After a `rolled_back` close (grouped saves): the doc went back to what was on disk. */
  rolledBack: string;
  /** After Re-apply refused a change that met someone else's change since (nothing re-applied). */
  conflictReapply: string;
  /** After Re-apply couldn't work out where a change goes now (nothing re-applied). */
  cantPlace: string;
  /** The single-hunk action that inserts the typed text where the change was (after a preview). */
  insertHere: string;
  /** Confirm the insertion being previewed. */
  insertConfirm: string;
  /** Cancel the insertion being previewed. */
  insertCancel: string;
  /** While previewing: where the text will go (`{line}` is the 1-based line). */
  insertPreview: string;
  /** Added to the preview's note when the rejected edit also removed text (a replacement or a
   * deletion): Insert only puts the typed text back. */
  insertRemovedText: string;
  /** "Insert my text here" on a change with more than one hunk (nothing inserted). */
  insertMultiHunk: string;
  /** Copy the rejected text. */
  copy: string;
  /** After a copy. */
  copied: string;
  /** When the clipboard refused: the text is selected for the person to copy. */
  copyFailed: string;
  /** @deprecated v0.9.8.2's single-hunk guards; no longer shown. */
  multiHunk: string;
  /** @deprecated v0.9.8.2's single-hunk guards; no longer shown. */
  notInsertion: string;
  /** @deprecated v0.9.8.2's single-hunk guards; no longer shown. */
  reloaded: string;
  /** @deprecated v0.9.8.2's single-hunk guards; no longer shown. */
  tie: string;
  /** @deprecated v0.9.8.2's single-hunk guards; no longer shown. */
  deletedAround: string;
}

export const DEFAULT_STRINGS: EditorStrings = {
  connecting: "Connecting…",
  reconnecting: "Reconnecting…",
  retryNow: "Retry now",
  readOnly: "Read-only",
  closed: CLOSED_WORDS,
  rolledBack: ROLLED_BACK_NOTE,
  notApplied: "Not applied:",
  reapply: "Re-apply",
  dismiss: "Dismiss",
  you: "(you)",
  youElsewhere: "You · other tab",
  youOn: "You · {label}",
  roster: "People in this document",
  rejections: "Changes that weren't applied",
  offline: "Not connected: nothing was sent.",
  mayHaveApplied: "This change may already be in the document.",
  looksPresent: "It looks as if this is already in the document.",
  alreadyPresent: "This change is already in the document: nothing was re-applied.",
  landed: "A change that seemed lost went through after all.",
  duplicateRisk: "A change you re-applied had also gone through: it may now be in the document twice. Check it.",
  cantTell: "Can't tell whether this change is already in the document: nothing was re-applied. Check it, then type what's missing.",
  conflictReapply: "Someone else changed this text since: nothing was re-applied. Check it, then type what's missing.",
  cantPlace: "Can't tell where this change goes now (the document reloaded, or a lot changed since): nothing was re-applied. Check it, then type what's missing.",
  insertHere: "Insert my text here…",
  insertConfirm: "Insert",
  insertCancel: "Cancel",
  insertPreview: "Your text will go in at line {line}, shown in the editor. Insert it, or Cancel.",
  insertRemovedText: "Your edit also removed text; that part isn't redone here.",
  insertMultiHunk: "This change touched more than one place: copy its text and retype it where you want it.",
  copy: "Copy",
  copied: "Copied.",
  copyFailed: "Couldn't copy: the text is selected, copy it with your keyboard.",
  multiHunk: "This change touched more than one place: nothing was re-applied. Check it, then type what's missing.",
  notInsertion: "This change deleted or replaced text: nothing was re-applied. Check it, then type what's missing.",
  reloaded: "The document reloaded since this change: nothing was re-applied. Check it, then type what's missing.",
  tie: "Something else was typed at the same place since: nothing was re-applied. Check it, then type what's missing.",
  deletedAround: "The text around this change was deleted or replaced since: nothing was re-applied. Check it, then type what's missing.",
};

/** What the banner shows (for `render.banner`). */
export interface BannerInfo {
  state: ConnectionState;
  rights: Rights;
  /** Set once closed. */
  close: CloseEvent | null;
  /** The default text for this state. */
  text: string;
  /** Try to reconnect now (while reconnecting). */
  retry(): void;
}

/**
 * A rejected change (`LiveText`'s `Rejection`), plus `mayHaveApplied`: its reply was lost
 * with a connection (`MPC-E000`), so it may have landed after all; Re-apply checks first. Also
 * the edit that was out when the editor had to start again from the whole text
 * (`handed-back.ts`): nothing can check that one, so the row and the insert preview say it.
 */
export type EditorRejection = Rejection & { mayHaveApplied: boolean };

/**
 * What `reapply` did:
 * - `applied`: the change went back in where the server would put it, as a new edit (its own undo
 *   step);
 * - `already-present`: it is in the text already (a `mayHaveApplied` change that landed, or a
 *   change with nothing left to apply, such as a deletion someone else made); nothing applied,
 *   the rejection dismissed;
 * - `unknown`: Re-apply can't put it back where the server would: nothing applied, the
 *   rejection kept, a note asks the person to check and retype (`reason` says why);
 * - `unavailable`: not now (no such rejection, read-only, or an IME composition under way).
 */
export type ReapplyResult = {
  status: "applied" | "already-present" | "unknown" | "unavailable";
  /**
   * Why `unknown`:
   * - `cant-tell`: (a `mayHaveApplied` change) the record can't tell whether it landed (its
   *   version left the history, or an undo was unanswered on the lost connection);
   * - `conflict`: the change met someone else's change since (the server refused it, or would);
   * - `cant-place`: the editor can't work out where the server would put it now (it reloaded
   *   since, or more changed since than its history keeps).
   *
   * `multi-hunk`, `not-insertion`, `reloaded`, `tie` and `deleted-around` were v0.9.8.2's
   * single-hunk guards; Re-apply places every change by the server's rule now and never returns
   * them (kept in the type for one release).
   */
  reason?: "cant-tell" | "conflict" | "cant-place" | "multi-hunk" | "not-insertion" | "reloaded" | "tie" | "deleted-around";
};

/**
 * What "Insert my text here" did (`insertHere`, `confirmInsert`):
 * - `previewing`: the typed text is shown in the editor where it would go (`line`); nothing is
 *   inserted until `confirmInsert` (or `cancelInsert`);
 * - `applied`: inserted there, as a new edit (its own undo step), the rejection dismissed;
 * - `already-present`: (a `mayHaveApplied` change) it landed after all; nothing inserted;
 * - `unknown`: `cant-tell` (it may have landed: the record can't tell) or `multi-hunk` (only a
 *   single-hunk change has one place to insert at); nothing inserted;
 * - `unavailable`: not now (read-only, no such rejection or no text, a composition, nothing
 *   previewed).
 */
export type InsertResult = {
  status: "previewing" | "applied" | "already-present" | "unknown" | "unavailable";
  reason?: "cant-tell" | "multi-hunk";
  /** While `previewing`: the line (1-based) the text would go in at. */
  line?: number;
};

export interface RejectionActions {
  reapply(): ReapplyResult;
  dismiss(): void;
  reveal(): void;
  /** Preview inserting the typed text where the change was (single-hunk changes). */
  insertHere(): InsertResult;
  /** Insert the previewed text. */
  confirmInsert(): InsertResult;
  cancelInsert(): void;
  /** Copy the rejected text to the clipboard (or select it, when the clipboard refuses). */
  copy(): Promise<boolean>;
}

export interface LiveEditorOptions {
  transport: LiveTransport;
  /** The text root (default `source`). */
  root?: string;
  /** `markdown` (default): Markdown highlighting and list keys. `plain`: neither. */
  mode?: "markdown" | "plain";
  /** More CodeMirror extensions from the host (they share its CodeMirror). */
  extensions?: Extension;
  /** Never edit, whatever the rights. */
  readOnly?: boolean;
  /** When remote carets show their names (default `active`: for a while after they move). */
  labels?: LabelMode;
  /** Retry after a drop (default 1–15 s, jittered); `false`: a drop closes the editor. */
  reconnect?: { minMs: number; maxMs: number } | false;
  strings?: Partial<Omit<EditorStrings, "closed">> & { closed?: Partial<Record<CloseReason, string>> };
  render?: {
    /** One rejection's row content; `false` hides the list (the host shows `rejected`). */
    rejection?: ((r: EditorRejection, actions: RejectionActions) => HTMLElement) | false;
    /** The banner's content (`null`: no banner now); `false`: never a banner. */
    banner?: ((b: BannerInfo) => HTMLElement | null) | false;
    /** The roster strip; `false`: none (the host draws its own from `roster`). */
    roster?: ((entries: readonly RosterEntry[], click: (handle: Handle) => void) => HTMLElement) | false;
  };
  /** Timers and randomness (tests drive them); also the replica's clock (caret re-sends, when
   * a remote caret was last active). */
  timers?: Timers;
  /** When other people's carets and the rejected changes redraw after they change
   * (`LiveOptions.schedule`): default at most once an animation frame. Tests drive it. */
  schedule?: FrameScheduler;
  /** How long a snapshot request may take before a fresh connect replaces it (default 10 s). */
  snapshotTimeoutMs?: number;
}

export interface Timers {
  set(f: () => void, ms: number): unknown;
  clear(h: unknown): void;
  random(): number;
  now(): number;
}

export interface LiveEditorEvents {
  state: ConnectionState;
  roster: readonly RosterEntry[];
  rights: Rights;
  change: { hunks: Hunk[]; by: Handle | null; local: boolean };
  pending: number;
  ack: { ops: number[]; version: number };
  rejected: EditorRejection;
  /** A rejection the server refused as a write conflict (`MPC-E111`); `details.conflicts`. */
  conflict: { rejection: EditorRejection; error: ErrorReport };
  note: RemovedTextNote;
  /** A change whose reply was lost (`mayHaveApplied`) landed after all: it left `rejected`. */
  landed: { rejection: EditorRejection; version: number };
  /** A change the person re-applied had also landed (only on a host that breaks WIRE.md's
   * reconnect rule): its text may be in the document twice. */
  duplicateRisk: { rejection: EditorRejection; landed: number; reapplied: number };
  claim: ClaimEvent;
  /** The editor started again from a snapshot (its pending changes went to `rejected`). */
  reload: { reason: string; error: ErrorReport | null };
  closed: CloseEvent;
  error: ErrorReport;
  participantClick: { handle: Handle; entry: RosterEntry | null };
}

export interface LiveEditorHandle {
  readonly view: EditorView;
  readonly text: string;
  readonly version: number;
  readonly state: ConnectionState;
  readonly rights: Rights;
  readonly roster: readonly RosterEntry[];
  readonly rejected: readonly EditorRejection[];
  /** Local changes not yet acknowledged. */
  readonly pending: number;
  on<K extends keyof LiveEditorEvents>(event: K, cb: (v: LiveEditorEvents[K]) => void): () => void;
  undo(): void;
  redo(): void;
  /** Re-insert a rejection's text where it was, as a new edit. False when it can't now. */
  reapply(id: number): ReapplyResult;
  dismiss(id: number): void;
  /**
   * "Insert my text here", the person's own choice for a single-hunk rejection: shows its typed
   * text in the editor where it would go (`previewing`, with the line); nothing is inserted until
   * `confirmInsert()`. Unlike Re-apply it doesn't follow the server's rule: it inserts the typed
   * text at the change's place as the editor tracked it, and never deletes.
   */
  insertHere(id: number): InsertResult;
  /** Insert the text being previewed, as a new edit (its own undo step). */
  confirmInsert(): InsertResult;
  /** Stop previewing; nothing inserted. */
  cancelInsert(): void;
  /** Copy a rejection's text to the clipboard; when the clipboard refuses, select it. */
  copyRejected(id: number): Promise<boolean>;
  /** Scroll to lines `first..last` (1-based) and mark them for a moment. */
  reveal(lines: { first: number; last: number }): void;
  /** Keep a participant's caret in view (`null` stops). */
  follow(handle: Handle | null): void;
  /** The person can (or can't) see the editor: tells the host; showing it again resyncs. */
  setVisible(visible: boolean): void;
  /** Reconnect now instead of waiting for the backoff (or resync when live). */
  reconnectNow(): void;
  destroy(): void;
}

/** The error code for a host CodeMirror history (the server owns undo). */
export const HISTORY_ERROR = "MPC-EDITOR-HISTORY";
/** A transport reported a close whose `retry` disagrees with the close table (WIRE.md,
 * Closing): the editor goes by the table and reports it once per reason. */
export const CLOSE_RETRY_ERROR = "MPC-EDITOR-CLOSE-RETRY";

/** Thrown by `mountLiveEditor` when the host's set-up can't work (`code` is stable). */
export class LiveEditorError extends Error {
  constructor(
    readonly code: string,
    message: string,
  ) {
    super(message);
    this.name = "LiveEditorError";
  }
}
