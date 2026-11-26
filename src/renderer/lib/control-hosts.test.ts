import { afterEach, beforeEach, describe, expect, it } from 'vitest'
import { connectUrls, controlHostFallbackOn, setControlHostFallback } from './control-hosts'

beforeEach(() => {
  setControlHostFallback(false)
})

afterEach(() => {
  setControlHostFallback(false)
})

describe('connectUrls', () => {
  it('is connect.k2.dev alone with the switch off', () => {
    expect(connectUrls('/compute/enroll-ticket', false)).toEqual(['https://connect.k2.dev/compute/enroll-ticket'])
  })

  it('is connect.k2.dev then connect.k5.dev with the switch on', () => {
    expect(connectUrls('/x', true)).toEqual(['https://connect.k2.dev/x', 'https://connect.k5.dev/x'])
  })

  it('the switch is off until the settings store turns it on', () => {
    expect(controlHostFallbackOn()).toBe(false)
    setControlHostFallback(true)
    expect(controlHostFallbackOn()).toBe(true)
  })
})
