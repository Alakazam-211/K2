// @vitest-environment jsdom

// Permission card tiers (prd-permission-card-tiers-v1 §8.2, K2 Design's
// notes 1, 2, 5): with `/boot-status` listing `card-tiers-v1`, Settings →
// Access → Permission Cards draws "Two kinds of card" (general first, then
// the admin switch under its new name) and the card answer record, and an
// agent's Permissions tab draws "Let this agent ask its person" above "Let
// this agent ask for admin permission". Without the key, exactly today's rows.
// The daemon is a route table: every switch is one exact write.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, waitFor, fireEvent, cleanup, act, within } from '@testing-library/react'

const h = vi.hoisted(() => ({
  get: vi.fn(),
  post: vi.fn(),
  role: vi.fn(),
  boot: vi.fn(),
  syncHandlers: [] as Array<(e: { payload: unknown }) => void>,
}))

vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet: h.get, daemonCliPost: h.post }))
vi.mock('@/components/Presence/PresenceKickButton', () => ({ fetchViewerRole: h.role }))
vi.mock('@/lib/page-selection', () => ({ openOnAgentsPage: vi.fn() }))
vi.mock('@/lib/host-ops', async (orig) => ({ ...(await orig<typeof import('@/lib/host-ops')>()), hostBootStatus: h.boot }))
// The re-read of /boot-status: the window's server, without Tauri.
vi.mock('@/kessel/server-scope', async (orig) => {
  const real = await orig<typeof import('@/kessel/server-scope')>()
  const scope = { id: 'primary', isPrimary: true, hostKey: 'local', isRemote: false, creds: async () => ({ token: null }), httpBase: async () => 'http://127.0.0.1:1' }
  return { ...real, primaryScope: () => scope }
})
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => {}),
  listen: vi.fn(async (name: string, fn: (e: { payload: unknown }) => void) => {
    if (name === 'sync:settings') h.syncHandlers.push(fn)
    return () => {
      h.syncHandlers = h.syncHandlers.filter((x) => x !== fn)
    }
  }),
}))

import { AgentPermissionCardsRow, PermissionAsksProvider, PermissionCardsSection } from './PermissionCardsSection'
import { chainCheckText } from './CardTiersRows'
import { cardTiersOn, isCardTiersSync, parseCardAnswers, parseCardsAgents, parseChainCheck } from './card-tiers-api'
import { __resetServerScopesForTests, noteServerVersion } from '@/kessel/server-scope'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { useConnectHostStore } from '@/stores/connect-host'
import { useProjectsStore } from '@/stores/projects'

type Daemon = {
  permissionCards: boolean
  generalCards: boolean
  agents: Array<{ workspace: string; handle: string; name: string; general: boolean; admin: boolean }>
  answers: Array<Record<string, unknown>>
  verify: Array<Record<string, unknown>>
}
let daemon: Daemon

function row(seq: number, over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    seq,
    schema: 1,
    row_id: `ca_${seq}`,
    event: 'answered',
    at: 1764000000 + seq,
    tier: 'general',
    kind: 'choose',
    action: null,
    asked_by_kind: 'agent',
    asked_by_workspace_id: 'p-billing',
    approver_kind: 'login',
    approver_id: 'u_1',
    approver_name: 'dana',
    approver_role: 'admin',
    surface: 'desktop',
    place: 'thread',
    decision: 'answered',
    outcome: 'none',
    ...over,
  }
}

function tiersOn(on: boolean): void {
  noteServerVersion('local', '0.46.19', on ? ['card-tiers-v1', 'cards-general-v1', 'card-answers-v1', 'permission-cards-v1'] : ['permission-cards-v1'])
}

function emitSync(payload: unknown): void {
  act(() => {
    for (const fn of h.syncHandlers) fn({ payload })
  })
}

function calls(route: string): unknown[][] {
  return [...h.get.mock.calls, ...h.post.mock.calls].filter((c) => c[1] === route)
}

