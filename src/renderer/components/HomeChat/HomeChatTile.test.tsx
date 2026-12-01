// @vitest-environment jsdom
// A DM or a channel on Home sits in Glass's tile, as an agent's chat does:
// the view's own root is the `data-material="tile"` surface (rim, radius and
// shadow from the shared tile rule; the page gives the window inset and the
// pane gap), for a DM and a channel, on this server and on another, in a
// call or not. Terminal draws no tile: the same root, the same classes, and
// no stylesheet rule outside Glass reads the tile's hooks.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))

const h = vi.hoisted(() => ({
  get: vi.fn(async (_s: unknown, _r: string, _p?: Record<string, unknown>): Promise<unknown> => ({})),
  post: vi.fn(async (_s: unknown, _r: string, _b?: unknown): Promise<unknown> => ({ ok: true })),
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: (s: unknown, r: string, p?: Record<string, unknown>) => h.get(s, r, p),
  daemonCliPost: (s: unknown, r: string, b?: unknown) => h.post(s, r, b),
  withHostCliSlot: async <T,>(_s: unknown, fn: () => Promise<T>): Promise<T> => fn(),
}))
vi.mock('@/lib/home-chat/events-socket', async (orig) => ({
  ...(await orig<typeof import('@/lib/home-chat/events-socket')>()),
  subscribeHomeChatEvents: () => () => undefined,
}))

import { cleanup, render, screen, waitFor } from '@testing-library/react'
import HomeChatView from './HomeChatView'
import { resetHomeChatForTests } from '@/stores/home-chat'
import { useHomeChatCallsStore } from '@/stores/home-chat-calls'
import { resetHomeChatViewCacheForTests } from '@/lib/home-chat/chat'
import type { HomeChatTarget } from '@/lib/home-chat/address'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const ME = '1'
const ALEX = '100'
/** The root's classes before the tile: Terminal's look rides on them. */
const ROOT_CLASSES = 'relative flex h-full w-full flex-1 flex-col overflow-hidden'

function target(kind: 'person' | 'channel', hostKey: string): HomeChatTarget {
  return kind === 'person'
    ? { kind: 'person', hostKey, ext: 'k2:connect:a', address: `k2:connect:a::${hostKey}` }
    : { kind: 'channel', hostKey, conv: '600', address: `600::${hostKey}` }
}

beforeEach(() => {
  resetHomeChatForTests()
  resetHomeChatViewCacheForTests()
  useHomeChatCallsStore.setState({ rings: {}, calls: {}, ended: {} })
  h.get.mockReset()
  h.post.mockReset()
  h.post.mockImplementation(async (_s, route) => (route === 'home-chat/dm' ? { ok: true, conv: '600' } : { ok: true }))
  h.get.mockImplementation(async (_s, route) => {
    switch (route) {
      case 'home-chat/status':
        return { ok: true, on: true, reason: null, flags: {} }
      case 'home-chat/summary':
        return { ok: true, chat: 'live', convs: [] }
      case 'home-chat/people':
        return { ok: true, me: { ext: 'k2:connect:me', memberId: ME }, people: [{ ext: 'k2:connect:a', username: 'alex', displayName: 'Alex', ready: true, memberId: ALEX }] }
      case 'home-chat/channels/members':
        return { ok: true, conv: '600', slug: 'c-0123456789', state: 'active', name: 'design', open: true, creator: 'k2:connect:me', people: [], agents: [] }
      case 'home-chat/messages':
        return { ok: true, conv: '600', page: { items: [{ id: '20', channel_id: '600', author_id: ALEX, body: 'hello there', seq: 20, created_at: '2026-11-14T10:00:00Z', reactions: [] }], has_more: false } }
      default:
        throw new Error(`unexpected GET ${route}`)
    }
  })
})

const was = document.documentElement.getAttribute('data-style')
afterEach(() => {
  cleanup()
  resetHomeChatForTests()
  if (was === null) document.documentElement.removeAttribute('data-style')
  else document.documentElement.setAttribute('data-style', was)
})

