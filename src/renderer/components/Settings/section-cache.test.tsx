// @vitest-environment jsdom
//
// Settings sections revisited in the same window paint their last loaded
// data at once and refresh behind it: no loading card after the first
// visit, one read per visit, a failed refresh keeps what was there, and a
// switch to another server forgets it all.

import React from 'react'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen, waitFor } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({
  getCurrentWindow: () => ({ label: 'main', listen: async () => () => undefined }),
}))

const reads = vi.hoisted(() => ({
  tickets: vi.fn(),
  catalog: vi.fn(),
  agents: vi.fn(),
}))
vi.mock('@/lib/daemon-cli', async (orig) => ({
  ...(await orig<typeof import('@/lib/daemon-cli')>()),
  daemonCliGet: vi.fn(async (_scope: unknown, route: string) => {
    if (route === 'tickets/settings') return reads.tickets()
    throw new Error(`unexpected GET ${route}`)
  }),
}))
vi.mock('@/lib/context-stack', async (orig) => ({
  ...(await orig<typeof import('@/lib/context-stack')>()),
  fetchContextCatalog: reads.catalog,
}))
vi.mock('./sections/useActiveHostRole', () => ({
  useActiveHostRole: () => ({ role: { kind: 'checking' }, recheck: vi.fn() }),
}))
vi.mock('@/lib/federation', async (orig) => ({
  ...(await orig<typeof import('@/lib/federation')>()),
  listAllRemoteConnections: reads.agents,
}))

import { useConnectHostStore } from '@/stores/connect-host'
import { TicketsSection } from './sections/TicketsSection'
import { ContextCatalogSection } from './sections/ContextCatalogSection'
import { FederationOverview } from './sections/FederationOverview'
import { clearSectionCache, readSectionCache, writeSectionCache } from './section-cache'

const RULES = {
  ok: true,
  briefPolicy: 'require',
  assigneePolicy: 'warn',
  defaultAssignee: null,
  defaultAssigneeKnown: true,
  values: ['off', 'warn', 'require'],
  people: [{ value: 'owner', label: 'alex (owner)', role: 'owner', disabled: false }],
  canEdit: true,
}
const PACK = {
  id: 'user:weekly-review',
  path: '.k2/context/catalog/weekly-review.md',
  label: 'Weekly review',
  source: 'catalog:user:weekly-review',
  kind: 'static' as const,
  dir: '/home/alex/.k2/context/catalog/packs/weekly-review',
}
const CONN = {
  remote: true,
  address: 'ai::partner.k2.dev',
  host: 'partner.k2.dev',
  agent: 'ai',
  gone: false,
  sourceWorkspace: 'Corvina',
  sourcePath: '/srv/corvina',
}

type Case = {
  name: string
  read: ReturnType<typeof vi.fn>
  answer: unknown
  view: () => React.JSX.Element
  loading: () => HTMLElement | null
  shown: () => HTMLElement | null
}

const CASES: Case[] = [
  {
    name: 'Tickets',
    read: reads.tickets,
    answer: RULES,
    view: () => <TicketsSection />,
    loading: () => screen.queryByTestId('tickets-settings-loading'),
    shown: () => screen.queryByRole('button', { name: 'Require an HTML brief' }),
  },
  {
    name: 'Context Catalog',
    read: reads.catalog,
    answer: [PACK],
    view: () => <ContextCatalogSection />,
    loading: () => screen.queryByTestId('context-catalog-loading'),
    shown: () => screen.queryByText('Weekly review'),
  },
  {
    name: 'Connected Servers (agents on other servers)',
    read: reads.agents,
    answer: [CONN],
    view: () => <FederationOverview />,
    loading: () => screen.queryByText('Loading agents…'),
    shown: () => screen.queryByRole('button', { name: 'Remove ai::partner.k2.dev from Corvina' }),
  },
]

beforeEach(() => {
  useConnectHostStore.setState({ activeHost: 'local' })
  for (const c of CASES) {
    c.read.mockReset()
    c.read.mockImplementation(async () => c.answer)
  }
})
afterEach(() => {
  cleanup()
  clearSectionCache()
})

describe('a revisited Settings section', () => {
  for (const c of CASES) {
    it(`${c.name}: the first visit loads; a revisit paints the data at once and still reads once more`, async () => {
      const first = render(c.view())
      expect(c.loading()).not.toBeNull()
      await waitFor(() => expect(c.shown()).not.toBeNull())
      expect(c.read).toHaveBeenCalledTimes(1)
      first.unmount()

      // The next answer is held, so what shows is the remembered data.
      let answer: (v: unknown) => void = () => undefined
      c.read.mockImplementation(() => new Promise((r) => (answer = r)))
      render(c.view())
      expect(c.loading()).toBeNull()
      expect(c.shown()).not.toBeNull()
      await waitFor(() => expect(c.read).toHaveBeenCalledTimes(2))
      // While the refresh is out, still no loading card.
      expect(c.loading()).toBeNull()
      answer(c.answer)
      await waitFor(() => expect(c.shown()).not.toBeNull())
      expect(c.read).toHaveBeenCalledTimes(2)
    })
  }

  it('a failed refresh keeps the remembered data for the next visit', async () => {
    const first = render(<ContextCatalogSection />)
    await waitFor(() => expect(screen.queryByText('Weekly review')).not.toBeNull())
    first.unmount()
    reads.catalog.mockImplementation(async () => {
      throw new Error('offline')
    })
    const second = render(<ContextCatalogSection />)
    await waitFor(() => expect(reads.catalog).toHaveBeenCalledTimes(2))
    expect(screen.queryByText('Weekly review')).not.toBeNull()
    second.unmount()
    render(<ContextCatalogSection />)
    expect(screen.queryByTestId('context-catalog-loading')).toBeNull()
    expect(screen.queryByText('Weekly review')).not.toBeNull()
  })
})

describe('the section cache and the window’s server', () => {
  it('a switch to another server forgets every section', async () => {
    const first = render(<TicketsSection />)
    await waitFor(() => expect(screen.queryByRole('button', { name: 'Require an HTML brief' })).not.toBeNull())
    first.unmount()
    writeSectionCache('context-catalog', [PACK])
    expect(readSectionCache('tickets')).toBeDefined()

    useConnectHostStore.setState({
      activeHost: { id: 'partner', label: 'partner', hostname: 'partner.k2.dev', port: 443, secure: true, token: 't', remember: false } as never,
    })
    expect(readSectionCache('tickets')).toBeUndefined()
    expect(readSectionCache('context-catalog')).toBeUndefined()
    // Back on this computer, the old entries are gone too: the switch cleared them.
    useConnectHostStore.setState({ activeHost: 'local' })
    expect(readSectionCache('tickets')).toBeUndefined()
    render(<TicketsSection />)
    expect(screen.queryByTestId('tickets-settings-loading')).not.toBeNull()
  })
})