beforeEach(() => {
  vi.clearAllMocks()
  h.syncHandlers = []
  __resetServerScopesForTests()
  useConnectHostStore.setState({ activeHost: 'local', serverVersion: null })
  useProjectsStore.setState({
    projects: [
      { id: 'p-billing', handle: 'billing', name: 'Billing', path: '/w/billing', workspaces: [] },
      { id: 'p-ops', handle: 'ops', name: 'Ops', path: '/w/ops', workspaces: [] },
    ],
  } as never)
  daemon = {
    permissionCards: false,
    generalCards: true,
    agents: [
      { workspace: 'p-billing', handle: 'billing', name: 'Billing', general: true, admin: false },
      { workspace: 'p-ops', handle: 'ops', name: 'Ops', general: true, admin: false },
    ],
    answers: [],
    verify: [{ kind: 'ok', rows: 0, total: 0, broken_at: null, missing_writes: 0, last_anchor_seq: null, unanchored_rows: 0, anchors: 'none', resume_after_seq: null }],
  }
  h.role.mockResolvedValue('owner')
  h.boot.mockResolvedValue(null)
  h.get.mockImplementation(async (_scope: unknown, route: string, params?: Record<string, unknown>) => {
    if (route === 'settings/get') return { permissionCards: daemon.permissionCards, generalCards: daemon.generalCards, cardTiers: true }
    if (route === 'cards/agents') {
      const agents = params?.workspace ? daemon.agents.filter((a) => a.workspace === params.workspace) : daemon.agents
      return { agents, cardTiers: true, generalCards: daemon.generalCards, permissionCards: daemon.permissionCards }
    }
    if (route === 'cards/answers') {
      const after = Number(params?.after_seq ?? 0)
      const rows = daemon.answers.filter((r) => (r.seq as number) > after && (!params?.tier || r.tier === params.tier))
      return { rows, next_after_seq: rows.length ? rows[rows.length - 1].seq : after }
    }
    if (route === 'cards/answers/verify') {
      const next = daemon.verify.shift()
      if (!next) throw new Error('verify asked more often than the test expects')
      return next
    }
    if (route === 'permission/agents') {
      const agents = daemon.agents
        .filter((a) => !params?.workspace || a.workspace === params.workspace)
        .map((a) => ({ workspace: a.workspace, handle: a.handle, name: a.name, on: a.admin }))
      return { agents, recent: [] }
    }
    if (route === 'permission/pending') return { requests: [] }
    if (route === 'users') return { users: [] }
    throw new Error(`unexpected GET ${route}`)
  })
  h.post.mockImplementation(async (_scope: unknown, route: string, body: Record<string, unknown>) => {
    if (route === 'settings/update') {
      if ('generalCards' in body) {
        daemon.generalCards = body.generalCards as boolean
        return { generalCards: daemon.generalCards }
      }
      daemon.permissionCards = body.permissionCards as boolean
      return { permissionCards: daemon.permissionCards }
    }
    if (route === 'agent-access/set') {
      const a = daemon.agents.find((x) => x.workspace === body.workspace)
      if (!a) throw new DaemonHttpError('no workspace', 404, 'workspace_not_found')
      if (body.toggle === 'general_cards') {
        a.general = body.value as boolean
        return { ok: true, workspace: a.handle, toggle: 'general_cards', agentsCanAskPerson: a.general }
      }
      a.admin = body.value as boolean
      return { ok: true, workspace: a.handle, toggle: 'permission_cards', agentsCanRequestPermissions: a.admin }
    }
    throw new Error(`unexpected POST ${route}`)
  })
})

afterEach(() => {
  cleanup()
  __resetServerScopesForTests()
})

