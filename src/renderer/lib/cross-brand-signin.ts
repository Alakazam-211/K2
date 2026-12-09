// Cross-brand sign-in (0.46.20): this app adds and signs in to a server of
// another brand (a partner's white-label server) when that server's Owner
// turned on "Let other brands' apps sign in".
//
// The server decides and says where its sign-in address is (`signIn` in
// its `/boot-status`, k2-daemon cross_brand_clients.rs); this app only
// checks that answer against what is BUILT INTO it, and never follows an
// address it can't check:
//
//   1. The server's host must be exactly `<label>.<zone>` for a zone in
//      this app's own built-in list of zones our relays serve
//      ({@link SERVED_ZONES}): one DNS label, then the whole zone, matched
//      label for label (never `x<zone>` or `<zone>.evil.example`), https,
//      no port, no path. The list is set when the app is built, never read
//      from any server's answer.
//   2. The advertised edge must be exactly `<label>.app.<zone>` for THAT
//      server's own label and zone: one server can't send this app to
//      another's sign-in address, nor to anything else.
//   3. The login goes to `https://<label>.app.<zone>/cli/auth/login` over
//      TLS; the platform checks the certificate for that exact host (no
//      exception is ever made).
//
// Nothing crosses: the `/boot-status` read carries no token, cookie or
// account (`credentials: 'omit'`), and the login carries only what the
// person typed for that server (plus `app`, this app's brand id). Sessions
// stay per server (connect-host's per-host token). The server's own
// accounts and roles decide what the login reaches; an account of our
// own service (a k2.dev / K5 Connect account) is not one of its logins.
//
// A host outside the list (LAN, a custom domain, plain http) keeps today's
// path, and so does our own `<label>.<zone>` (lib/login-url.ts).

import { BRAND_IS_OURS, OUR_ZONES, ZONE } from '@/lib/hosts'

/** What `/boot-status` says while the switch is on. */
export interface SignInAdvert {
  /** `<label>.app.<zone>`, a host only. */
  edge: string
  /** The server's brand id. */
  brand: string
  /** The server's product name, for the sign-in screen. */
  productName: string
}

/** The message when a server of another brand hasn't turned it on. */
export const CROSS_BRAND_NOT_ENABLED_MESSAGE =
  'This server hasn’t turned on sign-in from other brands’ apps; its owner can turn it on in Settings.'

/** The message when a server names a sign-in address this app can't check. */
export const CROSS_BRAND_BAD_EDGE_MESSAGE =
  'This server named a sign-in address this app can’t use, so nothing was sent. Its owner can check the server’s name and its sign-in setting.'

const LABEL = /^[a-z0-9](?:[a-z0-9-]{0,61}[a-z0-9])?$/
const RESERVED_LABELS: ReadonlySet<string> = new Set(['app', 'www'])

/** Whether `zone` is a plain DNS name of two or more labels. */
function isZone(zone: string): boolean {
  const labels = zone.split('.')
  return labels.length >= 2 && labels.every((l) => LABEL.test(l))
}

/**
 * The built-in list from its build-time text (`VITE_K2_SERVED_ZONES`: zones
 * joined by commas or spaces). Lowercased, duplicates dropped. Throws on an
 * entry that isn't a plain zone of two or more labels, so a bad build value
 * fails loudly instead of quietly widening or emptying the list.
 */
export function parseServedZones(raw: string | undefined): readonly string[] {
  const out: string[] = []
  for (const part of (raw ?? '').split(/[\s,]+/)) {
    const z = part.trim().toLowerCase().replace(/\.$/, '')
    if (!z) continue
    if (!isZone(z)) throw new Error(`VITE_K2_SERVED_ZONES: "${part}" is not a zone (like example.com)`)
    if (!out.includes(z)) out.push(z)
  }
  return out
}

/**
 * The zones whose servers this app signs in to through their own advertised
 * edge: THE one list, built into the app, never read from a server.
 *
 *   - our zones (`OUR_ZONES` from hosts.generated.ts, the daemon's
 *     `hosts::OUR_ZONES`; k5.dev alone in a brand that isn't ours, which
 *     names nothing under k2.dev), in a build of a brand that isn't ours
 *     (in ours, a server under any of our zones signs in through its
 *     zone's edge by lib/login-url.ts's rule, never this read, and K2/K5
 *     apps are one family there);
 *   - the partner zones our relays serve, from the build's private value
 *     `VITE_K2_SERVED_ZONES` (a partner's domain is never written in this
 *     public repo; the release config holds it);
 *   - never the build's own box zone (`ZONE`): its own servers keep
 *     today's path.
 */
export function servedZonesFor(ours: boolean, ownZone: string, ourZones: readonly string[], privateList: string | undefined): readonly string[] {
  const own = ownZone.toLowerCase()
  const out: string[] = []
  for (const z of [...(ours ? [] : ourZones), ...parseServedZones(privateList)]) {
    if (z === own || (ours && ourZones.includes(z)) || out.includes(z)) continue
    out.push(z)
  }
  return out
}

export const SERVED_ZONES: readonly string[] = servedZonesFor(BRAND_IS_OURS, ZONE, OUR_ZONES, import.meta.env.VITE_K2_SERVED_ZONES)

/** `<label>` and `<zone>` of `https://<label>.<zone>` (nothing more) when
 *  `zone` is exactly one of `zones`; else null. */
