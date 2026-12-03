// @vitest-environment jsdom
//
// Home Server and Server Profiles, against fake servers. Each server is
// read and written with its own login (its own scope); the window stays on
// its server. Home is kept on this computer. Server Profiles lists every
// server with how it compares with home, opens each in place (its own
// profile, password and phones), syncs one with no confirm, and syncs all
// after exactly one confirm that names them, reporting each server.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

interface FakeServer {
  who?: { owner?: boolean; username?: string | null; role?: string }
  whoError?: Error
  offline?: boolean
  first?: string | null
  last?: string | null
  color?: string | null
  pictureHash?: string | null
  pictureUrl?: string | null
  soc2?: boolean | 'refuse'
  postError?: Record<string, Error>
  /** Each write waits for this first (a slow server). */
  hold?: Promise<void>
}

const net = vi.hoisted(() => ({
  servers: {} as Record<string, FakeServer>,
  gets: [] as Array<{ hostKey: string; route: string }>,
  posts: [] as Array<{ hostKey: string; route: string; body: Record<string, unknown> }>,
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/event', () => ({ emit: vi.fn(async () => undefined), listen: vi.fn(async () => () => undefined) }))
vi.mock('@tauri-apps/api/window', () => ({ getCurrentWindow: () => ({ label: 'main' }) }))
vi.mock('@/lib/daemon-cli', async (orig) => {
  const { DaemonHttpError } = await import('@/lib/daemon-http-error')
  const server = (hostKey: string): FakeServer => {
    const s = net.servers[hostKey]
    if (!s || s.offline) throw new TypeError('Failed to fetch')
    return s
  }
  const login = (s: FakeServer): string => (s.who?.owner ? 'owner' : (s.who?.username ?? 'unknown'))
  return {
    ...(await orig<typeof import('@/lib/daemon-cli')>()),
    daemonCliGet: vi.fn(async (scope: { hostKey: string }, route: string, params?: Record<string, unknown>) => {
      net.gets.push({ hostKey: scope.hostKey, route })
      const s = server(scope.hostKey)
      switch (route) {
        case 'auth/whoami':
          if (s.whoError) throw s.whoError
          return { owner: false, role: 'member', ...s.who }
        case 'people/name':
          return { person: login(s), firstName: s.first ?? null, lastName: s.last ?? null, names: {} }
        case 'people/color':
          return { palette: [], person: login(s), color: s.color ?? '#888888', chosen: s.color ?? null, colors: {} }
        case 'people/picture':
          if (params?.person) return { person: login(s), imageHash: s.pictureHash ?? null, imageUrl: s.pictureUrl ?? null }
          return { people: s.pictureHash ? [{ person: login(s), logins: [login(s)], imageHash: s.pictureHash }] : [] }
        case 'compliance/card':
          if (s.soc2 === 'refuse') throw new DaemonHttpError('no', 403, 'role_required')
          if (s.soc2 === undefined) throw new DaemonHttpError('route not found', 404, null)
          return { areas: [], viewer: { role: 'member' }, summary: {}, enabled: s.soc2, banner: 'x', lastRun: null }
        case 'owner/accounts':
          return { accounts: [], aliases: [] }
        case 'users':
          return { users: [] }
        case 'users/audit':
          return { events: [] }
        default:
          return {}
      }
    }),
    daemonCliPost: vi.fn(async (scope: { hostKey: string }, route: string, body: Record<string, unknown>) => {
      net.posts.push({ hostKey: scope.hostKey, route, body })
      const s = server(scope.hostKey)
      if (s.hold) await s.hold
      if (s.postError?.[route]) throw s.postError[route]
      if (route === 'people/name') Object.assign(s, { first: body.firstName, last: body.lastName })
      if (route === 'people/color') s.color = body.color as string | null
      if (route === 'people/picture') Object.assign(s, { pictureHash: `${scope.hostKey}-copy`, pictureUrl: body.image })
      if (route === 'people/picture/clear') Object.assign(s, { pictureHash: null, pictureUrl: null })
      return { person: login(s), firstName: s.first ?? null, lastName: s.last ?? null, names: {}, imageHash: s.pictureHash ?? null, imageUrl: s.pictureUrl ?? null, palette: [], chosen: s.color ?? null, color: s.color ?? '', colors: {} }
    }),
  }
})
// Two pictures look alike when their bytes match (each server's copy keeps
// the home bytes here).
vi.mock('./picture-match', () => ({ picturesLookAlike: vi.fn(async (a: string, b: string) => a === b) }))
// The rows' own controls have their own tests; here they show which server
// they were given.
vi.mock('@/components/Settings/shared/PhonePairing', () => ({
  PhonePairing: ({ scope, mode }: { scope: { hostKey: string; id: string }; mode: string }) => (
    <div data-testid="phone-pairing" data-scope={scope.hostKey} data-scope-id={scope.id} data-mode={mode} />
  ),
}))
vi.mock('@/components/Presence/PersonColorPicker', async (orig) => ({
  ...(await orig<typeof import('@/components/Presence/PersonColorPicker')>()),
  PersonColorPicker: ({ scope }: { scope: { hostKey: string } }) => <div data-testid="color-picker" data-scope={scope.hostKey} />,
}))
vi.mock('@/components/Presence/PersonPictureControl', () => ({
  PersonPictureControl: ({ scope }: { scope: { hostKey: string } }) => <div data-testid="picture-control" data-scope={scope.hostKey} />,
}))
vi.mock('@/components/Presence/PresenceChip', async (orig) => ({
  ...(await orig<typeof import('@/components/Presence/PresenceChip')>()),
  PresenceChip: ({ roleMark }: { roleMark?: boolean }) => <span data-presence-chip="" data-role-mark-off={roleMark === false ? '' : undefined} />,
}))
vi.mock('@/lib/person-pictures', async (orig) => ({
  ...(await orig<typeof import('@/lib/person-pictures')>()),
  usePersonPicture: () => null,
}))
vi.mock('@/components/Settings/sections/K2AccountCard', async (orig) => ({
  ...(await orig<typeof import('@/components/Settings/sections/K2AccountCard')>()),
  K2AccountCard: () => <div data-testid="k2-account-stub" />,
  useK2Account: () => null,
}))

import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { homeHostKey } from '@/lib/host-key'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { ProfilePanelContext } from './profile-panel-context'
import { HOME_SERVER_KEY, resetHomeServerForTests, useHomeServerStore } from './home-server'
import ServerProfilesPage from './ProfilePage'
import HomeServerPage from './pages/HomeServerPage'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const host = (id: string): ConnectHost =>
  ({ id: `h-${id}`, label: id, hostname: `${id}.example.com`, port: 443, secure: true, token: 'sess', username: 'sam', remember: false, lastConnectedAt: null }) as ConnectHost
const KEY = (id: string): string => homeHostKey(host(id))
const PIC = 'data:image/jpeg;base64,/9j/HOME'

const actions = { serverName: 'This computer', close: vi.fn(), openServerSettings: vi.fn() }
const confirm = vi.fn(async () => true)
const realConfirm = useConfirmDialogStore.getState().confirm

function show(page: React.ReactElement): void {
  render(<ProfilePanelContext.Provider value={actions}>{page}</ProfilePanelContext.Provider>)
}

const row = (key: string): HTMLElement => {
  const el = document.querySelector<HTMLElement>(`[data-profile-server="${key}"]`)
  if (!el) throw new Error(`no row ${key}`)
  return el
}
const status = (key: string): string => within(row(key)).getByTestId('server-profile-status').textContent ?? ''
const settled = (key: string, value: string): Promise<void> =>
  waitFor(() => expect(row(key).getAttribute('data-profile-status')).toBe(value))
const postsTo = (hostKey: string): Array<{ route: string; body: Record<string, unknown> }> =>
  net.posts.filter((p) => p.hostKey === hostKey).map(({ route, body }) => ({ route, body }))

/** Home is this computer (the owner key, as on the desktop); alpha matches
 *  it, beta differs in all three. */
function fixture(): void {
  net.servers = {
    local: { who: { owner: true, username: null, role: 'owner' }, first: 'Sam', last: 'Lee', color: '#2563eb', pictureHash: 'home-hash', pictureUrl: PIC },
    [KEY('alpha')]: { who: { username: 'sam' }, first: 'Sam', last: 'Lee', color: '#2563eb', pictureHash: 'alpha-hash', pictureUrl: PIC, soc2: false },
    [KEY('beta')]: { who: { username: 'sam' }, first: 'Sammy', last: null, color: '#c026d3', pictureHash: null, soc2: true },
  }
  useConnectHostStore.setState({ hosts: [host('beta'), host('alpha')], activeHost: 'local' })
}

beforeEach(() => {
  window.localStorage.clear()
  resetHomeServerForTests()
  net.gets = []
  net.posts = []
  actions.close.mockReset()
  confirm.mockReset()
  confirm.mockImplementation(async () => true)
  useConfirmDialogStore.setState({ confirm })
  Element.prototype.scrollIntoView = vi.fn()
  fixture()
})

afterEach(() => {
  cleanup()
  useConfirmDialogStore.setState({ confirm: realConfirm })
})

describe('Home Server', () => {
  it('home is this computer by default; its profile is read through this computer’s own scope', async () => {
    show(<HomeServerPage />)
    expect((await screen.findByTestId('home-server-choice')).textContent).toContain('This computer')
    const card = await screen.findByTestId('home-profile-card')
    // This computer's own pinned scope (its owner key), never another's.
    expect(card.getAttribute('data-profile-scope')).toBe('host:local')
    expect(screen.getByTestId('color-picker').getAttribute('data-scope')).toBe('local')
    // Username read only; no password, sign-ins or phones on this page.
    expect(screen.queryByTestId('phone-pairing')).toBeNull()
    expect(screen.queryByTestId('admin-profile-password')).toBeNull()
  })

  it('the card: no role mark on the chip (the role tag says it), and Username is the first row', async () => {
    // Home on beta, where you have a login (sam).
    useHomeServerStore.getState().choose(KEY('beta'))
    show(<HomeServerPage />)
    const card = await screen.findByTestId('home-profile-card')
    await within(card).findByTestId('home-profile-username')
    expect(card.querySelector('[data-presence-chip]')?.hasAttribute('data-role-mark-off')).toBe(true)
    const rows = ['home-profile-username', 'home-profile-picture', 'home-profile-color', 'home-profile-first-name', 'home-profile-last-name']
    const order = Array.from(card.querySelectorAll(rows.map((id) => `[data-testid="${id}"]`).join(','))).map((el) => el.getAttribute('data-testid'))
    expect(order).toEqual(rows)
  })

  it('Change lists your servers; the pick is kept on this computer and shows that server’s profile through its own scope', async () => {
    show(<HomeServerPage />)
    await screen.findByTestId('home-profile-card')
    await waitFor(() => expect((screen.getByTestId('home-server-change') as HTMLButtonElement).disabled).toBe(false))
    act(() => void fireEvent.click(screen.getByTestId('home-server-change')))
    const menu = await screen.findByTestId('setting-dropdown-menu')
    expect(Array.from(menu.querySelectorAll('[data-value]')).map((b) => b.getAttribute('data-value'))).toEqual([
      'local',
      KEY('alpha'),
      KEY('beta'),
    ])
    net.gets = []
    act(() => void fireEvent.click(menu.querySelector(`[data-value="${KEY('beta')}"]`) as HTMLElement))
    expect(window.localStorage.getItem(HOME_SERVER_KEY)).toBe(KEY('beta'))
    await waitFor(() => expect(screen.getByTestId('home-profile-card').getAttribute('data-profile-scope')).toBe(`host:${KEY('beta')}`))
    expect(screen.getByTestId('color-picker').getAttribute('data-scope')).toBe(KEY('beta'))
    expect(net.gets.some((g) => g.hostKey === KEY('beta') && g.route === 'people/name')).toBe(true)
    // Kept: a fresh page opens on beta.
    cleanup()
    resetHomeServerForTests()
    show(<HomeServerPage />)
    expect((await screen.findByTestId('home-server-choice')).textContent).toContain('beta')
  })

  it('Home Server shows home’s profile through home’s scope, not the window’s', async () => {
    const alpha = host('alpha')
    useConnectHostStore.setState({ activeHost: alpha })
    useHomeServerStore.getState().choose(KEY('beta'))
    show(<HomeServerPage />)
    const card = await screen.findByTestId('home-profile-card')
    expect(card.getAttribute('data-profile-scope')).toBe(`host:${KEY('beta')}`)
    expect(screen.getByTestId('color-picker').getAttribute('data-scope')).toBe(KEY('beta'))
    // Beta was asked who you are there (the card's read, through beta's scope above).
    expect(net.gets.some((g) => g.route === 'auth/whoami' && g.hostKey === KEY('beta'))).toBe(true)
    // Only what the card shows: never sign-ins, the audit or the tunnel.
    for (const r of ['users/audit', 'tunnel/status']) expect(net.gets.filter((g) => g.route === r), r).toEqual([])
  })

  it('guard: a server that answers as its owner key is never offered as home', async () => {
    net.servers[KEY('beta')].who = { owner: true, username: null, role: 'owner' }
    show(<HomeServerPage />)
    await screen.findByTestId('home-profile-card')
    await waitFor(() => expect((screen.getByTestId('home-server-change') as HTMLButtonElement).disabled).toBe(false))
    // Beta's read has finished (whoami asked, then a few turns for the rest).
    await waitFor(() => expect(net.gets.some((g) => g.hostKey === KEY('beta') && g.route === 'auth/whoami')).toBe(true))
    for (let i = 0; i < 5; i++) await act(async () => void (await new Promise((r) => setTimeout(r, 0))))
    act(() => void fireEvent.click(screen.getByTestId('home-server-change')))
    const menu = await screen.findByTestId('setting-dropdown-menu')
    expect(Array.from(menu.querySelectorAll('[data-value]')).map((b) => b.getAttribute('data-value'))).toEqual(['local', KEY('alpha')])
  })

  it('from another server’s window, home on this computer is editable in place with this computer’s key', async () => {
    useConnectHostStore.setState({ activeHost: host('alpha') })
    show(<HomeServerPage />)
    const card = await screen.findByTestId('home-profile-card')
    expect(card.getAttribute('data-profile-scope')).toBe('host:local')
    expect(screen.getByTestId('color-picker').getAttribute('data-scope')).toBe('local')
    expect(screen.queryByTestId('server-profile-owner-skip')).toBeNull()
  })
})

describe('guard: 6 — the home choice stays on this computer and changes no server', () => {
  it('choosing home sends nothing to any server', async () => {
    show(<HomeServerPage />)
    await screen.findByTestId('home-profile-card')
    act(() => useHomeServerStore.getState().choose(KEY('alpha')))
    await screen.findByText('alpha')
    expect(window.localStorage.getItem(HOME_SERVER_KEY)).toBe(KEY('alpha'))
    expect(net.posts).toEqual([])
  })
})

describe('Server Profiles', () => {
  it('lists every server with its state, and Compliance on only where a server says so', async () => {
    net.servers[KEY('gamma')] = { offline: true }
    net.servers[KEY('delta')] = { soc2: 'refuse', who: { username: 'sam' }, first: 'Sam', last: 'Lee', color: '#2563eb', pictureHash: 'd', pictureUrl: PIC }
    useConnectHostStore.setState({ hosts: [host('beta'), host('alpha'), host('gamma'), host('delta')] })
    show(<ServerProfilesPage />)
    await settled('local', 'home')
    await settled('h-alpha', 'in-sync')
    await settled('h-beta', 'differs')
    await settled('h-gamma', 'offline')
    await settled('h-delta', 'in-sync')
    expect(Array.from(document.querySelectorAll('[data-profile-server]')).map((r) => r.getAttribute('data-profile-server'))).toEqual([
      'local',
      'h-alpha',
      'h-beta',
      'h-delta',
      'h-gamma',
    ])
    expect(status('local')).toBe('Home')
    expect(status('h-alpha')).toBe('In sync with home')
    expect(status('h-beta')).toBe('Different from home: name, picture and colour')
    expect(status('h-gamma')).toBe('Can’t reach gamma right now')
    // Compliance: on for beta; off (alpha), refused (delta) or unreachable (gamma): no tag.
    expect(row('h-beta').querySelector('[data-compliance-tag]')?.textContent).toBe('Compliance on')
    for (const k of ['local', 'h-alpha', 'h-gamma', 'h-delta']) expect(row(k).querySelector('[data-compliance-tag]'), k).toBeNull()
    // No account card: the account is Tunnel's, in the server's Settings.
    expect(screen.queryByTestId('profile-panel-account')).toBeNull()
    expect(screen.queryByTestId('k2-account-stub')).toBeNull()
  })

  it('a signed-out server says so with Sign in, and the others still work', async () => {
    net.servers[KEY('alpha')].whoError = new DaemonHttpError('expired', 401, null)
    show(<ServerProfilesPage />)
    await settled('h-alpha', 'signed-out')
    await settled('h-beta', 'differs')
    expect(status('h-alpha')).toBe('Signed out')
    expect(within(row('h-alpha')).getByTestId('server-profile-sign-in')).not.toBeNull()
  })

  it('expanding beta shows your profile on beta, with beta’s password and phone pairing, never the window’s scope', async () => {
    show(<ServerProfilesPage />)
    await settled('h-beta', 'differs')
    await settled('h-alpha', 'in-sync')
    net.gets = []
    act(() => void fireEvent.click(row('h-beta').querySelector('[data-profile-server-toggle]') as HTMLElement))
    const card = await within(row('h-beta')).findByTestId('server-profile-card')
    expect(card.getAttribute('data-profile-scope')).toBe(`host:${KEY('beta')}`)
    const pairing = within(row('h-beta')).getByTestId('phone-pairing')
    expect(pairing.getAttribute('data-scope')).toBe(KEY('beta'))
    expect(pairing.getAttribute('data-scope-id')).not.toBe('primary')
    expect(pairing.getAttribute('data-mode')).toBe('mine')
    expect(within(row('h-beta')).getByTestId('admin-profile-password')).not.toBeNull()
    // The profile page's chip has no role mark: the role tag beside it says it.
    expect(card.querySelector('[data-presence-chip]')?.hasAttribute('data-role-mark-off')).toBe(true)
    expect(net.gets.length).toBeGreaterThan(0)
    expect(net.gets.every((g) => g.hostKey === KEY('beta'))).toBe(true)
  })

  it('guard: a server that answers as its owner key is read no further (only whoami), and shows the skipped reason instead of a phone code', async () => {
    net.servers[KEY('beta')].who = { owner: true, username: null, role: 'owner' }
    show(<ServerProfilesPage />)
    await settled('h-beta', 'skipped')
    await settled('h-alpha', 'in-sync')
    expect(net.gets.filter((g) => g.hostKey === KEY('beta')).map((g) => g.route)).toEqual(['auth/whoami'])
    expect(within(row('h-beta')).queryByTestId('server-profile-sync')).toBeNull()
    act(() => void fireEvent.click(row('h-beta').querySelector('[data-profile-server-toggle]') as HTMLElement))
    expect(within(row('h-beta')).getByTestId('server-profile-owner-skip').textContent).toContain('Signed in as the owner here')
    expect(within(row('h-beta')).queryByTestId('phone-pairing')).toBeNull()
  })

  it('Sync with home writes exactly name, picture and colour to that server, with no confirm, and nothing else', async () => {
    show(<ServerProfilesPage />)
    await settled('h-beta', 'differs')
    await act(async () => void fireEvent.click(within(row('h-beta')).getByTestId('server-profile-sync')))
    await waitFor(() => expect(screen.getByTestId('server-profiles-report').textContent).toContain('Synced beta.'))
    expect(confirm).not.toHaveBeenCalled()
    expect(net.posts.every((p) => p.hostKey === KEY('beta'))).toBe(true)
    expect(postsTo(KEY('beta'))).toEqual([
      { route: 'people/name', body: { firstName: 'Sam', lastName: 'Lee' } },
      { route: 'people/picture', body: { image: PIC } },
      { route: 'people/color', body: { color: '#2563eb' } },
    ])
    await settled('h-beta', 'in-sync')
  })
})

describe('guard: 4 — never username, email, password or sign-ins', () => {
  it('no sync body names a person, user, username, email, password or sign-in', async () => {
    show(<ServerProfilesPage />)
    await settled('h-beta', 'differs')
    await act(async () => void fireEvent.click(within(row('h-beta')).getByTestId('server-profile-sync')))
    await waitFor(() => expect(net.posts.length).toBe(3))
    const keys = net.posts.flatMap((p) => Object.keys(p.body))
    for (const k of ['person', 'user', 'username', 'email', 'password', 'role', 'signIns', 'owner']) expect(keys).not.toContain(k)
    expect(net.posts.map((p) => p.route).sort()).toEqual(['people/color', 'people/name', 'people/picture'])
  })
})

describe('guard: 5 — Sync all asks once, names each server, and reports each one', () => {
  beforeEach(() => {
    net.servers[KEY('epsilon')] = {
      who: { username: 'sam' },
      first: 'S',
      color: '#2563eb',
      pictureHash: 'home-hash',
      pictureUrl: PIC,
      postError: {
        'people/name': new DaemonHttpError('you can change only your own name', 403, 'role_required'),
      },
    }
    net.servers[KEY('gamma')] = { offline: true }
    net.servers[KEY('delta')] = { who: { owner: true, username: null, role: 'owner' }, first: 'Other' }
    useConnectHostStore.setState({ hosts: [host('beta'), host('alpha'), host('gamma'), host('delta'), host('epsilon')] })
  })

  it('cancel writes nothing; the one confirm names the servers it will write to', async () => {
    confirm.mockImplementation(async () => false)
    show(<ServerProfilesPage />)
    await settled('h-beta', 'differs')
    await settled('h-epsilon', 'differs')
    await act(async () => void fireEvent.click(screen.getByTestId('server-profiles-sync-all')))
    expect(confirm).toHaveBeenCalledTimes(1)
    const asked = (confirm.mock.calls[0] as unknown as [{ message: string }])[0].message
    expect(asked).toContain('from This computer to 2 servers: beta and epsilon')
    expect(asked).not.toContain('delta')
    expect(net.posts).toEqual([])
  })

  it('confirmed: writes each, one refusal or an offline server doesn’t stop the others, and each is reported', async () => {
    show(<ServerProfilesPage />)
    await settled('h-beta', 'differs')
    await settled('h-epsilon', 'differs')
    await settled('h-gamma', 'offline')
    await act(async () => void fireEvent.click(screen.getByTestId('server-profiles-sync-all')))
    const report = await screen.findByTestId('server-profiles-report')
    expect(confirm).toHaveBeenCalledTimes(1)
    const lines = Object.fromEntries(
      Array.from(report.querySelectorAll('[data-sync-server]')).map((li) => [li.getAttribute('data-sync-server'), [li.getAttribute('data-sync-outcome'), li.textContent]]),
    )
    expect(lines['h-beta']).toEqual(['written', 'Synced beta.'])
    expect(lines['h-epsilon']).toEqual(['failed', 'Couldn’t sync to epsilon: you can change only your own name'])
    expect(lines['h-gamma'][0]).toBe('skipped')
    expect(lines['h-delta']).toEqual(['skipped', 'Skipped delta: Signed in as the owner here; open this server to change your profile.'])
    // Beta's three writes landed; nothing was written to delta, gamma or this computer.
    expect(postsTo(KEY('beta')).map((p) => p.route)).toEqual(['people/name', 'people/picture', 'people/color'])
    for (const k of [KEY('delta'), KEY('gamma'), 'local']) expect(postsTo(k)).toEqual([])
  })
})

describe('when home can’t be reached', () => {
  it('Home Server says so plainly, with Try again, and shows home once it is back', async () => {
    net.servers.local.offline = true
    show(<HomeServerPage />)
    const down = await screen.findByTestId('home-profile-unavailable')
    expect(down.textContent).toContain('Can’t reach This computer right now.')
    expect(down.textContent).toContain('Your profile there will show when it’s back.')
    expect(screen.queryByTestId('home-profile-card')).toBeNull()
    net.servers.local.offline = false
    act(() => void fireEvent.click(screen.getByTestId('home-profile-retry')))
    expect(await screen.findByTestId('home-profile-card')).not.toBeNull()
  })

  it('no sync write is possible; the other rows still show and open to edit', async () => {
    net.servers.local.offline = true
    show(<ServerProfilesPage />)
    await settled('local', 'offline')
    await settled('h-beta', 'home-down')
    expect(status('h-beta')).toBe('Home isn’t reachable.')
    expect(screen.getByTestId('server-profiles-home-down').textContent).toBe('Home isn’t reachable.')
    const all = screen.getByTestId('server-profiles-sync-all') as HTMLButtonElement
    const one = within(row('h-beta')).getByTestId('server-profile-sync') as HTMLButtonElement
    expect(all.disabled).toBe(true)
    expect(one.disabled).toBe(true)
    await act(async () => {
      fireEvent.click(all)
      fireEvent.click(one)
    })
    expect(confirm).not.toHaveBeenCalled()
    // Beta's own profile still opens, on beta, to edit there.
    act(() => void fireEvent.click(row('h-beta').querySelector('[data-profile-server-toggle]') as HTMLElement))
    const card = await within(row('h-beta')).findByTestId('server-profile-card')
    expect(card.getAttribute('data-profile-scope')).toBe(`host:${KEY('beta')}`)
    expect(within(row('h-beta')).getByTestId('color-picker').getAttribute('data-scope')).toBe(KEY('beta'))
    expect(net.posts).toEqual([])
  })

  it('a sync reads home again first: home gone since the page opened writes nothing', async () => {
    show(<ServerProfilesPage />)
    await settled('h-beta', 'differs')
    net.servers.local.offline = true
    await act(async () => void fireEvent.click(within(row('h-beta')).getByTestId('server-profile-sync')))
    const report = await screen.findByTestId('server-profiles-report')
    expect(report.textContent).toContain('Couldn’t sync to beta: Home isn’t reachable.')
    expect(net.posts).toEqual([])
  })

  it('a sync sends home’s values as they are now, never the ones read when the page opened', async () => {
    show(<ServerProfilesPage />)
    await settled('h-beta', 'differs')
    net.servers.local.first = 'Samuel'
    await act(async () => void fireEvent.click(within(row('h-beta')).getByTestId('server-profile-sync')))
    await waitFor(() => expect(postsTo(KEY('beta')).length).toBe(3))
    expect(postsTo(KEY('beta'))[0]).toEqual({ route: 'people/name', body: { firstName: 'Samuel', lastName: 'Lee' } })
  })
})

describe('guard: local exception — this computer’s own key writes only your own name, picture and colour', () => {
  it('(1) with home elsewhere, Sync writes this computer with its own key, three fields, no person or user', async () => {
    useConnectHostStore.setState({ activeHost: host('alpha') })
    useHomeServerStore.getState().choose(KEY('beta'))
    show(<ServerProfilesPage />)
    await settled('local', 'differs')
    await act(async () => void fireEvent.click(within(row('local')).getByTestId('server-profile-sync')))
    await waitFor(() => expect(screen.getByTestId('server-profiles-report').textContent).toContain('Synced This computer.'))
    expect(net.posts.every((p) => p.hostKey === 'local')).toBe(true)
    expect(postsTo('local')).toEqual([
      { route: 'people/name', body: { firstName: 'Sammy', lastName: null } },
      { route: 'people/picture/clear', body: {} },
      { route: 'people/color', body: { color: '#c026d3' } },
    ])
    for (const p of net.posts) {
      expect(p.body).not.toHaveProperty('person')
      expect(p.body).not.toHaveProperty('user')
    }
  })

  it('from another server’s window, this computer’s row opens to name, picture and colour only', async () => {
    useConnectHostStore.setState({ activeHost: host('alpha') })
    show(<ServerProfilesPage />)
    await settled('local', 'home')
    net.gets = []
    act(() => void fireEvent.click(row('local').querySelector('[data-profile-server-toggle]') as HTMLElement))
    const card = await within(row('local')).findByTestId('home-profile-card')
    // It reads only what it shows: never sign-ins, the audit or the tunnel.
    for (const r of ['users/audit', 'tunnel/status']) expect(net.gets.filter((g) => g.route === r), r).toEqual([])
    expect(card.getAttribute('data-profile-scope')).toBe('host:local')
    expect(within(row('local')).queryByTestId('phone-pairing')).toBeNull()
    expect(within(row('local')).queryByTestId('admin-profile-password')).toBeNull()
    expect(row('local').textContent).toContain('on its own window')
  })

  it('(2) a key-only server other than the window’s own is never asked or written, from opening the page through Sync all (the window’s own is edited in place, as before)', async () => {
    const old = { ...host('old'), username: undefined } as ConnectHost
    net.servers[KEY('old')] = { who: { owner: true, username: null, role: 'owner' }, first: 'Other' }
    useConnectHostStore.setState({ hosts: [host('beta'), host('alpha'), old] })
    show(<ServerProfilesPage />)
    await settled('h-beta', 'differs')
    await settled('h-old', 'skipped')
    expect(status('h-old')).toBe('Signed in as the owner here; open this server to change your profile.')
    await act(async () => void fireEvent.click(screen.getByTestId('server-profiles-sync-all')))
    await screen.findByTestId('server-profiles-report')
    act(() => void fireEvent.click(row('h-old').querySelector('[data-profile-server-toggle]') as HTMLElement))
    expect(within(row('h-old')).getByTestId('server-profile-owner-skip')).not.toBeNull()
    expect(net.gets.filter((g) => g.hostKey === KEY('old'))).toEqual([])
    expect(postsTo(KEY('old'))).toEqual([])
  })
})


describe('guard: nothing on the page switches the window’s server while a sync runs', () => {
  it('Open this server is off from the click on Sync until the sync ends', async () => {
    const old = { ...host('old'), username: undefined } as ConnectHost
    useConnectHostStore.setState({ hosts: [host('beta'), host('alpha'), old] })
    let release = (): void => undefined
    net.servers[KEY('beta')].hold = new Promise<void>((r) => {
      release = r
    })
    show(<ServerProfilesPage />)
    await settled('h-beta', 'differs')
    await settled('h-old', 'skipped')
    act(() => void fireEvent.click(row('h-old').querySelector('[data-profile-server-toggle]') as HTMLElement))
    const open = (): HTMLButtonElement => within(row('h-old')).getByTestId('server-profile-open-server') as HTMLButtonElement
    expect(open().disabled).toBe(false)
    await act(async () => void fireEvent.click(within(row('h-beta')).getByTestId('server-profile-sync')))
    await waitFor(() => expect(postsTo(KEY('beta')).length).toBe(1))
    expect(open().disabled).toBe(true)
    await act(async () => release())
    await screen.findByTestId('server-profiles-report')
    await waitFor(() => expect(open().disabled).toBe(false))
  })
})