describe('the gate', () => {
  it('only what the server reported counts: unchecked, and checked without the key, read off', () => {
    expect(cardTiersOn()).toBe(false)
    tiersOn(false)
    expect(cardTiersOn()).toBe(false)
    tiersOn(true)
    expect(cardTiersOn()).toBe(true)
  })

  it('tiers frames: the build switch, the general switch', () => {
    expect(isCardTiersSync({ cardTiers: true, generalCards: true, feature: 'card-tiers-v1', rehandshake: true })).toBe(true)
    expect(isCardTiersSync({ generalCards: 'agent', workspace: 'p-ops' })).toBe(true)
    expect(isCardTiersSync({ permissionCards: true })).toBe(false)
    expect(isCardTiersSync(null)).toBe(false)
  })

  it('without the key the page is today’s: no general row, no record, nothing from /cli/cards/', async () => {
    tiersOn(false)
    render(<PermissionCardsSection />)
    await screen.findByRole('switch', { name: 'Let agents ask with permission cards' })
    expect(screen.queryByText('Two kinds of card')).toBeNull()
    expect(screen.queryByRole('switch', { name: 'Agents can ask their person' })).toBeNull()
    expect(screen.queryByTestId('card-answer-record')).toBeNull()
    expect(h.get.mock.calls.filter((c) => String(c[1]).startsWith('cards/'))).toEqual([])
  })

  it('a tiers frame re-reads /boot-status and the page follows it', async () => {
    tiersOn(false)
    h.boot.mockResolvedValue({ phase: 'ready', view: 'full', version: '0.46.19', features: ['card-tiers-v1', 'cards-general-v1', 'card-answers-v1'] })
    render(<PermissionCardsSection />)
    await screen.findByRole('switch', { name: 'Let agents ask with permission cards' })
    await waitFor(() => expect(h.syncHandlers.length).toBeGreaterThan(0))
    emitSync({ cardTiers: true, generalCards: true, feature: 'card-tiers-v1', rehandshake: true })
    await screen.findByText('Two kinds of card')
    expect(h.boot).toHaveBeenCalled()
  })
})

