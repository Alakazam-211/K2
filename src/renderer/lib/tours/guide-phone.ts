// The guide on the "Connect your phone" row (Settings → Companion), for
// everyone the row is for.
//
// A phone reaches the server through its tunnel, so when the page says it
// isn't reachable the guide is only about that: an Owner or Admin is taken to
// Open Tunnel, a Member is told who can turn it on, and it ends there.
//
// Else: no code exists until one is asked for, so the guide rings what making
// one takes (Pair a phone, or the whole panel when a login or a password
// comes first) and moves on when the code shows, then rings the code. A code
// already on screen when it starts: it starts at the code. A server that
// can't make a code here at all says so on the page, and how to pair instead:
// there is nothing for the guide to ring, so it doesn't run.

import type { Tour, TourContext } from './types'
import { anyPresent, startGuideWhenReady, tourAnchor } from './guides'
import { PRODUCT_NAME } from '@/lib/brand'

export const GUIDE_PHONE_ID = 'guide_phone'

/** The anchors (CompanionSection's status row and its Open Tunnel button
 *  while the server can't be reached; PhonePairing's Pair a phone button or
 *  panel; the code it makes). */
export const PHONE_OFF_ANCHOR = 'phone-tunnel-off'
export const PHONE_OPEN_TUNNEL_ANCHOR = 'phone-open-tunnel'
export const PHONE_PAIR_ANCHOR = 'phone-pair'
export const PHONE_CODE_ANCHOR = 'phone-pair-code'
/** On the pairing panel: what making a code takes first (`password`), or that
 *  it can't be done here (`cannot`). */
export const PHONE_NEEDS_ATTR = 'data-pair-needs'

/** Every word the guide shows (purpose only; names from the brand). There
 *  is no separate name for the phone app in the brand, so it's the
 *  product's. */
export const GUIDE_PHONE_COPY = {
  tunnelOff:
    'Your phone reaches this server at its server handle, and its connection is off. Open Server handle and turn it on, then choose Connect your phone again.',
  tunnelOffMember: 'Your phone reaches this server at its server handle, and its connection is off. Ask an Owner or Admin to turn it on.',
  pair: 'A one-time code signs your phone in to this server. Choose Pair a phone to make one.',
  pairPassword: 'A one-time code signs your phone in to this server. Type your password, then choose Pair a phone.',
  code: `Scan this with your phone’s camera, or type the code in the ${PRODUCT_NAME} app.`,
} as const

const codeShown = (): boolean => anyPresent(['[data-pair-code]'])
const tunnelOff = (): boolean => anyPresent([tourAnchor(PHONE_OFF_ANCHOR)])
const pairNeeds = (what: 'password' | 'cannot'): boolean => anyPresent([`[${PHONE_NEEDS_ATTR}="${what}"]`])
/** Who can turn the tunnel on. */
const canTurnOn = (ctx: TourContext): boolean => ctx.role === 'owner' || ctx.role === 'admin'

export function phoneGuide(): Tour {
  return {
    id: GUIDE_PHONE_ID,
    steps: [
      {
        id: 'tunnel-off',
        target: PHONE_OPEN_TUNNEL_ANCHOR,
        copy: GUIDE_PHONE_COPY.tunnelOff,
        advance: 'click',
        when: (ctx) => tunnelOff() && canTurnOn(ctx),
      },
      {
        id: 'tunnel-off-member',
        target: PHONE_OFF_ANCHOR,
        copy: GUIDE_PHONE_COPY.tunnelOffMember,
        advance: 'next',
        when: (ctx) => tunnelOff() && !canTurnOn(ctx),
      },
      {
        id: 'pair',
        target: PHONE_PAIR_ANCHOR,
        copy: () => (pairNeeds('password') ? GUIDE_PHONE_COPY.pairPassword : GUIDE_PHONE_COPY.pair),
        advance: { until: codeShown },
        when: () => !tunnelOff() && !codeShown() && !pairNeeds('cannot'),
      },
      {
        id: 'code',
        target: PHONE_CODE_ANCHOR,
        copy: GUIDE_PHONE_COPY.code,
        advance: 'next',
        when: () => !tunnelOff() && (codeShown() || !pairNeeds('cannot')),
      },
    ],
  }
}

/** Start it once the Companion page shows whether a phone can reach the
 *  server, and its pairing part (or, with the tunnel off, just the first). */
export function startPhoneGuide(): Promise<boolean> {
  return startGuideWhenReady(phoneGuide, () => {
    if (tunnelOff()) return true
    return anyPresent(STATUS_READ) && anyPresent([tourAnchor(PHONE_PAIR_ANCHOR), tourAnchor(PHONE_CODE_ANCHOR)])
  })
}

/** The Companion page has read the tunnel's status, or couldn't (the page
 *  says so; pairing still works). */
const STATUS_READ = ['[data-testid="companion-status-row"]', '[data-testid="companion-status-error"]']
