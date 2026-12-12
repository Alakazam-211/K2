// @vitest-environment jsdom
//
// The one Connections picker (0.46.1, eval-connections-pickers-v1 b):
// This server, then each paired server, in the daemon's order; search over
// name, handle and server (every token); ↑/↓ + Enter; offline servers greyed
// with a Retry that asks that server only; the re-pair hint inline; agents
// already connected shown checked and not pickable; the picker stays open
// after an add and its row turns checked; errors in the footer; Esc
// closes; federation off and an older daemon (no peer-rosters) both say
// what is true. The real `lib/federation` runs against a stub
// `daemonCliGet`, so the wire shape is exercised too.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { useMemo, useState } from 'react'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({
  emit: vi.fn(async () => undefined),
  listen: vi.fn(async () => () => undefined),
}))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))

type Handler = (route: string, params?: Record<string, unknown>) => Promise<unknown>
const cli = vi.hoisted(() => ({
  handler: null as null | ((route: string, params?: Record<string, unknown>) => Promise<unknown>),
  calls: [] as Array<{ route: string; params?: Record<string, unknown> }>,
}))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string, params?: Record<string, unknown>) => {
    cli.calls.push({ route, params })
    if (route === 'projects/get-icon') return { found: false, dataUrl: null }
    if (!cli.handler) throw new Error(`no handler for ${route}`)
    return cli.handler(route, params)
  }),
  daemonCliPost: vi.fn(async () => ({})),
  withHostCliSlot: async <T,>(_scope: unknown, fn: () => Promise<T>): Promise<T> => fn(),
  isPreFourFourFourMethod405: () => false,
}))

import { AddConnectionPicker } from './AddConnectionPicker'
import { ConnectedWorkspacesPanel } from './ProjectsSection'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'