describe('Settings → Access → Permission Cards with two kinds of card', () => {
  beforeEach(() => tiersOn(true))

  it('one group, general row first, then the admin switch under its new name', async () => {
    render(<PermissionCardsSection />)
    const general = await screen.findByRole('switch', { name: 'Agents can ask their person' })
    await waitFor(() => expect(general.getAttribute('aria-checked')).toBe('true'))
    expect(screen.getByText('Two kinds of card')).toBeTruthy()
    expect(screen.getByText('Choices, secrets and similar questions about your own things.')).toBeTruthy()
    const admin = screen.getByRole('switch', { name: 'Admin permission cards' })
    expect(general.compareDocumentPosition(admin) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(screen.queryByRole('switch', { name: 'Let agents ask with permission cards' })).toBeNull()
    // Copy rule: signatures are not in the general tier in this build.
    expect(document.body.textContent).not.toMatch(/signature/i)
    expect(document.body.textContent).not.toMatch(/tamper-proof/i)
  })

  it('the owner turns general off: one settings/update {generalCards:false}; admin untouched', async () => {
    render(<PermissionCardsSection />)
    const general = await screen.findByRole('switch', { name: 'Agents can ask their person' })
    await waitFor(() => expect((general as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(general)
    await waitFor(() => expect(h.post).toHaveBeenCalledWith(expect.anything(), 'settings/update', { generalCards: false }))
    expect(calls('settings/update')).toHaveLength(1)
    await screen.findByTestId('card-tiers-general-server-off')
    expect(screen.getByRole('switch', { name: 'Agents can ask their person' }).getAttribute('aria-checked')).toBe('false')
  })

  it('a refused general write rolls back and shows the server’s reason', async () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {})
    h.post.mockRejectedValueOnce(new DaemonHttpError('updating "generalCards" requires the Owner role', 403, null))
    render(<PermissionCardsSection />)
    const general = await screen.findByRole('switch', { name: 'Agents can ask their person' })
    await waitFor(() => expect((general as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(general)
    const rowEl = screen.getByTestId('card-tiers-general-server')
    await waitFor(() => expect(rowEl.querySelector('[data-save-error]')?.textContent).toContain('requires the Owner role'))
    expect(screen.getByRole('switch', { name: 'Agents can ask their person' }).getAttribute('aria-checked')).toBe('true')
    spy.mockRestore()
  })

  it('an admin sees the general switch read-only', async () => {
    h.role.mockResolvedValue('admin')
    render(<PermissionCardsSection />)
    const general = await screen.findByRole('switch', { name: 'Agents can ask their person' })
    await waitFor(() => expect(general.getAttribute('aria-checked')).toBe('true'))
    expect((general as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(general)
    expect(calls('settings/update')).toEqual([])
  })

  it('the record: newest first, with when, agent, kind, tier tag, who answered, the answer and where', async () => {
    daemon.answers = [
      row(1),
      row(2, { tier: 'admin', kind: 'permission', action: 'compute.use', decision: 'approved', approver_kind: 'owner_token', approver_name: null, approver_id: 'owner', place: 'waiting_list', surface: 'desktop', asked_by_workspace_id: 'p-ops' }),
    ]
    render(<PermissionCardsSection />)
    const record = await screen.findByTestId('card-answer-record')
    expect(within(record).getByText('Card answer record')).toBeTruthy()
    const first = await screen.findByTestId('card-answer-ca_2')
    const second = screen.getByTestId('card-answer-ca_1')
    expect(first.compareDocumentPosition(second) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(first.textContent).toContain('Permission: compute.use · Allowed')
    expect(first.textContent).toContain('Ops asked')
    // The owner's token has no name: the role word, lower case like the line.
    expect(first.textContent).toContain('answered by the owner')
    expect(first.textContent).not.toContain('Owner')
    // Each row carries its place in the record, the number a broken check names.
    expect(within(first).getByTestId('card-answer-row-number').textContent).toBe('#2')
    expect(within(second).getByTestId('card-answer-row-number').textContent).toBe('#1')
    // The number and the time each have their own right-aligned slot (spacing
    // tokens, tabular digits), so the numbers form one column down the list.
    const num = within(first).getByTestId('card-answer-row-number')
    const time = first.querySelector('time')!
    expect(num.className).toMatch(/\bw-12\b/)
    expect(time.className).toMatch(/\bmin-w-36\b/)
    for (const el of [num, time]) {
      expect(el.className).toContain('tabular-nums')
      expect(el.className).toContain('text-right')
    }
    expect(num.compareDocumentPosition(time) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(first.textContent).toContain('Waiting on you, desktop')
    expect(within(first).getByText('Admin')).toBeTruthy()
    expect(second.textContent).toContain('Choice · Answered')
    expect(second.textContent).toContain('Billing asked')
    expect(second.textContent).toContain('dana')
    expect(second.textContent).toContain('Thread, desktop')
    expect(within(second).getByText('General')).toBeTruthy()
    // A list of rows the reader can name; the tier is a word on the shared
    // Tag, Admin neutral (a kind of card, not an alarm).
    expect(within(record).getByRole('list', { name: 'Card answer record, newest first' })).toBeTruthy()
    expect(within(first).getByText('Admin').getAttribute('data-tone')).toBe('neutral')
    expect(within(second).getByText('General').getAttribute('data-tone')).toBe('muted')
    expect(first.querySelector('time')?.getAttribute('datetime')).toBe(new Date((1764000000 + 2) * 1000).toISOString())
    expect(screen.getByRole('radiogroup', { name: 'Which cards to show' })).toBeTruthy()
  })

  it('the filter asks the daemon for one tier', async () => {
    daemon.answers = [row(1), row(2, { tier: 'admin', kind: 'permission', action: 'compute.use', decision: 'denied' })]
    render(<PermissionCardsSection />)
    await screen.findByTestId('card-answer-ca_2')
    fireEvent.click(screen.getByTestId('card-answers-filter-admin'))
    await waitFor(() => expect(screen.queryByTestId('card-answer-ca_1')).toBeNull())
    expect(screen.getByTestId('card-answer-ca_2')).toBeTruthy()
    expect(h.get).toHaveBeenCalledWith(expect.anything(), 'cards/answers', expect.objectContaining({ tier: 'admin', after_seq: 0 }))
  })

  it('the record loads while admin cards are off (it lives outside /cli/permission/)', async () => {
    daemon.permissionCards = false
    daemon.answers = [row(1)]
    render(<PermissionCardsSection />)
    await screen.findByTestId('card-answer-ca_1')
    expect(h.get.mock.calls.filter((c) => String(c[1]).startsWith('permission/'))).toEqual([])
  })

  it('a refused read is a loud error, not an empty record', async () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {})
    const base = h.get.getMockImplementation()
    h.get.mockImplementation(async (s: unknown, route: string, p?: Record<string, unknown>) => {
      if (route === 'cards/answers') throw new DaemonHttpError('people only', 403, 'cards_people_only')
      return base?.(s, route, p)
    })
    render(<PermissionCardsSection />)
    const err = await screen.findByTestId('card-answers-error')
    expect(err.textContent).toContain('people only')
    spy.mockRestore()
  })

  it('Check the record: ok, with the unanchored rows counted, in a Callout', async () => {
    daemon.answers = [row(1)]
    daemon.verify = [{ kind: 'ok', rows: 12, total: 12, broken_at: null, missing_writes: 0, last_anchor_seq: 9, unanchored_rows: 3, anchors: 'checked', resume_after_seq: null }]
    render(<PermissionCardsSection />)
    await screen.findByTestId('card-answer-ca_1')
    fireEvent.click(screen.getByRole('button', { name: 'Check the record' }))
    const out = await screen.findByTestId('card-answers-check')
    expect(out.textContent).toContain('The record checks out: 12 rows')
    expect(out.textContent).toContain('3 rows are newer than the last vault anchor, so they are self-reported.')
    expect(out.getAttribute('role')).toBe('status')
  })

  it('Check the record on an empty record: the result above the empty state', async () => {
    render(<PermissionCardsSection />)
    await screen.findByTestId('card-answers-empty')
    fireEvent.click(screen.getByRole('button', { name: 'Check the record' }))
    const out = await screen.findByTestId('card-answers-check')
    const empty = screen.getByTestId('card-answers-empty')
    expect(out.compareDocumentPosition(empty) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
  })

  it('the page words cover both kinds of card and name the Permissions tab', async () => {
    daemon.permissionCards = true
    daemon.agents[0].admin = true
    render(<PermissionCardsSection />)
    const blurb = screen.getByTestId('permission-cards-blurb')
    await waitFor(() => expect(blurb.textContent).toContain('ask its own person something'))
    expect(blurb.textContent).toContain('ask an owner or admin for a setting')
    const agents = await screen.findByTestId('permission-agent-billing-state')
    expect(agents.textContent).toContain('Can ask for admin permission')
    expect(screen.getByTestId('permission-agent-ops-state').textContent).toContain('Asks for admin permission in its own words')
    expect(screen.getByRole('switch', { name: 'Billing can ask for admin permission' })).toBeTruthy()
    expect(document.body.textContent).toContain('The same switch is on each agent’s Permissions tab.')
    expect(document.body.textContent).not.toContain('Agent tab')
    expect(document.body.textContent).not.toContain('Can ask with a card')
  })

  it('Check the record goes on from where an incomplete check stopped, then names the first broken row', async () => {
    daemon.answers = [row(1)]
    daemon.verify = [
      { kind: 'incomplete', rows: 10000, total: 15000, broken_at: null, missing_writes: 0, last_anchor_seq: null, unanchored_rows: 0, anchors: 'checked', resume_after_seq: 10000 },
      { kind: 'broken', rows: 14000, total: 15000, broken_at: 12345, missing_writes: 0, last_anchor_seq: 12000, unanchored_rows: 0, anchors: 'checked', resume_after_seq: null },
    ]
    render(<PermissionCardsSection />)
    await screen.findByTestId('card-answer-ca_1')
    fireEvent.click(screen.getByRole('button', { name: 'Check the record' }))
    const out = await screen.findByTestId('card-answers-check')
    expect(out.textContent).toContain('broken at row 12345')
    // A broken record is announced at once; a passing check is a status.
    expect(out.getAttribute('role')).toBe('alert')
    // The result sits above the list, under the heading, never inside it.
    const list = screen.getByRole('list', { name: 'Card answer record, newest first' })
    expect(list.contains(out)).toBe(false)
    expect(out.compareDocumentPosition(list) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(h.get).toHaveBeenCalledWith(expect.anything(), 'cards/answers/verify', { after_seq: 10000 })
  })

  it('"Waiting on you" rows wear the Admin tag', async () => {
    daemon.permissionCards = true
    const base = h.get.getMockImplementation()
    h.get.mockImplementation(async (sc: unknown, route: string, p?: Record<string, unknown>) => {
      if (route === 'permission/pending') {
        return {
          requests: [
            { requestId: 'pr_1', addr: 'billing', cardId: 'tc_1', action: 'compute.use', setting: 'Allow compute nodes', whatChanges: 'Let billing run jobs.', agent: 'billing', floor: 'admin', proof: { kind: 'click' }, createdAt: 1761060000, expiresAt: 1761319200 },
          ],
        }
      }
      return base?.(sc, route, p)
    })
    render(<PermissionCardsSection />)
    const pending = await screen.findByTestId('permission-pending-pr_1')
    expect(within(pending).getByTestId('permission-pending-admin-tag').textContent).toBe('Admin')
    expect(within(pending).getByTestId('permission-pending-admin-tag').getAttribute('data-tone')).toBe('neutral')
  })

  it('a member sees no record', async () => {
    h.role.mockResolvedValue('member')
    render(<PermissionCardsSection />)
    await screen.findByRole('switch', { name: 'Agents can ask their person' })
    await waitFor(() => expect(h.role).toHaveBeenCalled())
    expect(screen.queryByTestId('card-answer-record')).toBeNull()
    expect(h.get.mock.calls.filter((c) => c[1] === 'cards/answers')).toEqual([])
  })
})

describe('an agent’s Permissions tab with two kinds of card', () => {
  beforeEach(() => tiersOn(true))

  function Tab({ id = 'p-billing', handle = 'billing' }: { id?: string; handle?: string }): React.JSX.Element {
    return (
      <PermissionAsksProvider project={{ id, handle }}>
        <AgentPermissionCardsRow project={{ id }} />
      </PermissionAsksProvider>
    )
  }

  it('"Let this agent ask its person" first; admin row hidden while admin cards are off; one write flips general', async () => {
    render(<Tab />)
    const sw = await screen.findByRole('switch', { name: 'Let this agent ask its person' })
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    expect(sw.getAttribute('aria-checked')).toBe('true')
    expect(screen.getByText('Choices, secrets and similar questions about its person’s own things.')).toBeTruthy()
    expect(h.get).toHaveBeenCalledWith(expect.anything(), 'cards/agents', { workspace: 'p-billing' })
    expect(screen.queryByRole('switch', { name: 'Let this agent ask for admin permission' })).toBeNull()
    fireEvent.click(sw)
    await waitFor(() =>
      expect(h.post).toHaveBeenCalledWith(expect.anything(), 'agent-access/set', { toggle: 'general_cards', workspace: 'p-billing', value: false }),
    )
    await waitFor(() => expect(screen.getByRole('switch', { name: 'Let this agent ask its person' }).getAttribute('aria-checked')).toBe('false'))
  })

  it('with admin cards on, both rows, general above "Let this agent ask for admin permission"', async () => {
    daemon.permissionCards = true
    render(<Tab />)
    const general = await screen.findByRole('switch', { name: 'Let this agent ask its person' })
    const admin = await screen.findByRole('switch', { name: 'Let this agent ask for admin permission' })
    expect(general.compareDocumentPosition(admin) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(screen.queryByRole('switch', { name: 'Let this agent ask for permission' })).toBeNull()
    expect(document.body.textContent).not.toContain('…')
  })

  it('says so when the server’s general switch is off', async () => {
    daemon.generalCards = false
    render(<Tab />)
    await screen.findByTestId('agent-general-cards-server-off')
  })

  it('a refused write rolls back and shows the hint', async () => {
    const spy = vi.spyOn(console, 'error').mockImplementation(() => {})
    h.post.mockRejectedValueOnce(new DaemonHttpError('only the owner or an admin login may change agent access', 403, 'forbidden'))
    render(<Tab />)
    const sw = await screen.findByRole('switch', { name: 'Let this agent ask its person' })
    await waitFor(() => expect((sw as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(sw)
    await screen.findByTestId('agent-general-cards-error')
    expect(screen.getByTestId('agent-general-cards-error').textContent).toContain('only the owner or an admin login may change agent access')
    expect(screen.getByRole('switch', { name: 'Let this agent ask its person' }).getAttribute('aria-checked')).toBe('true')
    spy.mockRestore()
  })

  it('a member sees neither row, and nothing from /cli/cards/ is called', async () => {
    h.role.mockResolvedValue('member')
    daemon.permissionCards = true
    render(<Tab />)
    await waitFor(() => expect(h.role).toHaveBeenCalled())
    await waitFor(() => expect(h.get).toHaveBeenCalledWith(expect.anything(), 'settings/get'))
    expect(screen.queryByRole('switch', { name: 'Let this agent ask its person' })).toBeNull()
    expect(screen.queryByRole('switch', { name: 'Let this agent ask for admin permission' })).toBeNull()
    expect(h.get.mock.calls.filter((c) => String(c[1]).startsWith('cards/'))).toEqual([])
  })
})

describe('parsers', () => {
  it('cards/agents: a missing list throws; a malformed row is dropped', () => {
    expect(() => parseCardsAgents({})).toThrow(/agents/)
    const v = parseCardsAgents({ agents: [{ workspace: 'p', handle: 'h', name: 'H', general: true, admin: false }, { workspace: 'x' }], cardTiers: true, generalCards: false, permissionCards: true })
    expect(v).toEqual({ agents: [{ workspace: 'p', handle: 'h', name: 'H', general: true, admin: false }], cardTiers: true, generalCards: false, permissionCards: true })
  })

  it('cards/answers: snake_case columns; a missing list throws', () => {
    expect(() => parseCardAnswers({ next_after_seq: 3 })).toThrow(/rows/)
    const v = parseCardAnswers({ rows: [row(7)], next_after_seq: 7 })
    expect(v.nextAfterSeq).toBe(7)
    expect(v.rows[0]).toMatchObject({ seq: 7, rowId: 'ca_7', tier: 'general', kind: 'choose', approverName: 'dana', place: 'thread' })
  })

  it('verify: an unknown kind throws (never read as ok)', () => {
    expect(() => parseChainCheck({ kind: 'fine' })).toThrow(/kind/)
    expect(chainCheckText(parseChainCheck({ kind: 'anchor_mismatch', broken_at: 40, rows: 50, total: 50 })).tone).toBe('error')
    expect(chainCheckText(parseChainCheck({ kind: 'truncated', rows: 5, total: 5 })).tone).toBe('error')
    expect(chainCheckText(parseChainCheck({ kind: 'ok', rows: 1, total: 1, missing_writes: 2, anchors: 'checked' })).text).toContain('2 answers could not be written')
    expect(chainCheckText(parseChainCheck({ kind: 'anchors_broken', rows: 0, total: 3 })).tone).toBe('error')
  })

  it('verify: ok without the vault anchors never reads as a plain pass (F4)', () => {
    const locked = chainCheckText(parseChainCheck({ kind: 'ok', rows: 3, total: 3, anchors: 'unavailable' }))
    expect(locked.tone).toBe('warn')
    expect(locked.text).toContain('Checked without the vault anchors')
    expect(locked.text).not.toContain('checks out')
    expect(chainCheckText(parseChainCheck({ kind: 'ok', rows: 3, total: 3, anchors: 'none' })).text).toContain('none has been saved yet')
    expect(chainCheckText(parseChainCheck({ kind: 'ok', rows: 3, total: 3, anchors: 'checked' })).tone).toBe('ok')
  })
})
