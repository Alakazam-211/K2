// The edit a person typed, sent and never heard the end of, when the editor has to start again
// from the whole text. `LiveText` then gives every pending change back as "not applied", this one
// too, though it may well be in the text: the person is told so, or they would put it in twice.
//
// Two roads lead there, both most often after the daemon crashed:
//   - the tab reconnects and the welcome carries the text instead of the changes since;
//   - the first edit after the crash lands, its answer names a version far past the one the
//     client expects, and the host has no changes to fill that gap with (`MPC-E112`).
//
// An edit typed behind it was never sent, and one the host refused isn't in the text: neither
// gets a warning. Nothing is ever dropped or inserted here; the person decides.

import type { ClientFrame, MarkPlacement, Rejection, ServerFrame } from "@k2/mpc-client";
import { byteToIndex } from "@k2/mpc-client";

/** The shortest text looked for around its place: a shorter one stands nearly everywhere. */
const LEAST = 4;
/** How far from its place, in characters: others may have typed a little before it. */
const NEAR = 20;

/** What the person is told about an edit given back. */
export interface Says {
  words: string;
  /** It looks as if the text has it: Dismiss comes first. */
  present: boolean;
}

export class HandedBack {
  /** The edit that is out (`LiveText` has at most one): its op, and whether the host said it
   * applied it. */
  private out: { op: number; applied: boolean } | null = null;
  private readonly ids = new Map<number, { applied: boolean }>();

  sent(f: ClientFrame): void {
    if (f.type === "edit") this.out = { op: f.op, applied: false };
  }

  /** Before `LiveText` reads the frame. */
  heard(f: ServerFrame): void {
    if (!this.out || !("op" in f) || f.op !== this.out.op) return;
    if (f.type === "ack") this.out.applied = true;
    if (f.type === "refused") this.out = null;
  }

  /** `LiveText` took the edit that is out as applied, from its answer or a `since` reply. */
  settled(): void {
    this.out = null;
  }

  /** `LiveText` just gave `rej` back; `cant-place` is its word for "I started again". The edit
   * that is out comes before those that wait behind it. Answers whether it may be in the text. */
  givenBack(rej: Rejection, placement: MarkPlacement | undefined): boolean {
    const out = this.out;
    // the `since` reply doesn't list it (`MPC-E000`): known, and `LiveText` watches it itself
    const known = rej.error?.id === "MPC-E000";
    if (out && !known && placement === "cant-place") this.ids.set(rej.id, { applied: out.applied });
    if (known || placement === "cant-place") this.out = null;
    return this.ids.has(rej.id);
  }

  /** What to tell the person about `rej` in `text`; `null` for one not given back that way. */
  says(rej: Rejection | undefined, text: string, words: { mayHaveApplied: string; looksPresent: string }): Says | null {
    const back = rej && this.ids.get(rej.id);
    if (!back) return null;
    const present = back.applied || standsNear(rej, text);
    return { words: present ? words.looksPresent : words.mayHaveApplied, present };
  }
}

/** Whether what `rej` typed stands at its place in `text`, or directly around it. */
function standsNear(rej: Rejection, text: string): boolean {
  if (rej.hunks.length !== 1 || rej.text.trim().length < LEAST) return false;
  const at = byteToIndex(text, Math.min(rej.hunks[0].start, new TextEncoder().encode(text).length));
  return text.slice(Math.max(0, at - NEAR), at + rej.text.length + NEAR).includes(rej.text);
}
