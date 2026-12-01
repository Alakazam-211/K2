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

/** Its k5 twin (`hosts::CONNECT_FALLBACKS`): the same service, tried only
 *  after CONNECT_BASE fails to connect, with the control-host fallback
 *  switch on (lib/control-hosts). Ours only, as in the Rust side. */
export const CONNECT_FALLBACKS: readonly string[] = IS_OURS ? ['https://connect.k5.dev'] : []

/** Our zones (the daemon's `hosts::OUR_ZONES`: k2.dev, k5.dev): servers on
 *  our service are named under them. A brand that isn't ours lists only
 *  k5.dev (it names nothing under k2.dev). */
export const OUR_ZONES: readonly string[] = BRAND_OUR_ZONES

/** `<label>.<zone>`. The label is used as given, as a template string
 *  would use it. */
export function boxHost(label: string | null | undefined): string {
  return `${label}${ZONE_SUFFIX}`
}