if (typeof globalThis.CSS === 'undefined') {
  ;(globalThis as { CSS?: unknown }).CSS = { escape: (v: string) => v.replace(/["\\]/g, '\\$&') }
}
Element.prototype.scrollIntoView = vi.fn()

const SELF = 'ws-self'

function project(id: string, name: string, handle: string): Record<string, unknown> {
  return { id, name, handle, path: `/srv/${handle}`, color: '#336699', iconUrl: null, workspaces: [] }
}

const agent = (id: string, name: string, handle: string, aliases: string[] = []) => ({
  workspace_id: id,
  workspace_name: name,
  agent: handle,
  address: `${id}::${handle}`,
  aliases,
})

/** What a 0.46.1 daemon answers: already in order. */
const ROSTERS = {
  servers: [
    {
      kind: 'local',
      key: 'local',
      label: 'This server',
      host: '',
      status: 'ok',
      error: null,
      agents: [agent('ws-billing', 'Billing', 'billing'), agent('ws-corvina', 'Corvina', 'corvina'), agent(SELF, 'News desk', 'news')],
    },
    {
      kind: 'peer',
      key: 'fp-acme',
      fingerprint: 'fp-acme',
      label: 'Acme',
      subdomain: 'acme',
      base_url: '',
      host: 'acme.k2.dev',
      repair_recommended: true,
      status: 'ok',
      error: null,
      agents: [agent('n1', 'Adam', 'adam'), agent('n2', 'Jobs', 'jobs')],
    },
    {
      kind: 'peer',
      key: 'fp-old',
      fingerprint: 'fp-old',
      label: 'Old laptop',
      subdomain: '',
      base_url: 'http://192.168.1.50:38471',
      host: '192.168.1.50:38471',
      repair_recommended: false,
      status: 'offline',
      error: 'no answer within 5 s',
      agents: [],
    },
    {
      kind: 'peer',
      key: 'fp-partner',
      fingerprint: 'fp-partner',
      label: 'RPM',
      subdomain: 'partner',
      base_url: '',
      host: 'partner.k2.dev',
      repair_recommended: false,
      status: 'ok',
      error: null,
      agents: [agent('r1', 'Argus', 'atlas'), agent('r2', 'Corvina', 'corvina', ['cora']), agent('r3', 'globex', 'globex')],
    },
  ],
  timeout_secs: 5,
}

const ok = (body: unknown): Handler => async (route) => {
  if (route === 'federation/peer-rosters') return body
  throw new DaemonHttpError('not found', 404, null)
}

function Harness(props: {
  remote?: string[]
  local?: string[]
  onAddLocal?: (id: string, note?: string) => Promise<void>
  onAddRemote?: (t: string) => Promise<string | null>
  onClose?: () => void
}): React.JSX.Element {
  const [local, setLocal] = useState<string[]>(props.local ?? [])
  const [remote, setRemote] = useState<string[]>(props.remote ?? [])
  const [open, setOpen] = useState(true)
  const localSet = useMemo(() => new Set(local), [local])
  const remoteSet = useMemo(() => new Set(remote), [remote])
  if (!open) return <p>closed</p>
  return (
    <AddConnectionPicker
      projectId={SELF}
      connectedLocalIds={localSet}
      connectedRemoteAddrs={remoteSet}
      onAddLocal={async (id, note) => {
        const add = props.onAddLocal ?? (async () => undefined)
        await (note === undefined ? add(id) : add(id, note))
        setLocal((l) => [...l, id])
      }}
      onAddRemote={async (t) => {
        const w = await (props.onAddRemote ?? (async () => null))(t)
        setRemote((r) => [...r, t])
        return w
      }}
      onClose={() => {
        props.onClose?.()
        setOpen(false)
      }}
    />
  )
}

const search = (): HTMLInputElement => screen.getByRole('combobox') as HTMLInputElement
const sectionEl = (key: string): HTMLElement => {
  const el = document.querySelector(`[data-agent-list-section="${key}"]`)
  if (!el) throw new Error(`no section ${key}`)
  return el as HTMLElement
}
const sectionKeys = (): string[] =>
  [...document.querySelectorAll('[data-agent-list-section]')].map((e) => e.getAttribute('data-agent-list-section') ?? '')
const rowLabels = (key: string): string[] =>
  [...sectionEl(key).querySelectorAll('[role="option"]')].map((b) => b.querySelector('span.text-xs')?.textContent ?? '')
const option = (key: string, label: string): HTMLElement => {
  const hit = [...sectionEl(key).querySelectorAll('[role="option"]')].find(
    (b) => b.querySelector('span.text-xs')?.textContent === label,
  )
  if (!hit) throw new Error(`no row ${label} in ${key}`)
  return hit as HTMLElement
}

beforeEach(() => {
  cli.calls = []
  cli.handler = ok(ROSTERS)
  useProjectsStore.setState({
    projects: [
      project('ws-corvina', 'Corvina', 'corvina'),
      project('ws-billing', 'Billing', 'billing'),
      project(SELF, 'News desk', 'news'),
    ] as never,
  })
})

afterEach(() => cleanup())

describe('AddConnectionPicker: sections in the daemon order', () => {
  it('shows This server first, then each paired server, rows A to Z, without the workspace itself', async () => {
    render(<Harness />)
    await screen.findByText('RPM')
    expect(sectionKeys()).toEqual(['local', 'peer:fp-acme', 'peer:fp-old', 'peer:fp-partner'])
    expect(rowLabels('local')).toEqual(['Billing', 'Corvina'])
    expect(rowLabels('peer:fp-partner')).toEqual(['Argus', 'Corvina', 'globex'])
    // The handle and the server are the row's detail (a peer names its
    // workspace freely; the server is always beside it); the host also sits
    // beside the server name.
    expect(within(option('peer:fp-partner', 'Argus')).getByText('atlas · partner.k2.dev')).toBeTruthy()
    expect(within(sectionEl('peer:fp-partner')).getByText('· partner.k2.dev')).toBeTruthy()
    // One request paints it all.
    expect(cli.calls.filter((c) => c.route.startsWith('federation/')).map((c) => c.route)).toEqual(['federation/peer-rosters'])
  })

  it('greys an offline server with a Retry that asks that server only', async () => {
    render(<Harness />)
    await screen.findByText('RPM')
    const old = sectionEl('peer:fp-old')
    expect(old.hasAttribute('data-dim')).toBe(true)
    const status = old.querySelector('[data-listing="offline"]') as HTMLElement
    expect(status.textContent).toContain('Offline: no answer within 5 s.')

    cli.handler = async (route, params) => {
      expect(route).toBe('federation/peer-rosters')
      expect(params).toEqual({ peer: 'fp-old' })
      return { servers: [{ ...ROSTERS.servers[2], status: 'ok', error: null, agents: [agent('o1', 'Laptop agent', 'lappy')] }] }
    }
    fireEvent.click(within(status).getByRole('button', { name: 'Retry' }))
    await waitFor(() => expect(rowLabels('peer:fp-old')).toEqual(['Laptop agent']))
    expect(sectionEl('peer:fp-old').hasAttribute('data-dim')).toBe(false)
    expect(sectionKeys()).toEqual(['local', 'peer:fp-acme', 'peer:fp-old', 'peer:fp-partner'])
  })

  it('shows the re-pair hint inline, and Re-pair opens Connected Servers', async () => {
    render(<Harness />)
    await screen.findByText('Acme')
    const hint = sectionEl('peer:fp-acme').querySelector('[data-repair-hint]') as HTMLElement
    expect(hint.textContent).toContain('older pairing')
    expect(hint.getAttribute('title')).toContain('Paired with the older pairing code')
    expect(sectionEl('peer:fp-partner').querySelector('[data-repair-hint]')).toBeNull()
    fireEvent.click(within(hint).getByRole('button', { name: 'Re-pair' }))
    expect(useSettingsStore.getState().activeSection).toBe('connections')
  })

  it('says a refusing server refused, and an empty roster is a setting on their side', async () => {
    cli.handler = ok({
      servers: [
        ROSTERS.servers[0],
        { ...ROSTERS.servers[1], status: 'rejected', error: 'it refused this server (HTTP 403)', agents: [] },
        { ...ROSTERS.servers[3], agents: [] },
      ],
    })
    render(<Harness />)
    await screen.findByText('RPM')
    expect(sectionEl('peer:fp-acme').querySelector('[data-listing="rejected"]')?.textContent).toContain('Acme refused this server')
    expect(sectionEl('peer:fp-acme').hasAttribute('data-dim')).toBe(true)
    expect(sectionEl('peer:fp-partner').querySelector('[data-listing="empty"]')?.textContent).toContain('No connectable agents on this server')
  })
})

describe('AddConnectionPicker: search and keyboard', () => {
  it('matches every token across name, handle, alias and server', async () => {
    render(<Harness />)
    await screen.findByText('RPM')
    fireEvent.change(search(), { target: { value: 'partner corv' } })
    expect(sectionKeys()).toEqual(['peer:fp-partner'])
    expect(rowLabels('peer:fp-partner')).toEqual(['Corvina'])

    fireEvent.change(search(), { target: { value: 'cora' } })
    expect(rowLabels('peer:fp-partner')).toEqual(['Corvina'])

    fireEvent.change(search(), { target: { value: 'acme.k2' } })
    expect(sectionKeys()).toEqual(['peer:fp-acme'])
    expect(rowLabels('peer:fp-acme')).toEqual(['Adam', 'Jobs'])

    // Naming the offline server keeps its status (and Retry) on screen.
    fireEvent.change(search(), { target: { value: 'old laptop' } })
    expect(sectionKeys()).toEqual(['peer:fp-old'])

    fireEvent.change(search(), { target: { value: 'zzz' } })
    expect(screen.getByText('No agents match')).toBeTruthy()
  })

  it('↑/↓ walk the pickable rows across sections, skipping connected ones, and Enter twice connects', async () => {
    const onAddRemote = vi.fn(async () => null)
    const onAddLocal = vi.fn(async () => undefined)
    render(<Harness local={['ws-billing']} onAddLocal={onAddLocal} onAddRemote={onAddRemote} />)
    await screen.findByText('RPM')
    const box = search()
    // Billing is connected: the first pickable row is Corvina (This server).
    fireEvent.keyDown(box, { key: 'ArrowDown' })
    expect(box.getAttribute('aria-activedescendant')).toBe(option('local', 'Corvina').id)
    fireEvent.keyDown(box, { key: 'ArrowDown' })
    expect(box.getAttribute('aria-activedescendant')).toBe(option('peer:fp-acme', 'Adam').id)
    fireEvent.keyDown(box, { key: 'ArrowUp' })
    fireEvent.keyDown(box, { key: 'Enter' })
    // The first Enter only arms the confirm.
    expect(document.querySelector('[data-picker-confirm]')?.textContent).toContain('Connect News desk ↔ Corvina?')
    expect(onAddLocal).not.toHaveBeenCalled()
    fireEvent.keyDown(box, { key: 'Enter' })
    await waitFor(() => expect(onAddLocal).toHaveBeenCalledWith('ws-corvina'))
    expect(onAddRemote).not.toHaveBeenCalled()

    fireEvent.change(box, { target: { value: 'jobs' } })
    fireEvent.keyDown(box, { key: 'ArrowDown' })
    fireEvent.keyDown(box, { key: 'Enter' })
    fireEvent.keyDown(box, { key: 'Enter' })
    await waitFor(() => expect(onAddRemote).toHaveBeenCalledWith('jobs::acme.k2.dev'))
  })

  it('Esc closes the picker', async () => {
    const onClose = vi.fn()
    render(<Harness onClose={onClose} />)
    await screen.findByText('RPM')
    fireEvent.keyDown(search(), { key: 'Escape' })
    expect(onClose).toHaveBeenCalledTimes(1)
    expect(screen.getByText('closed')).toBeTruthy()
  })
})

describe('AddConnectionPicker: connected agents and adding', () => {
  it('shows agents already connected checked, and clicking one does nothing', async () => {
    const onAddRemote = vi.fn(async () => null)
    render(<Harness local={['ws-corvina']} remote={['atlas::partner.k2.dev']} onAddRemote={onAddRemote} />)
    await screen.findByText('RPM')
    const atlas = option('peer:fp-partner', 'Argus')
    expect(atlas.getAttribute('data-row-state')).toBe('checked')
    expect(atlas.getAttribute('title')).toBe('Already connected to atlas::partner.k2.dev')
    expect(option('local', 'Corvina').getAttribute('data-row-state')).toBe('checked')
    expect(option('peer:fp-partner', 'Corvina').getAttribute('data-row-state')).toBe('pickable')
    fireEvent.click(atlas)
    expect(onAddRemote).not.toHaveBeenCalled()
  })

  it('stays open after each add; the row turns checked', async () => {
    const onAddRemote = vi.fn(async () => null)
    render(<Harness onAddRemote={onAddRemote} />)
    await screen.findByText('RPM')
    fireEvent.click(option('peer:fp-partner', 'globex'))
    fireEvent.click(option('peer:fp-partner', 'globex'))
    await waitFor(() => expect(option('peer:fp-partner', 'globex').getAttribute('data-row-state')).toBe('checked'))
    expect(onAddRemote).toHaveBeenCalledWith('globex::partner.k2.dev')
    fireEvent.click(option('peer:fp-acme', 'Jobs'))
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }))
    await waitFor(() => expect(option('peer:fp-acme', 'Jobs').getAttribute('data-row-state')).toBe('checked'))
    expect(screen.getByRole('dialog', { name: 'Add connection' })).toBeTruthy()
    // The rosters were fetched once: adding never re-dials every server.
    expect(cli.calls.filter((c) => c.route === 'federation/peer-rosters')).toHaveLength(1)
  })

  it('names the server beside a peer workspace in the confirm, even one named like a local agent', async () => {
    render(<Harness />)
    await screen.findByText('RPM')
    // RPM has a workspace called Corvina, as This server does.
    fireEvent.click(option('peer:fp-partner', 'Corvina'))
    const confirm = document.querySelector('[data-picker-confirm]') as HTMLElement
    expect(confirm.textContent).toContain('Connect News desk ↔ Corvina · partner.k2.dev?')
    expect(within(option('peer:fp-partner', 'Corvina')).getByText('corvina · partner.k2.dev')).toBeTruthy()
  })

  it('shows an add error in the footer and keeps the picker open', async () => {
    render(
      <Harness
        onAddRemote={async () => {
          throw new Error('peer is not trusted')
        }}
      />,
    )
    await screen.findByText('RPM')
    fireEvent.click(option('peer:fp-partner', 'Argus'))
    fireEvent.click(option('peer:fp-partner', 'Argus'))
    const alert = await screen.findByRole('alert')
    expect(alert.textContent).toBe('Couldn’t connect to Argus · partner.k2.dev: peer is not trusted')
    expect(option('peer:fp-partner', 'Argus').getAttribute('data-row-state')).toBe('pickable')
  })
})

