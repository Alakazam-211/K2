import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { connectUrls, controlHostFallbackOn, setControlHostFallback } from './control-hosts'
import { BRAND_IS_OURS, CONNECT_BASE, K2_DEV_TRUST_ENDS_MS, namesK2Dev } from './hosts'

beforeEach(() => {
  setControlHostFallback(false)
})

afterEach(() => {
  setControlHostFallback(false)
})

describe('connectUrls', () => {
  const k5 = BRAND_IS_OURS && CONNECT_BASE === 'https://connect.k5.dev'
  const before = K2_DEV_TRUST_ENDS_MS - 1

  it('a brand that is not ours: its Connect alone, switch or not, before or after', () => {
    if (BRAND_IS_OURS) return
    for (const [on, at] of [[false, before], [true, before], [true, K2_DEV_TRUST_ENDS_MS]] as const) {
      expect(connectUrls('/x', on, at)).toEqual([`${CONNECT_BASE}/x`])
    }
  })

  it('brand k2: connect.k2.dev alone with the switch off, then connect.k5.dev with it on', () => {
    if (!BRAND_IS_OURS || k5) return
    expect(connectUrls('/compute/enroll-ticket', false, before)).toEqual(['https://connect.k2.dev/compute/enroll-ticket'])
    expect(connectUrls('/x', true, before)).toEqual(['https://connect.k2.dev/x', 'https://connect.k5.dev/x'])
    expect(connectUrls('/x', true, K2_DEV_TRUST_ENDS_MS)).toEqual(['https://connect.k2.dev/x', 'https://connect.k5.dev/x'])
  })

  it('brand k5: connect.k5.dev, then connect.k2.dev with no switch until k2.dev\'s trust ends, never after', () => {
    if (!k5) return
    expect(connectUrls('/x', false, before)).toEqual(['https://connect.k5.dev/x', 'https://connect.k2.dev/x'])
    expect(connectUrls('/x', true, K2_DEV_TRUST_ENDS_MS)).toEqual(['https://connect.k5.dev/x'])
    expect(connectUrls('/x', false, K2_DEV_TRUST_ENDS_MS + 1)).toEqual(['https://connect.k5.dev/x'])
    // A clock before the epoch, or no number at all, is past the cutoff.
    for (const broken of [-1, -1_000_000, Number.NaN, Number.NEGATIVE_INFINITY]) {
      expect(connectUrls('/x', false, broken)).toEqual(['https://connect.k5.dev/x'])
    }
  })

  it('namesK2Dev reads the host only (none in a brand that is not ours)', () => {
    for (const yes of ['k2.dev', 'https://k2.dev', 'https://connect.k2.dev/x', 'relay.K2.DEV', 'https://db.k2.dev:443', 'relay.k2.dev.', 'https://user@db.k2.dev/', 'https://a:b@connect.k2.dev.:443/x']) {
      expect(namesK2Dev(yes)).toBe(BRAND_IS_OURS)
    }
    expect(namesK2Dev('https://k2.dev@evil.example/')).toBe(false)
    for (const no of ['k5.dev', 'https://notk2.dev', 'https://k2.dev.example.com', 'https://connect.k5.dev', '']) {
      expect(namesK2Dev(no)).toBe(false)
    }
  })

  it('the switch is off until the settings store turns it on', () => {
    expect(controlHostFallbackOn()).toBe(false)
    setControlHostFallback(true)
    expect(controlHostFallbackOn()).toBe(true)
  })
})
