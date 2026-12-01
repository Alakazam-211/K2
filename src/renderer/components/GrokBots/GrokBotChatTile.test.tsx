// @vitest-environment jsdom
// A Grok Bot chat on Home sits in Glass's tile, as a DM and an agent's chat
// do: the view's own root is the `data-material="tile"` surface with the
// Home chat's hook (whose Glass-only rules make its body the pane surface),
// and its header, messages and box are inside it. Terminal draws no tile:
// the same root and the same classes.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({ label: 'main', listen: async () => () => undefined }),
}))

const ID = '0e5f5de8-7619-4ba4-9753-32c5470b2346'
const cli = vi.hoisted(() => ({ sendEnabled: false }))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'grokbots/list') {
      return {
        ok: true,
        enabled: true,
        sendEnabled: cli.sendEnabled,
        installed: true,
        status: { reachable: true, busy: false },
        agents: [{ id: ID, kind: 'grokbot', name: 'Cortana', title: 'Assistant', source: 'gateway', working: false, needsYou: false, unreadCount: 0 }],
      }
    }
    if (route === 'grokbots/thread') {
      return { ok: true, supported: true, nextSince: 1, hasMoreBefore: false, messages: [{ seq: 1, author: 'agent', text: 'Build is green.', atMs: 1_791_990_060_000 }] }
    }
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async () => ({ ok: true })),
}))

import GrokBotChatView from './GrokBotChatView'
import { useGrokBotsStore } from '@/stores/grokbots'
import { useConnectHostStore } from '@/stores/connect-host'

/** The root's classes before the tile: Terminal's look rides on them. */
const ROOT_CLASSES = 'flex h-full w-full flex-1 flex-col overflow-hidden'

const was = document.documentElement.getAttribute('data-style')
beforeEach(() => {
  cli.sendEnabled = false
  useGrokBotsStore.setState({ byHost: {}, changeSeq: {}, open: null })
  useConnectHostStore.setState({ activeHost: 'local', connectionStatus: 'connected' })
})
afterEach(() => {
  cleanup()
  if (was === null) document.documentElement.removeAttribute('data-style')
  else document.documentElement.setAttribute('data-style', was)
})

async function openChat(look: 'glass' | 'terminal'): Promise<HTMLElement> {
  document.documentElement.setAttribute('data-style', look)
  render(<GrokBotChatView hostKey="local" agentId={ID} />)
  await screen.findByText('Build is green.')
  return screen.getByTestId('grokbot-chat')
}

describe('a Grok Bot chat sits in the tile', () => {
  for (const send of [false, true]) {
    it(`Glass, Send ${send ? 'on' : 'off'}: the view is the tile, with the header, messages and box inside it`, async () => {
      cli.sendEnabled = send
      const root = await openChat('glass')
      expect(root.getAttribute('data-material')).toBe('tile')
      expect(root.hasAttribute('data-clip')).toBe(true)
      expect(root.hasAttribute('data-home-chat-tile')).toBe(true)
      // Nothing between the page and the tile paints a surface of its own.
      expect(root.parentElement?.closest('[data-material]')).toBeNull()
      expect(root.contains(screen.getByTestId('grokbot-chat-header'))).toBe(true)
      expect(root.contains(screen.getByText('Build is green.'))).toBe(true)
      const box = send ? await screen.findByTestId('grokbot-compose') : screen.getByTestId('grokbot-send-off')
      expect(root.contains(box)).toBe(true)
    })
  }

  it('Terminal: the same root with the same classes and no inline style', async () => {
    const root = await openChat('terminal')
    expect(root.className).toBe(ROOT_CLASSES)
    expect(root.getAttribute('style')).toBeNull()
  })
})
