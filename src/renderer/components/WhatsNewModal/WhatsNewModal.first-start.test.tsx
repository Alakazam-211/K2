// @vitest-environment jsdom
// On a brand-new computer "Create your admin user" comes first. What's new
// and its "Enjoying …?" card opened over it two seconds in.
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act } from 'react'
import { createRoot, type Root } from 'react-dom/client'

const answer = vi.hoisted(() => ({ prompt: {} as Record<string, unknown>, asked: [] as string[] }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    answer.asked.push(route)
    if (route === 'owner/account-prompt') return answer.prompt
    if (route === 'whats_new')
      return { current_version: '1.0.0', last_seen_version: null, has_new: true, content: '## 1.0.0 — A first page\n\nHello.' }
    return {}
  }),
  daemonCliPost: vi.fn(async () => ({})),
  daemonCliPostQuery: vi.fn(async () => ({})),
}))
vi.mock('@tauri-apps/plugin-opener', () => ({ openUrl: vi.fn() }))
vi.mock('@/lib/window-chrome', async (orig) => ({ ...(await orig<object>()), getWindowLabel: () => 'main' }))

import WhatsNewModal from './WhatsNewModal'

describe("What's new on a first start", () => {
  let root: Root
  beforeEach(() => {
    vi.useFakeTimers()
    answer.asked = []
    const el = document.body.appendChild(document.createElement('div'))
    root = createRoot(el)
  })
  afterEach(() => {
    act(() => root.unmount())
    document.body.innerHTML = ''
    vi.useRealTimers()
  })
  const pass = (ms: number): Promise<void> => act(async () => void (await vi.advanceTimersByTimeAsync(ms)))

  it('waits until the admin user is made, then opens', async () => {
    answer.prompt = { show: true, mode: 'create', candidates: [] }
    act(() => root.render(<WhatsNewModal />))
    await pass(9000)
    expect(document.body.textContent).not.toContain('A first page')
    expect(answer.asked).not.toContain('whats_new')
    answer.prompt = { show: false, reason: 'linked' }
    await pass(2500)
    expect(document.body.textContent).toContain('A first page')
  })

  it('opens as before when there is an admin user, or the server has no such question', async () => {
    for (const prompt of [{ show: false, reason: 'linked' }, {}]) {
      answer.prompt = prompt
      act(() => root.render(<WhatsNewModal key={JSON.stringify(prompt)} />))
      await pass(2500)
      expect(document.body.textContent).toContain('A first page')
    }
  })

  it('asks no more once the window is gone', async () => {
    answer.prompt = { show: true, mode: 'create', candidates: [] }
    act(() => root.render(<WhatsNewModal />))
    await pass(2500)
    act(() => root.render(<></>))
    const n = answer.asked.length
    await pass(9000)
    expect(answer.asked.length).toBe(n)
  })
})
