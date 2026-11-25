/**
 * The control-host fallback for the Connect calls the app makes itself
 * (the daemon's `k2_core::control_hosts`).
 *
 * Switch off (the default): one URL on connect.k2.dev, as before. On: the
 * same path on connect.k5.dev after it. The next URL is fetched only when
 * a fetch rejects: the browser's network failure (the name, the connect,
 * TLS). Any HTTP answer, a 4xx or 5xx too, is the answer. A CORS refusal
 * also rejects and so also moves on; the twin serves the same answer.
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

/** `fetch` each URL in turn until one answers; that answer is returned,
 *  whatever its status. The last URL's rejection is thrown as it is. */
export async function fetchInOrder(urls: readonly string[], init: RequestInit): Promise<Response> {
  if (urls.length === 0) throw new Error('fetchInOrder: no URL to fetch')
  for (let i = 0; i < urls.length - 1; i++) {
    try {
      return await fetch(urls[i], init)
    } catch {
      // Didn't connect: the next URL.
    }
  }
  return fetch(urls[urls.length - 1], init)
}