describe('AddConnectionPicker: who each row is, and the confirm (0.46.18)', () => {
  const rich = (n: number, folder: string, display: string) => ({ display_name: display, folder, connections: n })
  const ROSTERS_RICH = {
    servers: [
      {
        ...ROSTERS.servers[0],
        agents: [
          { ...agent('ws-billing', 'Billing', 'billing'), ...rich(2, '~/clients/billing', 'Billing desk') },
          { ...agent('ws-corvina', 'Corvina', 'corvina'), ...rich(40, '~/hub/corvina', 'Corvina') },
          { ...agent('ws-corvina2', 'Corvina', 'corvina-staff'), ...rich(1, '~/staff/corvina', 'Corvina') },
        ],
      },
    ],
    timeout_secs: 5,
  }

  it('shows each local row’s handle, folder and connections, a hub in bold, and searches them', async () => {
    cli.handler = ok(ROSTERS_RICH)
    render(<Harness />)
    await waitFor(() => expect(sectionEl('local').querySelectorAll('[data-row-detail]').length).toBe(3))
    const details = [...sectionEl('local').querySelectorAll('[data-row-detail]')].map((d) => d.textContent)
    expect(details).toEqual([
      '@billing · ~/clients/billing · 2 connections',
      '@corvina · ~/hub/corvina · 40 connections',
      '@corvina-staff · ~/staff/corvina · 1 connection',
    ])
    expect(sectionEl('local').querySelectorAll('[data-hub]').length).toBe(1)
    fireEvent.change(search(), { target: { value: 'staff' } })
    expect(rowLabels('local')).toEqual(['Corvina'])
    expect(sectionEl('local').querySelector('[data-row-detail]')?.textContent).toContain('@corvina-staff')
  })

  it('a pick arms a one-line confirm that names a hub; Cancel connects nothing', async () => {
    cli.handler = ok(ROSTERS_RICH)
    const onAddLocal = vi.fn(async () => undefined)
    render(<Harness onAddLocal={onAddLocal} />)
    await waitFor(() => expect(sectionEl('local').querySelectorAll('[data-hub]').length).toBe(1))
    const hubRow = [...sectionEl('local').querySelectorAll('[role="option"]')].find((r) =>
      r.textContent?.includes('@corvina ·'),
    ) as HTMLElement
    fireEvent.click(hubRow)
    const confirm = document.querySelector('[data-picker-confirm]') as HTMLElement
    expect(confirm.textContent).toContain('Connect News desk ↔ Corvina?')
    expect(confirm.querySelector('[data-confirm-hub]')?.textContent).toContain('Corvina is a hub: 40 connections.')
    fireEvent.click(within(confirm).getByRole('button', { name: 'Cancel' }))
    expect(document.querySelector('[data-picker-confirm]')).toBeNull()
    expect(onAddLocal).not.toHaveBeenCalled()
    fireEvent.click(hubRow)
    // A note for both agents rides the connection (papercut 8).
    fireEvent.change(screen.getByLabelText('Note for both agents'), { target: { value: '  brief only  ' } })
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }))
    await waitFor(() => expect(onAddLocal).toHaveBeenCalledWith('ws-corvina', 'brief only'))
    expect(onAddLocal).toHaveBeenCalledTimes(1)
  })
})

