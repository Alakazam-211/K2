/**
 * The control-host fallback for the Connect calls the app makes itself
 * (the daemon's `k2_core::control_hosts`).
 *
 * Switch off (the default): one URL on connect.k2.dev, as before. On: the
 * same path on connect.k5.dev after it. This module only builds the list;
 * the file that calls Connect owns the fetch and tries the next URL only
 * when a fetch rejects (see compute-account.ts `fetchInOrder`).
 */

import { CONNECT_BASE, CONNECT_FALLBACKS } from './hosts'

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

/** `path` on Connect's control plane, then (switch on) on each twin. */
export function connectUrls(path: string, switchOn: boolean): string[] {
  const bases = switchOn ? [CONNECT_BASE, ...CONNECT_FALLBACKS] : [CONNECT_BASE]
  return bases.map((b) => `${b}${path}`)
}
