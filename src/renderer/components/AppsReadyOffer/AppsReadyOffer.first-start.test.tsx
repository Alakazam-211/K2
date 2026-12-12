// @vitest-environment jsdom
// On a brand-new computer "Create your admin user" comes first. "Get this
// server ready for Apps" opened over it and covered its fields.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen } from '@testing-library/react'

const answer = vi.hoisted(() => ({
  prompt: {} as Record<string, unknown> | 'none',
  asked: [] as string[],
  posted: [] as string[],
}))
const OFFER = { trigger: 'upgrade', title: 'Get this server ready for Apps', line: 'The line.' }
const READY = { owner: true, linux: true, apps: true, ready: false, offer: OFFER, run: null, restartNeeded: false, restart: null, blocking: [] }
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    answer.asked.push(route)
    if (route === 'owner/account-prompt') {
      if (answer.prompt === 'none') throw new Error('404 not found')
      return answer.prompt
    }
    if (route === 'app/box/ready-offer') return READY
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string) => {
    answer.posted.push(route)
    if (route === 'app/box/ready-offer/run')
      return { ...READY, offer: null, run: { state: 'running', phase: 'prepare', blocking: [], changed: [] } }
    return { ...READY, offer: null }
  }),
}))
vi.mock('@/lib/window-chrome', async (orig) => ({ ...(await orig<object>()), getWindowLabel: () => 'main' }))

import { AppsReadyOffer } from './AppsReadyOffer'

const pass = (ms: number): Promise<void> => act(async () => void (await vi.advanceTimersByTimeAsync(ms)))
const sheet = (): HTMLElement | null => screen.queryByTestId('apps-ready-offer')

describe('the Apps offer on a first start', () => {
  beforeEach(() => {
    vi.useFakeTimers()
    answer.asked = []
    answer.posted = []
  })
  afterEach(() => {
    cleanup()
    vi.useRealTimers()
  })

  it('waits while the admin user is needed, then opens', async () => {
    answer.prompt = { show: true, mode: 'create', candidates: [] }
    render(<AppsReadyOffer />)
    await pass(9000)
    expect(sheet()).toBeNull()
    expect(answer.asked.filter((r) => r === 'owner/account-prompt').length).toBeGreaterThan(2)
    answer.prompt = { show: false, reason: 'linked' }
    await pass(2100)
    expect(sheet()).not.toBeNull()
    expect(answer.posted).toEqual([])
  })

  it('opens at once where no admin user is asked for: one exists, a pick, or an older server', async () => {
    for (const prompt of [{ show: false, reason: 'linked' }, { show: true, mode: 'pick', candidates: [{ username: 'alice' }] }, {}, 'none' as const]) {
      answer.prompt = prompt
      const view = render(<AppsReadyOffer />)
      await pass(50)
      expect(sheet(), JSON.stringify(prompt)).not.toBeNull()
      view.unmount()
    }
  })

  it('asks no more once the window is gone', async () => {
    answer.prompt = { show: true, mode: 'create', candidates: [] }
    const view = render(<AppsReadyOffer />)
    await pass(2500)
    view.unmount()
    const n = answer.asked.length
    await pass(9000)
    expect(answer.asked.length).toBe(n)
  })
})
