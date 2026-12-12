import { describe, expect, it } from 'vitest'
import { sessionsInThreadOn } from './sessions-in-thread-flag'

describe('sessionsInThreadOn', () => {
  it('guard: missing, 0 and false read as off; 1 and true as on', () => {
    expect(sessionsInThreadOn(null)).toBe(false)
    expect(sessionsInThreadOn(undefined)).toBe(false)
    expect(sessionsInThreadOn({ id: 'p-website' })).toBe(false)
    expect(sessionsInThreadOn({ sessionsInThread: 0 })).toBe(false)
    expect(sessionsInThreadOn({ sessionsInThread: false })).toBe(false)
    expect(sessionsInThreadOn({ sessionsInThread: '1' })).toBe(false)
    expect(sessionsInThreadOn({ sessionsInThread: 1 })).toBe(true)
    expect(sessionsInThreadOn({ sessionsInThread: true })).toBe(true)
  })
})
