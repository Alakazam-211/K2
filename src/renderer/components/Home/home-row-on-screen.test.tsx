// @vitest-environment jsdom
// Home's nav lights exactly one row: the one whose view is on screen.
//
// Opening a person's chat keeps the agent's workspace active behind it
// (hidden, not closed), and the agent row read only the active workspace,
// so the agent and the person both looked selected (0.47.5). A person,
// channel or Grok Bot chat now covers every room row, as it covers the
// room in the main area.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, renderHook } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@/lib/remote-rooms-preview', async (orig) => ({
  ...(await orig<typeof import('@/lib/remote-rooms-preview')>()),
  useRemoteRoomsPreview: () => true,
  remoteRoomsPreviewEnabled: () => true,
}))

import { homeRowOnScreen, useHomeRowOnScreen, type OnScreen } from './home-row-on-screen'
import { useProjectsStore } from '@/stores/projects'
import { closeHomeChat, resetHomeChatForTests, useHomeChatStore } from '@/stores/home-chat'
import { closeGrokChat, useGrokBotsStore } from '@/stores/grokbots'
import { useHomeRoomsStore } from '@/stores/home-rooms'
import { homeChatTarget } from '@/lib/home-chat/address'
import type { HomeRow } from '@/stores/homes'

const AGENT: HomeRow = { address: 'alice-agent::local', workspaceId: 'p-agent', label: 'alice-agent' }
const OTHER_AGENT: HomeRow = { address: 'bob-agent::local', workspaceId: 'p-other', label: 'bob-agent' }
const PERSON: HomeRow = { kind: 'person', address: 'k2:owner::local', workspaceId: null, label: 'alice' }
const CHANNEL: HomeRow = { kind: 'channel', address: '42::local', workspaceId: null, label: 'general' }
const REMOTE: HomeRow = { address: 'bob-agent::bob.example', workspaceId: null, label: 'bob-agent' }
const AGENT_WS = { id: 'p-agent' }
const OTHER_WS = { id: 'p-other' }

/** Every row's selected state as the nav paints it, read together. */
function useSelected(): Record<string, boolean> {
  return {
    agent: useHomeRowOnScreen(AGENT, AGENT_WS),
    other: useHomeRowOnScreen(OTHER_AGENT, OTHER_WS),
    person: useHomeRowOnScreen(PERSON, null),
    channel: useHomeRowOnScreen(CHANNEL, null),
    remote: useHomeRowOnScreen(REMOTE, null),
  }
}

function lit(sel: Record<string, boolean>): string[] {
  return Object.keys(sel).filter((k) => sel[k])
}

/** A click on an agent row on the connected server (Sidebar's
 *  SingleProjectItem / openHomeRow): closes the chats, selects it. */
function clickAgent(projectId: string): void {
  closeGrokChat()
  closeHomeChat()
  useHomeRoomsStore.setState({ shown: null })
  useProjectsStore.setState({ activeProjectId: projectId })
}

function clickChatRow(row: HomeRow): void {
  const target = homeChatTarget(row)
  if (!target) throw new Error(`not a chat row: ${row.address}`)
  useHomeChatStore.getState().openChat(target)
}

beforeEach(() => {
  resetHomeChatForTests()
  useGrokBotsStore.setState({ open: null })
  useHomeRoomsStore.setState({ shown: null })
  useProjectsStore.setState({ activeProjectId: null })
})

afterEach(() => {
  cleanup()
})

describe('Home nav: one selected row', () => {
  it('a person picked after an agent: only the person is selected', () => {
    const { result } = renderHook(() => useSelected())
    act(() => clickAgent('p-agent'))
    expect(lit(result.current)).toEqual(['agent'])
    act(() => clickChatRow(PERSON))
    // The agent's workspace stays active behind the chat; its row must not light.
    expect(useProjectsStore.getState().activeProjectId).toBe('p-agent')
    expect(lit(result.current)).toEqual(['person'])
  })

  it('an agent picked after a person: only the agent is selected', () => {
    const { result } = renderHook(() => useSelected())
    act(() => clickAgent('p-agent'))
    act(() => clickChatRow(PERSON))
    expect(lit(result.current)).toEqual(['person'])
    act(() => clickAgent('p-other'))
    expect(lit(result.current)).toEqual(['other'])
    act(() => clickAgent('p-agent'))
    expect(lit(result.current)).toEqual(['agent'])
  })

  it('a channel covers the agent the same way, and a person after it moves the selection', () => {
    const { result } = renderHook(() => useSelected())
    act(() => clickAgent('p-agent'))
    act(() => clickChatRow(CHANNEL))
    expect(lit(result.current)).toEqual(['channel'])
    act(() => clickChatRow(PERSON))
    expect(lit(result.current)).toEqual(['person'])
    act(() => clickAgent('p-agent'))
    expect(lit(result.current)).toEqual(['agent'])
  })

  it('a person picked while another server’s room is on screen: only the person', () => {
    const { result } = renderHook(() => useSelected())
    act(() => {
      useProjectsStore.setState({ activeProjectId: 'p-agent' })
      useHomeRoomsStore.setState({ shown: REMOTE.address })
    })
    expect(lit(result.current)).toEqual(['remote'])
    act(() => {
      // As on Home: the chat takes the main area. Set directly so the room
      // stays recorded as shown, the case the rule itself must cover.
      useHomeChatStore.setState({ open: homeChatTarget(PERSON) })
    })
    expect(lit(result.current)).toEqual(['person'])
  })
})

describe('homeRowOnScreen', () => {
  const base: OnScreen = { activeProjectId: 'p-agent', shown: null, preview: true, chat: null, grok: null }

  it('a Grok Bot chat covers the agent row and a Home chat row', () => {
    const now: OnScreen = { ...base, chat: PERSON.address, grok: { hostKey: 'local', agentId: 'grok-1' } }
    expect(homeRowOnScreen(AGENT, AGENT_WS, now)).toBe(false)
    expect(homeRowOnScreen(PERSON, null, now)).toBe(false)
  })

  it('a Home chat covers another server’s room row', () => {
    expect(homeRowOnScreen(REMOTE, null, { ...base, shown: REMOTE.address })).toBe(true)
    expect(homeRowOnScreen(REMOTE, null, { ...base, shown: REMOTE.address, chat: PERSON.address })).toBe(false)
  })
})