describe('AddConnectionPicker: honest states', () => {
  it('paints This server at once while paired servers answer, with no blank spinner', async () => {
    let release: (v: unknown) => void = () => undefined
    cli.handler = () => new Promise((r) => (release = r))
    render(<Harness />)
    expect(rowLabels('local')).toEqual(['Billing', 'Corvina'])
    expect(sectionEl('peers-pending').textContent).toContain('Asking paired servers… (5 s at most each)')
    await act(async () => release(ROSTERS))
    await screen.findByText('RPM')
    expect(sectionKeys()).not.toContain('peers-pending')
  })

  it('federation off: This server still lists, and the note says how to turn it on', async () => {
    cli.handler = async () => {
      throw new DaemonHttpError('not found', 404, null)
    }
    render(<Harness />)
    await screen.findByText(/Connect agents across servers is off on this server/)
    expect(rowLabels('local')).toEqual(['Billing', 'Corvina'])
    expect(cli.calls.map((c) => c.route)).toEqual(['federation/peer-rosters', 'federation/peers'])
  })

  it('a Member login: says it can’t list paired servers', async () => {
    cli.handler = async () => {
      throw new DaemonHttpError('forbidden', 403, null)
    }
    render(<Harness />)
    expect(await screen.findByText(/Your login can’t list paired servers’ agents/)).toBeTruthy()
  })

  it('an older daemon: asks each paired server, sorts A to Z, and a 502 is offline', async () => {
    cli.handler = async (route, params) => {
      if (route === 'federation/peer-rosters') throw new DaemonHttpError('not found', 404, null)
      if (route === 'federation/peers') {
        return {
          peers: [
            { fingerprint: 'fp-z', label: 'zulu', subdomain: 'zulu', trust: 'trusted', capabilities: [] },
            { fingerprint: 'fp-p', label: 'pending', subdomain: 'pending', trust: 'pending', capabilities: [] },
            { fingerprint: 'fp-a', label: 'Alpha', subdomain: 'alpha', trust: 'trusted', capabilities: [] },
          ],
        }
      }
      if (route === 'federation/peer-roster' && params?.peer === 'fp-a') {
        return { peer: 'fp-a', roster: { agents: [agent('a2', 'sales', 'sales'), agent('a1', 'Accounts', 'accounts')] } }
      }
      throw new DaemonHttpError('fetch peer roster: connection refused', 502, null)
    }
    render(<Harness />)
    await screen.findByText('zulu')
    expect(sectionKeys()).toEqual(['local', 'peer:fp-a', 'peer:fp-z'])
    expect(rowLabels('peer:fp-a')).toEqual(['Accounts', 'sales'])
    expect(sectionEl('peer:fp-z').querySelector('[data-listing="offline"]')).toBeTruthy()
    expect(sectionEl('peer:fp-z').hasAttribute('data-dim')).toBe(true)
  })

  it('a failed list says so with a Retry that asks again', async () => {
    cli.handler = async () => {
      throw new DaemonHttpError('daemon exploded', 500, null)
    }
    render(<Harness />)
    const status = await screen.findByText('Couldn’t list paired servers: daemon exploded')
    cli.handler = ok(ROSTERS)
    fireEvent.click(within(status.parentElement as HTMLElement).getByRole('button', { name: 'Retry' }))
    await screen.findByText('RPM')
  })
})

