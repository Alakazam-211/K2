/**
 * The zone K2 boxes are named under, in one place for the renderer.
 *
 * The zone and the sign-in edge's zone are the brand file's (`zones.label`
 * and `zones.app`), through `hosts.generated.ts`, which
 * `scripts/brand-values.mjs` writes when building: the same values as
 * `crates/k2-client/src/hosts.rs` (`k2_core::hosts`), which reads the same
 * file. `hosts.test.ts` reads both and fails when they drift. The daemon
 * decides what a host means; the renderer only needs the zone to show a
 * name before the daemon has answered, and to tidy what a person typed.
 */
import { APP_ZONE as BRAND_APP_ZONE, BOX_ZONE, BRAND_IS_OURS as IS_OURS } from './hosts.generated'
import { CONNECT_BASE as BRAND_CONNECT, DASHBOARD_URL as BRAND_DASHBOARD, RELAY_HOST as BRAND_RELAY } from './hosts.generated'
import { OUR_ZONES as BRAND_OUR_ZONES } from './hosts.generated'

/** The zone itself: the brand's box zone (k2.dev in brand k2, k5.dev in
 *  brand k5). */
export const ZONE: string = BOX_ZONE

/** The zone as a suffix, with its dot: what a box's full name ends with. */
export const ZONE_SUFFIX: string = `.${ZONE}`

/** The sign-in edge's zone (`<label>.<APP_ZONE>`, where a password is
 *  typed): app.k2.dev in brand k2, app.k5.dev in brand k5. */
export const APP_ZONE: string = BRAND_APP_ZONE

/** Whether this build's brand is ours (k2, k5): only ours sign in through
 *  the sign-in edge. */
export const BRAND_IS_OURS: boolean = IS_OURS

/** Where a person manages their plan (links.dashboard). "": the brand
 *  has none, and nothing links to one. */
export const DASHBOARD_URL: string = BRAND_DASHBOARD

/** The default relay a tunnel dials (the daemon's `hosts::RELAY_HOST`,
 *  control.relay). */
export const RELAY_HOST: string = BRAND_RELAY

/** The Connect control plane (the daemon's `hosts::CONNECT_BASE`,
 *  control.connect). */
export const CONNECT_BASE: string = BRAND_CONNECT

/** When our builds stop trusting k2.dev for machine calls, in ms since the
 *  epoch: 2027-04-15 00:00 UTC (the Rust side's
 *  `hosts::K2_DEV_TRUST_ENDS_UNIX`, in seconds). */
export const K2_DEV_TRUST_ENDS_MS = 1_807_747_200_000

/** Our first zone (k2.dev), from the generated zone list: a brand that
 *  isn't ours has none (its build names nothing under it). */
const FIRST_ZONE: string = IS_OURS ? (BRAND_OUR_ZONES[0] ?? '') : ''

/** Whether a URL's (or a bare host's) host is our first zone (k2.dev) or a
 *  name under it. Always false in a brand that isn't ours. */
export function namesK2Dev(urlOrHost: string): boolean {
  if (!FIRST_ZONE) return false
  const rest = urlOrHost.includes('://') ? urlOrHost.slice(urlOrHost.indexOf('://') + 3) : urlOrHost
  const authority = rest.split(/[/?#]/)[0] ?? ''
  const at = authority.lastIndexOf('@')
  const hostPort = at >= 0 ? authority.slice(at + 1) : authority
  const host = (hostPort.split(':')[0] ?? '').replace(/\.+$/, '').toLowerCase()
  return host === FIRST_ZONE || host.endsWith(`.${FIRST_ZONE}`)
}

/** Whether this build's Connect is on k5.dev (brand k5's [control]). */
const CONNECT_IN_K5 = /(^|\.)k5\.dev$/.test(new URL(BRAND_CONNECT).hostname)

/** Its twin under our other zone (`hosts::CONNECT_FALLBACKS`): the same
 *  service, tried only after CONNECT_BASE fails to connect (or answers a
 *  redirect), as lib/control-hosts allows: a k5.dev twin (brand k2's) with
 *  the control-host fallback switch on, a k2.dev twin (brand k5's) with no
 *  switch until K2_DEV_TRUST_ENDS_MS. Ours only, as in the Rust side. */
export const CONNECT_FALLBACKS: readonly string[] = !IS_OURS
  ? []
  : CONNECT_IN_K5
    ? [`https://connect.${FIRST_ZONE}`]
    : ['https://connect.k5.dev']

/** Our zones (the daemon's `hosts::OUR_ZONES`: k2.dev, k5.dev): servers on
 *  our service are named under them. A brand that isn't ours lists only
 *  k5.dev (it names nothing under k2.dev). */
export const OUR_ZONES: readonly string[] = BRAND_OUR_ZONES

/** `<label>.<zone>`. The label is used as given, as a template string
 *  would use it. */
export function boxHost(label: string | null | undefined): string {
  return `${label}${ZONE_SUFFIX}`
}
