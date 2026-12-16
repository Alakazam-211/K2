// The guide on the "Choose your server handle" row (Settings → Server handle), for the
// owner, as the row is.
//
// The page has no free name to pick: the server's address is one bought on
// the account. So the guide rings the account's sign-in first, then the
// Address choice it unlocks. Signed in already (the page shows Address),
// it starts at Address.

import type { Tour, TourContext } from './types'
import { anyPresent, startGuideWhenReady, tourAnchor } from './guides'
import { ACCOUNT_SITE } from '@/lib/brand-copy'

export const GUIDE_TUNNEL_ID = 'guide_tunnel'

/** The anchors (K2AccountCard's sign-in form; the Address row). */
export const TUNNEL_SIGN_IN_ANCHOR = 'tunnel-sign-in'
export const TUNNEL_ADDRESS_ANCHOR = 'tunnel-address'

/** Every word the guide shows (purpose only; names from the brand). */
export const GUIDE_TUNNEL_COPY = {
  signIn: `Your phone, other people and agents reach this server at a server handle you get at ${ACCOUNT_SITE}. If you have one, sign in to choose it. If not, get one there first.`,
  address:
    'Choose this server’s handle. Your phone, other people and agents reach the server there once its connection is on.',
} as const

const ownerOnly = (ctx: TourContext): boolean => ctx.role === 'owner'
const addressShown = (): boolean => anyPresent([tourAnchor(TUNNEL_ADDRESS_ANCHOR)])

export function tunnelGuide(): Tour {
  return {
    id: GUIDE_TUNNEL_ID,
    steps: [
      {
        id: 'sign-in',
        target: TUNNEL_SIGN_IN_ANCHOR,
        copy: GUIDE_TUNNEL_COPY.signIn,
        // Moves on when the sign-in lands and the Address choice shows.
        advance: { until: addressShown },
        when: (ctx) => ownerOnly(ctx) && !addressShown(),
      },
      { id: 'address', target: TUNNEL_ADDRESS_ANCHOR, copy: GUIDE_TUNNEL_COPY.address, advance: 'next', when: ownerOnly },
    ],
  }
}

/** Start it once the Tunnel page shows its account part. */
export function startTunnelGuide(): Promise<boolean> {
  return startGuideWhenReady(tunnelGuide, [tourAnchor(TUNNEL_SIGN_IN_ANCHOR), tourAnchor(TUNNEL_ADDRESS_ANCHOR)])
}