// The 0.46.1 RC smoke: a click on blank space outside the picker did
// not close it; only the + did. The real Connections panel, + and all.
describe('Connections panel: the + picker closes like a popover', () => {
  const panelRoutes: Handler = async (route) => {
    if (route === 'federation/peer-rosters') return ROSTERS
    if (route === 'relations/list' || route === 'relations/list-incoming') return []
    if (route === 'auth/whoami') return { role: 'owner' }
    throw new DaemonHttpError('not found', 404, null)
  }
  const plus = (): HTMLButtonElement => screen.getByRole('button', { name: 'Add connection' }) as HTMLButtonElement
  const picker = (): HTMLElement | null => screen.queryByRole('dialog', { name: 'Add connection' })
  /** A press as the browser sends it: pointerdown, mousedown, then click. */
  const press = (el: Element): void => {
    fireEvent.pointerDown(el)
    fireEvent.mouseDown(el)
    fireEvent.mouseUp(el)
    fireEvent.click(el)
  }

  async function openPanel(): Promise<HTMLElement> {
    cli.handler = panelRoutes
    render(
      <div>
        <p data-testid="blank">Blank space</p>
        <ConnectedWorkspacesPanel projectId={SELF} />
      </div>,
    )
    fireEvent.click(plus())
    await screen.findByText('RPM')
    const el = picker()
    if (!el) throw new Error('the + did not open the picker')
    return el
  }

  it('a pointerdown outside the picker closes it', async () => {
    await openPanel()
    fireEvent.pointerDown(screen.getByTestId('blank'))
    expect(picker()).toBeNull()
    expect(plus().getAttribute('aria-expanded')).toBe('false')
  })

  it('Esc closes it and puts focus back on the +', async () => {
    await openPanel()
    await waitFor(() => expect(document.activeElement).toBe(search()))
    fireEvent.keyDown(search(), { key: 'Escape' })
    expect(picker()).toBeNull()
    expect(document.activeElement).toBe(plus())
  })

  it('Esc from a button inside the picker (Retry) closes it too', async () => {
    await openPanel()
    const retry = within(sectionEl('peer:fp-old')).getByRole('button', { name: 'Retry' })
    retry.focus()
    fireEvent.keyDown(retry, { key: 'Escape' })
    expect(picker()).toBeNull()
    expect(document.activeElement).toBe(plus())
  })

  it('a press in the search box, the list or a row keeps it open', async () => {
    const el = await openPanel()
    press(search())
    fireEvent.change(search(), { target: { value: 'corv' } })
    expect(picker()).toBe(el)
    const list = el.querySelector('[role="listbox"]')
    if (!list) throw new Error('no listbox in the picker')
    press(list)
    expect(picker()).toBe(el)
    press(sectionEl('peer:fp-partner'))
    expect(picker()).toBe(el)
  })

  it('the + still toggles it: closed with one press, no close-then-reopen', async () => {
    await openPanel()
    press(plus())
    expect(picker()).toBeNull()
    expect(plus().getAttribute('aria-expanded')).toBe('false')
    press(plus())
    await screen.findByText('RPM')
    expect(picker()).not.toBeNull()
    expect(plus().getAttribute('aria-expanded')).toBe('true')
  })
})