export function servedHostParts(
  hostBaseUrl: string,
  zones: readonly string[] = SERVED_ZONES,
): { label: string; zone: string } | null {
  const m = /^https:\/\/([^/:?#@\s]+)$/i.exec(hostBaseUrl.trim().replace(/\/+$/, ''))
  if (!m) return null
  const host = m[1].toLowerCase().replace(/\.$/, '')
  const dot = host.indexOf('.')
  if (dot <= 0) return null
  const label = host.slice(0, dot)
  const zone = host.slice(dot + 1)
  if (!LABEL.test(label) || RESERVED_LABELS.has(label)) return null
  if (!zones.includes(zone)) return null
  return { label, zone }
}

/** The longest server-supplied product name shown, in characters. */
export const PRODUCT_NAME_MAX = 40

/**
 * A server-supplied name made safe to show: control characters and the
 * direction marks, embeddings, overrides and isolates (which can make
 * "Globex" read as another name) removed, runs of space folded, trimmed,
 * and cut to {@link PRODUCT_NAME_MAX} characters (with an ellipsis).
 */
export function cleanProductName(raw: string): string {
  const stripped = raw
    // Whitespace (tabs and new lines too) becomes one space first, so the
    // control strip below doesn't glue words together.
    .replace(/\s+/g, ' ')
    // C0/C1 controls, and the bidi marks: LRM, RLM, ALM, LRE…RLO, LRI…PDI.
    // eslint-disable-next-line no-control-regex
    .replace(/[\u0000-\u001f\u007f-\u009f\u200e\u200f\u061c\u202a-\u202e\u2066-\u2069]/g, '')
    .replace(/ {2,}/g, ' ')
    .trim()
  const chars = Array.from(stripped)
  return chars.length > PRODUCT_NAME_MAX ? `${chars.slice(0, PRODUCT_NAME_MAX - 1).join('').trimEnd()}\u2026` : stripped
}

/** The `signIn` block of a `/boot-status` body, when it is well formed.
 *  The product name is cleaned ({@link cleanProductName}); one that is
 *  empty once cleaned shows as the brand id. */
export function readSignInAdvert(body: unknown): SignInAdvert | null {
  if (!body || typeof body !== 'object') return null
  const s = (body as { signIn?: unknown }).signIn
  if (!s || typeof s !== 'object') return null
  const { edge, brand, productName } = s as Record<string, unknown>
  if (typeof edge !== 'string' || typeof brand !== 'string' || typeof productName !== 'string') return null
  const cleanBrand = cleanProductName(brand)
  return { edge, brand: cleanBrand, productName: cleanProductName(productName) || cleanBrand }
}

/** Where a login goes for a host of another brand, or why it goes nowhere. */
export type CrossBrandPlan =
  /** Not a host in the built-in list: today's path. */
  | { kind: 'not-served' }
  /** Send the login to `url` (the server's own sign-in edge). */
  | { kind: 'edge'; url: string; brand: string; productName: string }
  /** Nothing is sent; `reason` says why. */
  | { kind: 'refused'; reason: string }

/** The plan for `hostBaseUrl` given what its `/boot-status` said. Pure. */
export function planCrossBrandLogin(
  hostBaseUrl: string,
  advert: SignInAdvert | null,
  zones: readonly string[] = SERVED_ZONES,
): CrossBrandPlan {
  const parts = servedHostParts(hostBaseUrl, zones)
  if (!parts) return { kind: 'not-served' }
  if (!advert) return { kind: 'refused', reason: CROSS_BRAND_NOT_ENABLED_MESSAGE }
  const want = `${parts.label}.app.${parts.zone}`
  if (advert.edge.trim().toLowerCase() !== want) return { kind: 'refused', reason: CROSS_BRAND_BAD_EDGE_MESSAGE }
  return { kind: 'edge', url: `https://${want}/cli/auth/login`, brand: advert.brand, productName: advert.productName }
}

/** `GET <host>/boot-status` with no credentials of any kind; its `signIn`,
 *  or null when it has none. Throws when the server can't be read. */
export async function fetchSignInAdvert(
  hostBaseUrl: string,
  timeoutMs = 8000,
  fetchImpl: typeof fetch = fetch,
): Promise<SignInAdvert | null> {
  const base = hostBaseUrl.trim().replace(/\/+$/, '')
  const res = await fetchImpl(`${base}/boot-status`, {
    method: 'GET',
    credentials: 'omit',
    cache: 'no-store',
    // A redirect is never followed: the read goes to the host asked, only.
    redirect: 'error',
    signal: AbortSignal.timeout(timeoutMs),
  })
  if (!res.ok) throw new Error(`boot-status ${res.status}`)
  return readSignInAdvert(await res.json())
}

/** The plan for a host, reading its `/boot-status` only when the host is
 *  in the built-in list. `unreachable` when that read failed. */
export async function resolveCrossBrandLogin(
  hostBaseUrl: string,
  opts: { timeoutMs?: number; fetchImpl?: typeof fetch; zones?: readonly string[] } = {},
): Promise<CrossBrandPlan | { kind: 'unreachable' }> {
  const zones = opts.zones ?? SERVED_ZONES
  if (!servedHostParts(hostBaseUrl, zones)) return { kind: 'not-served' }
  let advert: SignInAdvert | null
  try {
    advert = await fetchSignInAdvert(hostBaseUrl, opts.timeoutMs, opts.fetchImpl)
  } catch {
    return { kind: 'unreachable' }
  }
  return planCrossBrandLogin(hostBaseUrl, advert, zones)
}

/** The sign-in screen's line for a server of another brand:
 *  `Signing in to <host> (<product>)`, so nobody types one brand's
 *  password into another's form without seeing it. */
export function signingInLine(hostname: string, productName: string): string {
  return `Signing in to ${hostname} (${cleanProductName(productName)})`
}