/** The view's root, once the conversation has drawn. */
async function openChat(t: HomeChatTarget, look: 'glass' | 'terminal'): Promise<HTMLElement> {
  document.documentElement.setAttribute('data-style', look)
  render(<HomeChatView target={t} />)
  await screen.findByText('hello there')
  return screen.getByTestId('home-chat-view')
}

describe('a people chat sits in the tile', () => {
  for (const kind of ['person', 'channel'] as const) {
    for (const hostKey of ['local', 'far.example.dev']) {
      it(`${kind === 'person' ? 'a DM' : 'a channel'} on ${hostKey === 'local' ? 'this server' : 'another server'}: the view is the tile, and the conversation and box are inside it`, async () => {
        const root = await openChat(target(kind, hostKey), 'glass')
        expect(root.getAttribute('data-material')).toBe('tile')
        expect(root.hasAttribute('data-clip')).toBe(true)
        expect(root.hasAttribute('data-home-chat-tile')).toBe(true)
        // Nothing between the page and the tile paints a surface of its own.
        expect(root.parentElement?.closest('[data-material]')).toBeNull()
        // The conversation's body is the tile's (its clip-path keeps the
        // header blur inside the rounded corners), and the box is in it.
        const pane = root.querySelector(':scope > [data-home-chat-pane]')
        expect(pane).not.toBeNull()
        expect(pane?.contains(screen.getByText('hello there'))).toBe(true)
        expect(root.contains(screen.getByTestId('home-chat-compose'))).toBe(true)
      })
    }
  }

  for (const hostKey of ['local', 'far.example.dev']) {
    it(`a DM in a call (${hostKey === 'local' ? 'this server' : 'another server'}): the in-call strip and button are inside the same tile`, async () => {
      useHomeChatCallsStore.setState({
        calls: { [`${hostKey}|600`]: { callId: '88', conv: '600', startedBy: ALEX, ended: false, endReason: null, participantIds: [ALEX, ME], rings: [] } },
      })
      const root = await openChat(target('person', hostKey), 'glass')
      const strip = await screen.findByTestId('home-chat-call-strip')
      expect(root.getAttribute('data-material')).toBe('tile')
      expect(root.contains(strip)).toBe(true)
      await waitFor(() => expect(screen.getByTestId('home-chat-call-button').textContent).toContain('In call'))
      expect(root.contains(screen.getByTestId('home-chat-call-button'))).toBe(true)
    })
  }

  it('Terminal: the same root with the same classes and no inline style (no rule outside Glass reads the tile)', async () => {
    for (const kind of ['person', 'channel'] as const) {
      const root = await openChat(target(kind, 'local'), 'terminal')
      expect(root.className).toBe(ROOT_CLASSES)
      expect(root.getAttribute('style')).toBeNull()
      cleanup()
    }
  })
})

describe('the stylesheet: only Glass draws the people chat tile', () => {
  const css = readFileSync(join(__dirname, '../../styles.generated.css'), 'utf8')
  // Every selector that names the chat's hooks, comments dropped.
  const selectors = css
    .replace(/\/\*[\s\S]*?\*\//g, '')
    .split('}')
    .map((block) => block.split('{')[0]?.trim() ?? '')
    .flatMap((sel) => sel.split(/,(?![^(]*\))/).map((s) => s.trim()))
    .filter((s) => s.includes('[data-home-chat-tile]') || s.includes('[data-home-chat-pane]'))

  it('has the Glass rules: the body is the pane surface and the blur is clipped to the corners', () => {
    expect(selectors.length).toBeGreaterThan(0)
    const body = css.match(/\[data-style="glass"\] \[data-home-chat-tile\]:not\(\[data-zen-root\] \*\) \{([^}]*)\}/)
    expect(body?.[1]).toContain('background: var(--color-tab-active)')
    expect(body?.[1]).toContain('--k2-header-tint: var(--color-tab-active)')
    expect(css).toMatch(/\[data-home-chat-tile\] > \[data-home-chat-pane\][^{]*\{\s*clip-path: inset\(0 round/)
  })

  it('every rule for it is scoped to Glass and stops at a Garden root', () => {
    for (const s of selectors) {
      expect(s.startsWith('[data-style="glass"]')).toBe(true)
      expect(s).toContain(':not([data-zen-root] *)')
    }
  })
})
