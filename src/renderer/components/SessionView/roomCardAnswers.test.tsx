// @vitest-environment jsdom
// 0.47.0: answering a Thread card from another server's agent in a Home
// room goes to THAT server. A Postal friend request's "Type their code"
// posts `postal/decide` (with the code) to the room's server, then the
// card's Allow (`thread/answer`) — once refused before any request left
// ("Remote room: postal/decide is not something a room sends to …").
// A card step a room still doesn't send (the PIN card's site visibility)
// says "Answer this on B" with an Open link, never a raw refusal.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
const opened = vi.hoisted(() => ({ hosts: [] as string[] }))
vi.mock('@/components/Home/room/RoomFailure', () => ({
  roomFailureActions: (hostKey: string) => ({
    retry: () => undefined,
    signIn: () => undefined,
    openServer: () => {
      opened.hosts.push(hostKey)
    },
  }),
}))

import { ChoiceCard } from './ChoiceCard'
import { threadItemsFromSnapshot, type OverlayChoice } from './overlayThread'
import { permissionCardActions } from './permissionCardView'
import { permissionDoc } from './permissionCard.fixtures'
import { RoomWriteRefusedError, remoteRoomScope, scopeForHost, __resetServerScopesForTests } from '@/kessel/server-scope'
import { daemonCliPost } from '@/lib/daemon-cli'
import { daemonErrorText } from '@/lib/daemon-error'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'

const NSI: ConnectHost = {
  id: 'id-nsi',
  label: 'nsi.k2.dev',
  hostname: '127.0.0.1',
  port: 59_997,
  secure: false,
  token: 'tok-nsi',
  remember: false,
  lastConnectedAt: null,
}

const NOW = 1761062000

interface Sent {
  port: string
  route: string
  token: string | null
  body: Record<string, unknown> | null
}

let sent: Sent[] = []

beforeEach(() => {
  __resetServerScopesForTests()
  useConnectHostStore.setState({ hosts: [NSI], activeHost: 'local' } as never)
  sent = []
  opened.hosts = []
  vi.stubGlobal(
    'fetch',
    vi.fn(async (input: unknown, init?: RequestInit) => {
      const url = new URL(String(input))
      const route = url.pathname.replace(/^\/cli\//, '')
      const body = typeof init?.body === 'string' ? (JSON.parse(init.body) as Record<string, unknown>) : null
      sent.push({ port: url.port, route, token: url.searchParams.get('token'), body })
      const answer: Record<string, unknown> =
        route === 'postal/code'
          ? { ok: true, code: '482 913' }
          : route === 'postal/friends'
            ? { ok: true, state: 'on', handle: null, friends: [] }
            : { ok: true }
      return new Response(JSON.stringify(answer), { status: 200 })
    }),
  )
})

afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

function choiceOf(doc: Record<string, unknown>): OverlayChoice {
  const snap = threadItemsFromSnapshot({ conversation_id: 'c', items: [{ collection: 'thread', seq: 412, id: doc.id, doc }] })
  const c = snap.items[0]?.doc.choice
  if (!c) throw new Error('no choice on the doc')
  return c
}

/** A permission card in a usable remote room on nsi.k2.dev, with the real
 *  actions on the room's scope (the desktop Thread pane's wiring). */
function drawInRoom(view: Record<string, unknown>): void {
  const room = remoteRoomScope(scopeForHost(NSI))
  const c = choiceOf(permissionDoc({ view }))
  render(
    <ChoiceCard
      options={c.options}
      allowCustom={c.allow_custom}
      status={c.status}
      answer={c.answer}
      expiresAt={c.expiresAt}
      nowSec={NOW}
      resultMessage={c.resultMessage}
      permission={c.permission}
      permissionActions={permissionCardActions(room, 'billing', 'tc_7f3a2c90')}
      from="billing"
      onPick={() => {
        throw new Error('a permission card never answers through onPick')
      }}
    />,
  )
}

const POSTAL_CODE_CARD = {
  action: 'postal.pair.accept',
  values: [
    { key: 'workspace', value: 'billing' },
    { key: 'id', value: 'f-9' },
    { key: 'pairing', value: 'code' },
  ],
}

describe('a Postal friend request card answered in a remote Home room (0.47.0)', () => {
  it('sends postal/decide with the typed code to the room’s server, then Allow', async () => {
    drawInRoom(POSTAL_CODE_CARD)
    fireEvent.click(screen.getByTestId('permission-allow'))
    await waitFor(() => expect(screen.getByTestId('postal-code-mine').textContent).toBe('482 913'))
    fireEvent.change(screen.getByTestId('postal-code-input'), { target: { value: '731 064' } })
    fireEvent.click(screen.getByTestId('postal-code-accept'))
    await waitFor(() => expect(sent.map((s) => s.route)).toContain('thread/answer'))
    expect(screen.queryByTestId('postal-code-error')).toBeNull()

    const decide = sent.filter((s) => s.route === 'postal/decide')
    expect(decide).toEqual([
      {
        port: String(NSI.port),
        route: 'postal/decide',
        token: 'tok-nsi',
        body: { workspace: 'billing', id: 'f-9', decision: 'accept', code: '731064' },
      },
    ])
    const answer = sent.find((s) => s.route === 'thread/answer')
    if (!answer) throw new Error('no thread/answer was sent')
    expect(answer.port).toBe(String(NSI.port))
    expect(answer.body?.answer).toBe('Allow')
    // The decide went before the Allow; every request went to nsi only.
    expect(sent.findIndex((s) => s.route === 'postal/decide')).toBeLessThan(sent.findIndex((s) => s.route === 'thread/answer'))
    expect(new Set(sent.map((s) => s.port))).toEqual(new Set([String(NSI.port)]))
  })
})

describe('a card step a room does not send says where to answer it', () => {
  it('the PIN card in a room: "Answer this on nsi.k2.dev" with Open, no PIN form, Deny still there', async () => {
    drawInRoom({ action: 'publish.pin', values: [{ key: 'label', value: 'shop' }] })
    expect(screen.getByTestId('card-answer-on-server').textContent).toContain('Answer this on nsi.k2.dev.')
    expect(screen.queryByTestId('permission-allow')).toBeNull()
    expect(screen.getByTestId('permission-deny').textContent).toBe('Deny')
    fireEvent.click(screen.getByTestId('card-answer-on-server-open'))
    await waitFor(() => expect(opened.hosts).toEqual([scopeForHost(NSI).hostKey]))
    expect(sent).toEqual([])
  })

  it('a refusal that still reaches a card reads in plain words, not the raw refusal', async () => {
    const room = remoteRoomScope(scopeForHost(NSI))
    const err = await daemonCliPost(room, 'projects/delete', { id: 'p' }).then(
      () => {
        throw new Error('projects/delete went out from a room')
      },
      (e: unknown) => e,
    )
    expect(err).toBeInstanceOf(RoomWriteRefusedError)
    const words = daemonErrorText(err)
    expect(words).toContain('Answer this on')
    expect(words).not.toContain('is not something a room sends')
    expect(sent).toEqual([])
  })
})
