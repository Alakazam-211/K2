// The guide on the "Connect your phone" row (Settings → Companion), for
// everyone the row is for.
//
// No code exists until one is asked for, so the guide rings "Pair a phone"
// first and moves on when the code shows, then rings the code. A code
// already on screen when it starts: it starts at the code.

import type { Tour } from './types'
import { anyPresent, startGuideWhenReady, tourAnchor } from './guides'
import { PRODUCT_NAME } from '@/lib/brand'

export const GUIDE_PHONE_ID = 'guide_phone'

/** The anchors (PhonePairing's Pair a phone button; the code it makes). */
export const PHONE_PAIR_ANCHOR = 'phone-pair'
export const PHONE_CODE_ANCHOR = 'phone-pair-code'

/** Every word the guide shows (purpose only; names from the brand). There
 *  is no separate name for the phone app in the brand, so it's the
 *  product's. */
export const GUIDE_PHONE_COPY = {
  pair: 'A one-time code signs your phone in to this server. Choose Pair a phone to make one.',
  code: `Scan this with ${PRODUCT_NAME} Companion on your phone.`,
} as const

const codeShown = (): boolean => anyPresent(['[data-pair-code]'])

export function phoneGuide(): Tour {
  return {
    id: GUIDE_PHONE_ID,
    steps: [
      {
        id: 'pair',
        target: PHONE_PAIR_ANCHOR,
        copy: GUIDE_PHONE_COPY.pair,
        advance: { until: codeShown },
        when: () => !codeShown(),
      },
      { id: 'code', target: PHONE_CODE_ANCHOR, copy: GUIDE_PHONE_COPY.code, advance: 'next' },
    ],
  }
}

/** Start it once the Companion page shows its pairing part. */
export function startPhoneGuide(): Promise<boolean> {
  return startGuideWhenReady(phoneGuide, [tourAnchor(PHONE_PAIR_ANCHOR), tourAnchor(PHONE_CODE_ANCHOR)])
}
