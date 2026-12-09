// Login URL rule for K2 Connect password sign-in (PRD connect-login-edge-only
// §4.3 D1/D2/D4).
//
// The daemon no longer answers `POST /cli/auth/login` on public tunnel
// ingress unless the request carries a first-party edge attestation. The
// only first-party edge in front of a hosted tunnel is the zone's sign-in
// edge Worker (`*.app.k2.dev`, `*.app.k5.dev`), so a client that wants to
// password-sign-in to `https://<label>.k2.dev` must POST the login to
// `https://<label>.app.k2.dev/cli/auth/login` instead (and a
// `<label>.k5.dev` box to `<label>.app.k5.dev`).
//
// Nothing else moves host: token-bearing traffic, WebSocket upgrades, the
// whoami probes, and the whole data plane stay on `https://<label>.<zone>`.
// Every login call site (loginToHost — which the switcher's pickHost,
// Settings → Connections add-server, RemoteSignIn, and the silent revive all
// funnel through) MUST build its URL with {@link loginUrlFor}.

/**
 * Only an APEX label under one of our zones is a hosted tunnel host:
 * exactly one DNS label, `[a-z0-9-]`, then the zone, no port, no path.
 * Nested labels (`rosson.app.k2.dev`, `a.b.k2.dev`), custom domains, LAN
 * `ip:port`, plain http and any explicit port are all "everything else".
 *
 * In our brands (k2, k5) a label is one identity across both of our zones
 * (Rosson 12-06): `<label>.k2.dev` and `<label>.k5.dev` both sign in, each
 * through the sign-in edge of the zone it was added under
 * (`<label>.app.k2.dev`, `<label>.app.k5.dev`), whichever brand the app is.
 * The brand's own zone takes its edge from the brand file (`zones.app`);
 * every other zone of ours takes `app.<zone>`. A brand that isn't ours
 * signs in on its box's own host: no host is an edge apex there.
 */
import { PRODUCT_NAME } from '@/lib/brand'
import { APP_ZONE, BRAND_IS_OURS, OUR_ZONES, ZONE } from '@/lib/hosts'

/** `s` as a RegExp source that matches it literally. */
function literal(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\/]/g, '\\$&')
}

/** A zone boxes are named under, and the zone of its sign-in edge. */
export interface SignInZone {
  /** The box zone (`k2.dev`): `<label>.<zone>`. */
  zone: string
  /** Its sign-in edge's zone (`app.k2.dev`): `<label>.<app>`. */
  app: string
}

/**
 * The zones whose apex hosts sign in through an edge: in our brands, the
 * brand's own zone (with the brand file's edge) first, then every other
 * zone of ours (`app.<zone>`); none in a brand that isn't ours. Lowercase.
 */
export function signInZonesFor(ours: boolean, ownZone: string, ownApp: string, ourZones: readonly string[]): readonly SignInZone[] {
  if (!ours) return []
  const out: SignInZone[] = [{ zone: ownZone.toLowerCase(), app: ownApp.toLowerCase() }]
  for (const z0 of ourZones) {
    const z = z0.toLowerCase()
    if (!out.some((e) => e.zone === z)) out.push({ zone: z, app: `app.${z}` })
  }
  return out
}

/** This build's {@link signInZonesFor}. */
export const SIGN_IN_ZONES: readonly SignInZone[] = signInZonesFor(BRAND_IS_OURS, ZONE, APP_ZONE, OUR_ZONES)

/** `https://<one label>.<one of SIGN_IN_ZONES>`, nothing more. With no
 *  zones (a brand that isn't ours) it matches nothing. */
const ZONE_APEX_HTTPS = new RegExp(
  '^https://([a-z0-9-]+)\\.(' + (SIGN_IN_ZONES.length ? SIGN_IN_ZONES.map((e) => literal(e.zone)).join('|') : '(?!)') + ')$',
  'i',
)

/**
 * Labels that are reserved for the edge itself and never a tunnel
 * subdomain. `app.k2.dev` is the Worker's own apex; mapping it would yield
 * `app.app.k2.dev`. Kept as a set so ops can grow it without touching the
 * rule.
 */
const RESERVED_EDGE_LABELS: ReadonlySet<string> = new Set(['app', 'www'])

/**
 * The tunnel label and its zone when `hostBaseUrl` is an apex
 * `https://<label>.<zone>` host under one of {@link SIGN_IN_ZONES}, else
 * null. Case-insensitive on the host; the label comes back lowercased (DNS
 * labels are case-insensitive, and the edge signs the lowercase `sub`).
 */
export function signInApex(hostBaseUrl: string): { label: string; zone: SignInZone } | null {
  if (!BRAND_IS_OURS) return null
  const m = ZONE_APEX_HTTPS.exec(hostBaseUrl.trim().replace(/\/+$/, ''))
  if (!m) return null
  const label = m[1].toLowerCase()
  if (RESERVED_EDGE_LABELS.has(label)) return null
  const zone = SIGN_IN_ZONES.find((e) => e.zone === m[2].toLowerCase())
  if (!zone) throw new Error(`login-url: ${m[2]} matched but is not a sign-in zone`)
  return { label, zone }
}

/**
 * The tunnel label when `hostBaseUrl` is an apex hosted host under one of
 * our zones (`https://<label>.k2.dev` or `https://<label>.k5.dev`, in
 * either of our brands), else null. See {@link signInApex}.
 */
export function k2DevApexLabel(hostBaseUrl: string): string | null {
  return signInApex(hostBaseUrl)?.label ?? null
}

/**
 * Where a client must POST `/cli/auth/login` for `hostBaseUrl`
 * (`<scheme>://<host>[:<port>]`, as built by connect-host's `hostBaseUrl`).
 * In either of our brands:
 *
 *   https://rosson.k2.dev        → https://rosson.app.k2.dev/cli/auth/login
 *   https://ROSSON.K2.DEV        → https://rosson.app.k2.dev/cli/auth/login
 *   https://z3thon.k5.dev        → https://z3thon.app.k5.dev/cli/auth/login
 *   https://rosson.app.k2.dev    → https://rosson.app.k2.dev/cli/auth/login  (already the edge)
 *   https://a.b.k2.dev           → https://a.b.k2.dev/cli/auth/login          (nested: not a tunnel apex)
 *   http://192.168.1.50:60710    → http://192.168.1.50:60710/cli/auth/login   (LAN / self-host)
 *   http://rosson.k2.dev         → http://rosson.k2.dev/cli/auth/login        (plain http: unchanged)
 *   https://k2.example.com       → https://k2.example.com/cli/auth/login      (custom domain)
 *
 * Pure; no I/O. The first branch is the ONLY host change this rule makes.
 */
export function loginUrlFor(hostBaseUrl: string): string {
  const base = hostBaseUrl.trim().replace(/\/+$/, '')
  const apex = signInApex(base)
  if (apex) return `https://${apex.label}.${apex.zone.app}/cli/auth/login`
  return `${base}/cli/auth/login`
}

/**
 * D3 copy: a `404` from login on a hosted host of ours (through its edge)
 * means the daemon refused password sign-in on this ingress (edge-only gate)
 * and the client did not reach it through the edge — or the edge is not yet
 * signing. Either way the fix is "update both sides", never "retry".
 */
export const LOGIN_404_K2DEV_MESSAGE =
  `Sign-in through this server's web address failed (404). Make sure both ${PRODUCT_NAME} and the server are up to date.`
