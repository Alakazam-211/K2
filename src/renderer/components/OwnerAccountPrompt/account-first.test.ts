// @vitest-environment jsdom
// "The account comes first": what waits behind "Create your admin user"
// shares one question to the daemon and is let go together, in order.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ needed: true, asked: 0 }))
vi.mock('./OwnerAccountPrompt', () => ({
  adminUserNeeded: vi.fn(async () => {
    h.asked += 1
    return h.needed
  }),
}))

import { ACCOUNT_FIRST_POLL_MS, afterAdminUser, holdFirstWindow, useAdminUserSettled } from './account-first'
import { act, renderHook } from '@testing-library/react'

const pass = (ms: number): Promise<void> => vi.advanceTimersByTimeAsync(ms).then(() => undefined)

describe('afterAdminUser', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    h.needed = true
    h.asked = 0
  })
  afterEach(() => vi.useRealTimers())

  it('lets everything waiting go together, in the order it began to wait, on one question per round', async () => {
    const went: string[] = []
    const stops = [afterAdminUser(() => went.push('first')), afterAdminUser(() => went.push('second'), 500)]
    await pass(ACCOUNT_FIRST_POLL_MS * 3)
    expect(went).toEqual([])
    // One question per round for both (each on its own would ask twice as often).
    expect(h.asked).toBeGreaterThanOrEqual(3)
    expect(h.asked).toBeLessThanOrEqual(4)
    h.needed = false
    await pass(ACCOUNT_FIRST_POLL_MS)
    expect(went).toEqual(['first', 'second'])
    const n = h.asked
    await pass(ACCOUNT_FIRST_POLL_MS * 3)
    expect(h.asked).toBe(n)
    stops.forEach((s) => s())
  })

  it('goes at once where no admin user is asked for', async () => {
    h.needed = false
    const go = vi.fn()
    afterAdminUser(go)
    await pass(10)
    expect(go).toHaveBeenCalledTimes(1)
    expect(h.asked).toBe(1)
  })

  it('asks no more once nothing waits, and a later wait asks afresh', async () => {
    const stop = afterAdminUser(() => {})
    await pass(ACCOUNT_FIRST_POLL_MS * 2)
    stop()
    const n = h.asked
    await pass(ACCOUNT_FIRST_POLL_MS * 4)
    expect(h.asked).toBe(n)
    h.needed = false
    const go = vi.fn()
    afterAdminUser(go)
    await pass(10)
    expect(go).toHaveBeenCalledTimes(1)
  })
})

describe('holdFirstWindow', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    h.needed = false
  })
  afterEach(() => vi.useRealTimers())

  it('keeps what waits behind holds away while anything holds, and lets go once per release', async () => {
    const behind = renderHook(() => useAdminUserSettled({ behindHolds: true }))
    const plain = renderHook(() => useAdminUserSettled())
    const a = holdFirstWindow()
    const b = holdFirstWindow()
    await act(async () => void (await vi.advanceTimersByTimeAsync(10)))
    expect([behind.result.current, plain.result.current]).toEqual([false, true])
    act(() => a())
    act(() => a())
    expect(behind.result.current).toBe(false)
    act(() => b())
    expect(behind.result.current).toBe(true)
    const c = holdFirstWindow()
    behind.rerender()
    expect(behind.result.current).toBe(false)
    act(() => c())
    expect(behind.result.current).toBe(true)
    behind.unmount()
    plain.unmount()
  })
})
