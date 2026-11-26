import { describe, expect, it } from "vitest";
import type { Hunk } from "../src/hunk";
import { LiveText, type Rejection } from "../src/live";
import { ERR, type ErrorReport, type ClientFrame, type ServerFrame, type Transport } from "../src/wire";

/** A transport the test drives by hand. */
function wire() {
  const sent: ClientFrame[] = [];
  const ls = new Set<(f: ServerFrame) => void>();
  const t: Transport = {
    send: (f) => sent.push(f),
    onFrame: (cb) => {
      ls.add(cb);
      return () => ls.delete(cb);
    },
  };
  const deliver = (f: ServerFrame) => ls.forEach((l) => l(f));
  return { t, sent, deliver };
}

const h = (start: number, end: number, insert = ""): Hunk => ({ start, end, insert });

describe("the file type's live size limit (MPC-E910)", () => {
  it("a refused edit comes back through onRejected with the typed text and the cap's id, never as a lost reply or an error", () => {
    const w = wire();
    const l = new LiveText({ text: "abc", version: 1 }, w.t);
    const rej: Rejection[] = [];
    const errors: ErrorReport[] = [];
    l.onRejected((r) => rej.push(r));
    l.onError((e) => errors.push(e));
    l.applyLocal([h(3, 3, "typed")]);
    expect(w.sent).toEqual([{ type: "edit", op: 1, root: "source", base: 1, hunks: [h(3, 3, "typed")] }]);
    w.deliver({
      type: "refused",
      op: 1,
      error: {
        id: "MPC-E910",
        message: "this doc's file would be 65 bytes, past the 64 bytes this file type can be to edit it live",
        details: { limit: 64, would_be: 65 },
      },
    });
    // the id a host matches, typed
    expect(ERR.LIVE_FILE_CAP).toBe("MPC-E910");
    expect(rej).toHaveLength(1);
    expect(rej[0].error?.id).toBe(ERR.LIVE_FILE_CAP);
    expect(rej[0].error?.id).not.toBe(ERR.NOT_APPLIED);
    expect(rej[0].asOf).toBeUndefined();
    // what the person typed is handed back, and the client's state keeps it
    expect(rej[0].text).toBe("typed");
    expect(rej[0].hunks).toEqual([h(3, 3, "typed")]);
    expect(l.rejected.map((r) => r.text)).toEqual(["typed"]);
    // never an error, and nothing left in flight
    expect(errors).toEqual([]);
    expect(l.pending).toBe(0);
  });
});
