/**
 * The control-host fallback for the Connect calls the app makes itself
 * (the daemon's `k2_core::control_hosts`).
 *
 * The brand's Connect first (connect.k2.dev in brand k2, connect.k5.dev in
 * brand k5), then its twin under our other zone: a k5.dev twin only with
 * the switch on; a k2.dev twin (brand k5's way back) with no switch until
 * k2.dev's trust ends, and never after. This module only builds the list;
 * the file that calls Connect owns the fetch and tries the next URL only
 * when a fetch rejects (see compute-account.ts `fetchInOrder`, which never
 * follows a redirect).
 */

import { CONNECT_BASE, CONNECT_FALLBACKS, K2_DEV_TRUST_ENDS_MS, namesK2Dev } from './hosts'

let fallbackOn = false

/** Record the focused server's `controlHostFallback` setting (the settings
 *  store calls this whenever its copy changes). */
export function setControlHostFallback(on: boolean): void {
  fallbackOn = on
}

/** The control-host fallback switch, as the settings store last saw it. */
export function controlHostFallbackOn(): boolean {
  return fallbackOn
}

/** `path` on Connect's control plane, then on each twin the rule above
 *  allows at `nowMs`. */
export function connectUrls(path: string, switchOn: boolean, nowMs: number = Date.now()): string[] {
  // A clock that can't be read as a time since the epoch (negative, not a
  // number) is past every cutoff: k2.dev is never trusted on it (the Rust
  // side's hosts::unix_now).
  const clockOk = Number.isFinite(nowMs) && nowMs >= 0
  const twins = CONNECT_FALLBACKS.filter((t) => (namesK2Dev(t) ? clockOk && nowMs < K2_DEV_TRUST_ENDS_MS : switchOn))
  return [CONNECT_BASE, ...twins].map((b) => `${b}${path}`)
}
