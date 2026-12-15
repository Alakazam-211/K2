import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { connectUrls, controlHostFallbackOn, setControlHostFallback } from './control-hosts'
import { CONNECT_BASE, K2_DEV_TRUST_ENDS_MS, namesK2Dev } from './hosts'

beforeEach(() => {
  setControlHostFallback(false)
})

afterEach(() => {
  setControlHostFallback(false)
})

describe('connectUrls', () => {
  const k5 = CONNECT_BASE === 'https://connect.k5.dev'
  const before = K2_DEV_TRUST_ENDS_MS - 1

  it('brand k2: connect.k2.dev alone with the switch off, then connect.k5.dev with it on', () => {
    if (k5) return
    expect(connectUrls('/compute/enroll-ticket', false, before)).toEqual(['https://connect.k2.dev/compute/enroll-ticket'])
    expect(connectUrls('/x', true, before)).toEqual(['https://connect.k2.dev/x', 'https://connect.k5.dev/x'])
    expect(connectUrls('/x', true, K2_DEV_TRUST_ENDS_MS)).toEqual(['https://connect.k2.dev/x', 'https://connect.k5.dev/x'])
  })

  it('brand k5: connect.k5.dev, then connect.k2.dev with no switch until k2.dev\'s trust ends, never after', () => {
    if (!k5) return
    expect(connectUrls('/x', false, before)).toEqual(['https://connect.k5.dev/x', 'https://connect.k2.dev/x'])
    expect(connectUrls('/x', true, K2_DEV_TRUST_ENDS_MS)).toEqual(['https://connect.k5.dev/x'])
    expect(connectUrls('/x', false, K2_DEV_TRUST_ENDS_MS + 1)).toEqual(['https://connect.k5.dev/x'])
  })

  it('namesK2Dev reads the host only', () => {
    for (const yes of ['k2.dev', 'https://k2.dev', 'https://connect.k2.dev/x', 'relay.K2.DEV', 'https://db.k2.dev:443']) {
      expect(namesK2Dev(yes)).toBe(true)
    }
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
