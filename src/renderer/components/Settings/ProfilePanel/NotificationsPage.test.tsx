// @vitest-environment jsdom
//
// Your Settings → Notifications, against fake servers. One card per server
// you're on (Server Profiles' list), each read and written with its own
// login (its own scope): your bell, your phone, and each agent's Push and
// Email in that server's sheet. A server saved with only its key, one that
// answers as its owner key away from this computer, an older server and an
// offline one each say so in their own card, and never hold up the others.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

interface FakeWorkspace {
  projectId: string
  name: string
  threadPush: boolean
  source: 'user' | 'default' | 'fallback'
}

interface FakeServer {
  who?: { owner?: boolean; username?: string | null; role?: string }
  offline?: boolean
  /** No notify routes: an older server. */
  old?: boolean
  bell?: boolean
  devices?: number
  workspaces?: FakeWorkspace[]
  /** Your confirmed notice address there (none: no Email column). */
  email?: string | null
  muted?: string[]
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
  const prefs = (s: FakeServer): Record<string, unknown> => ({
    principal: login(s),
    aliases: [],
    server: { enabled: s.bell !== false, source: s.bell === undefined ? 'fallback' : 'user' },
    default: true,
    devices: s.devices ?? 0,
    push: 'ready',
    workspaces: (s.workspaces ?? []).map((w) => ({ ...w, handle: `@${w.name}`, updatedBy: w.source === 'user' ? login(s) : undefined })),
  })
  const notFound = (): Error => new DaemonHttpError('route not found', 404, null)
  return {
    ...(await orig<typeof import('@/lib/daemon-cli')>()),
    daemonCliGet: vi.fn(async (scope: { hostKey: string }, route: string) => {
      net.gets.push({ hostKey: scope.hostKey, route })
      const s = server(scope.hostKey)
      switch (route) {
        case 'auth/whoami':
          return { owner: false, role: 'member', ...s.who }
        case 'notify/prefs':
          if (s.old) throw notFound()
          return prefs(s)
        case 'notify/email/address':
          if (s.old) throw notFound()
          return {
            person: login(s),
            address: s.email ? { id: 'a1', address: s.email, state: 'verified', createdAt: 1 } : null,
            pending: [],
            mutedWorkspaces: s.muted ?? [],
          }
        default:
          return {}
      }
    }),
    daemonCliPost: vi.fn(async (scope: { hostKey: string }, route: string, body: Record<string, unknown>) => {
      net.posts.push({ hostKey: scope.hostKey, route, body })
      const s = server(scope.hostKey)
      if (route === 'notify/prefs') {
        const b = body as { server?: { enabled: boolean }; workspace?: { projectId: string; threadPush: boolean | null } }
        if (b.server) s.bell = b.server.enabled
        if (b.workspace) {
          const w = (s.workspaces ?? []).find((x) => x.projectId === b.workspace?.projectId)
          if (w) Object.assign(w, b.workspace.threadPush === null ? { threadPush: true, source: 'fallback' } : { threadPush: b.workspace.threadPush, source: 'user' })
        }
        return prefs(s)
      }
      if (route === 'notify/email/mute') {
        const b = body as { workspace: string; muted: boolean }
        const rest = (s.muted ?? []).filter((w) => w !== b.workspace)
        s.muted = b.muted ? [...rest, b.workspace] : rest
        return { ok: true }
      }
      return {}
    }),
  }
})
// The avatar's own profile read (the switch-off test opens today's modal).
vi.mock('@/components/TopBar/admin-profile-api', async (orig) => ({
  ...(await orig<typeof import('@/components/TopBar/admin-profile-api')>()),
  loadAdminProfile: vi.fn(() => new Promise(() => {})),
}))

import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { useSettingsStore } from '@/stores/settings'
import { homeHostKey } from '@/lib/host-key'
import AdminProfileButton from '@/components/TopBar/AdminProfileButton'
import { setSettingsOpenRoute } from '@/components/Settings/settings-open-route'
import { ProfilePanelContext } from './profile-panel-context'
import { PROFILE_PANEL_FLAG } from './profile-panel-flag'
import { resetServerIntent } from './server-switch-intent'
import { NOTIFY_TOO_OLD, SKIP_NOTIFY_OWNER, SOUNDS_LINE } from './notifications-model'
import NotificationsPage from './pages/NotificationsPage'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const host = (id: string): ConnectHost =>
  ({ id: `h-${id}`, label: id, hostname: `${id}.example.com`, port: 443, secure: true, token: 'sess', username: 'sam', remember: false, lastConnectedAt: null }) as ConnectHost
const KEY = (id: string): string => homeHostKey(host(id))

const actions = { serverName: 'This computer', close: vi.fn(), openServerSettings: vi.fn() }

function show(): void {
  render(
    <ProfilePanelContext.Provider value={actions}>
      <NotificationsPage />
    </ProfilePanelContext.Provider>,
  )
}

const card = (key: string): HTMLElement => {
  const el = document.querySelector<HTMLElement>(`[data-notify-server="${key}"]`)
  if (!el) throw new Error(`no card ${key}`)
  return el
}
const settled = (key: string, kind: string): Promise<void> =>
  waitFor(() => expect(card(key).getAttribute('data-notify-status')).toBe(kind))
const bell = (key: string): HTMLElement => within(card(key)).getByRole('switch')
const postsTo = (hostKey: string): Array<{ route: string; body: Record<string, unknown> }> =>
  net.posts.filter((p) => p.hostKey === hostKey).map(({ route, body }) => ({ route, body }))
const requestsTo = (hostKey: string): number =>
  net.gets.filter((g) => g.hostKey === hostKey).length + net.posts.filter((p) => p.hostKey === hostKey).length

async function openSheet(key: string): Promise<HTMLElement> {
  act(() => void fireEvent.click(within(card(key)).getByTestId('notify-agents-open')))
  return screen.findByTestId('notify-agents-sheet')
}
const agent = (sheet: HTMLElement, id: string): HTMLElement => {
  const el = sheet.querySelector<HTMLElement>(`[data-notify-agent="${id}"]`)
  if (!el) throw new Error(`no agent ${id}`)
  return el
}

/** This computer (its owner key), alpha (bell on, no address there) and
 *  beta (bell on, a confirmed address, two agents). */
function fixture(): void {
  net.servers = {
    local: {
      who: { owner: true, username: null, role: 'owner' },
      devices: 1,
      workspaces: [{ projectId: 'l1', name: 'home-agent', threadPush: true, source: 'fallback' }],
    },
    [KEY('alpha')]: {
      who: { username: 'sam' },
      devices: 0,
      workspaces: [{ projectId: 'a1', name: 'alpha-agent', threadPush: true, source: 'default' }],
    },
    [KEY('beta')]: {
      who: { username: 'sam' },
      devices: 2,
      email: 'sam@example.com',
      workspaces: [
        { projectId: 'b1', name: 'builder', threadPush: true, source: 'fallback' },
        { projectId: 'b2', name: 'reviewer', threadPush: false, source: 'user' },
      ],
    },
  }
  useConnectHostStore.setState({ hosts: [host('beta'), host('alpha')], activeHost: 'local' })
}

const realOpenSettings = useSettingsStore.getState().openSettings

beforeEach(() => {
  window.localStorage.clear()
  net.gets = []
  net.posts = []
  actions.close.mockReset()
  Element.prototype.scrollIntoView = vi.fn()
  fixture()
})

afterEach(() => {
  cleanup()
  setSettingsOpenRoute(null)
  resetServerIntent()
  useSettingsStore.setState({ openSettings: realOpenSettings, settingsOpen: false })
})

describe('Notifications page', () => {
  it('one card per server, in Server Profiles’ order, each read through its own scope; the sounds line shows', async () => {
    show()
    await settled('local', 'ok')
    await settled('h-alpha', 'ok')
    await settled('h-beta', 'ok')
    expect(Array.from(document.querySelectorAll('[data-notify-server]')).map((c) => c.getAttribute('data-notify-server'))).toEqual([
      'local',
      'h-alpha',
      'h-beta',
    ])
    expect(screen.getByTestId('notifications-sounds-line').textContent).toBe(SOUNDS_LINE)
    // Each server's prefs were read from that server only.
    for (const k of ['local', KEY('alpha'), KEY('beta')]) {
      expect(net.gets.filter((g) => g.hostKey === k && g.route === 'notify/prefs')).toHaveLength(1)
    }
    // Phone status, read only: no switch or button for it.
    expect(within(card('h-beta')).getByTestId('notify-server-phone-title').textContent).toBe('2 phones paired')
    expect(within(card('h-alpha')).getByTestId('notify-server-phone-title').textContent).toBe('No phone paired yet')
    expect(within(card('h-beta')).getByTestId('notify-server-phone').querySelector('button')).toBeNull()
  })

  it('the bell toggles only that server’s own pref', async () => {
    show()
    await settled('h-alpha', 'ok')
    await settled('h-beta', 'ok')
    expect(bell('h-alpha').getAttribute('aria-checked')).toBe('true')
    act(() => void fireEvent.click(bell('h-alpha')))
    await waitFor(() => expect(bell('h-alpha').getAttribute('aria-checked')).toBe('false'))
    expect(net.posts).toEqual([{ hostKey: KEY('alpha'), route: 'notify/prefs', body: { server: { enabled: false } } }])
    expect(bell('h-beta').getAttribute('aria-checked')).toBe('true')
    expect(net.servers[KEY('beta')].bell).toBeUndefined()
  })
})

describe('the agents sheet', () => {
  it('lists that server’s agents, and Push toggles exactly that agent’s pref on that server’s scope', async () => {
    show()
    await settled('h-beta', 'ok')
    await settled('h-alpha', 'ok')
    const sheet = await openSheet('h-beta')
    expect(Array.from(sheet.querySelectorAll('[data-notify-agent]')).map((r) => r.getAttribute('data-notify-agent'))).toEqual(['b1', 'b2'])
    expect(sheet.querySelector('[data-notify-agent="a1"]')).toBeNull()
    act(() => void fireEvent.click(within(agent(sheet, 'b1')).getByTestId('notify-agent-push')))
    await waitFor(() => expect(within(agent(sheet, 'b1')).getByTestId('notify-agent-push').getAttribute('aria-checked')).toBe('false'))
    expect(net.posts).toEqual([
      { hostKey: KEY('beta'), route: 'notify/prefs', body: { workspace: { projectId: 'b1', threadPush: false } } },
    ])
    expect(net.servers[KEY('beta')].workspaces?.find((w) => w.projectId === 'b2')?.threadPush).toBe(false)
    expect(net.servers[KEY('alpha')].workspaces?.[0].source).toBe('default')
  })

  it('Reset sends your row back to the default, on that server only', async () => {
    show()
    await settled('h-beta', 'ok')
    const sheet = await openSheet('h-beta')
    expect(within(agent(sheet, 'b1')).queryByTestId('notify-agent-reset')).toBeNull()
    act(() => void fireEvent.click(within(agent(sheet, 'b2')).getByTestId('notify-agent-reset')))
    await waitFor(() => expect(within(agent(sheet, 'b2')).queryByTestId('notify-agent-reset')).toBeNull())
    expect(net.posts).toEqual([{ hostKey: KEY('beta'), route: 'notify/prefs', body: { workspace: { projectId: 'b2', threadPush: null } } }])
  })

  it('Email shows only where you have a confirmed address, and mutes that agent on that server', async () => {
    show()
    await settled('h-alpha', 'ok')
    await settled('h-beta', 'ok')
    const alpha = await openSheet('h-alpha')
    expect(alpha.querySelector('[data-testid="notify-agent-email"]')).toBeNull()
    act(() => void fireEvent.keyDown(document, { key: 'Escape' }))
    await waitFor(() => expect(screen.queryByTestId('notify-agents-sheet')).toBeNull())
    const beta = await openSheet('h-beta')
    const email = within(agent(beta, 'b2')).getByTestId('notify-agent-email')
    expect(email.getAttribute('aria-checked')).toBe('true')
    act(() => void fireEvent.click(email))
    await waitFor(() => expect(within(agent(beta, 'b2')).getByTestId('notify-agent-email').getAttribute('aria-checked')).toBe('false'))
    expect(net.posts).toEqual([{ hostKey: KEY('beta'), route: 'notify/email/mute', body: { workspace: 'b2', muted: true } }])
  })
})

describe('guard: your own login on each host; a key-only host is never asked', () => {
  it('a key-only host other than the window’s own gets zero requests, and its card says why', async () => {
    const old = { ...host('keyed'), username: undefined } as ConnectHost
    net.servers[KEY('keyed')] = { who: { owner: true, username: null, role: 'owner' }, workspaces: [] }
    useConnectHostStore.setState({ hosts: [host('beta'), host('alpha'), old] })
    show()
    await settled('h-beta', 'ok')
    await settled('h-keyed', 'skipped')
    expect(within(card('h-keyed')).getByTestId('notify-server-state').textContent).toBe(SKIP_NOTIFY_OWNER)
    expect(within(card('h-keyed')).queryByTestId('notify-agents-open')).toBeNull()
    expect(within(card('h-keyed')).queryByRole('switch')).toBeNull()
    expect(requestsTo(KEY('keyed'))).toBe(0)
  })

  it('a remote server that answers as its owner key is read no further and never written', async () => {
    net.servers[KEY('alpha')].who = { owner: true, username: null, role: 'owner' }
    show()
    await settled('h-alpha', 'skipped')
    await settled('h-beta', 'ok')
    expect(net.gets.filter((g) => g.hostKey === KEY('alpha')).map((g) => g.route)).toEqual(['auth/whoami'])
    expect(postsTo(KEY('alpha'))).toEqual([])
  })

  it('this computer’s own server uses its own key, for your own record', async () => {
    show()
    await settled('local', 'ok')
    act(() => void fireEvent.click(bell('local')))
    await waitFor(() => expect(bell('local').getAttribute('aria-checked')).toBe('false'))
    expect(net.posts).toEqual([{ hostKey: 'local', route: 'notify/prefs', body: { server: { enabled: false } } }])
  })
})

describe('guard: older and offline servers', () => {
  it('a server without the notify routes shows “too old”', async () => {
    net.servers[KEY('alpha')].old = true
    show()
    await settled('h-alpha', 'old')
    expect(within(card('h-alpha')).getByTestId('notify-server-state').textContent).toBe(NOTIFY_TOO_OLD)
    expect(within(card('h-alpha')).queryByTestId('notify-agents-open')).toBeNull()
    await settled('h-beta', 'ok')
  })

  it('an offline server says so in its card and doesn’t block the others; Try again reads it again', async () => {
    net.servers[KEY('alpha')].offline = true
    show()
    await settled('h-alpha', 'offline')
    await settled('h-beta', 'ok')
    await settled('local', 'ok')
    expect(within(card('h-alpha')).getByTestId('notify-server-state').textContent).toBe('Can’t reach alpha right now')
    act(() => void fireEvent.click(bell('h-beta')))
    await waitFor(() => expect(bell('h-beta').getAttribute('aria-checked')).toBe('false'))
    net.servers[KEY('alpha')].offline = false
    act(() => void fireEvent.click(within(card('h-alpha')).getByTestId('notify-server-retry')))
    await settled('h-alpha', 'ok')
  })
})

describe('guard: no write names a person or a user', () => {
  it('bell, Push, Reset and Email bodies carry no person, user, principal or username', async () => {
    show()
    await settled('local', 'ok')
    await settled('h-beta', 'ok')
    act(() => void fireEvent.click(bell('local')))
    await waitFor(() => expect(bell('local').getAttribute('aria-checked')).toBe('false'))
    const sheet = await openSheet('h-beta')
    act(() => void fireEvent.click(within(agent(sheet, 'b1')).getByTestId('notify-agent-push')))
    await waitFor(() => expect(net.posts).toHaveLength(2))
    await waitFor(() => expect((within(agent(sheet, 'b2')).getByTestId('notify-agent-reset') as HTMLButtonElement).disabled).toBe(false))
    act(() => void fireEvent.click(within(agent(sheet, 'b2')).getByTestId('notify-agent-reset')))
    await waitFor(() => expect(net.posts).toHaveLength(3))
    await waitFor(() => expect((within(agent(sheet, 'b1')).getByTestId('notify-agent-email') as HTMLButtonElement).disabled).toBe(false))
    act(() => void fireEvent.click(within(agent(sheet, 'b1')).getByTestId('notify-agent-email')))
    await waitFor(() => expect(net.posts).toHaveLength(4))
    expect(net.posts.map((p) => p.route)).toEqual(['notify/prefs', 'notify/prefs', 'notify/prefs', 'notify/email/mute'])
    const keys = (v: unknown): string[] =>
      v && typeof v === 'object' ? Object.entries(v as Record<string, unknown>).flatMap(([k, x]) => [k, ...keys(x)]) : []
    for (const p of net.posts) {
      for (const k of keys(p.body)) expect(['person', 'user', 'principal', 'username', 'login']).not.toContain(k)
    }
  })
})

describe('the panel’s switch', () => {
  it('switch off: the avatar opens today’s modal, and there is no Notifications page', () => {
    // The switch is on by default; off is a stored '0'.
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '0')
    render(<AdminProfileButton />)
    act(() => void fireEvent.click(document.querySelector('[data-admin-profile]') as HTMLElement))
    expect(screen.queryByTestId('admin-profile-dialog')).not.toBeNull()
    expect(screen.queryByTestId('profile-panel')).toBeNull()
    expect(document.querySelector('[data-profile-nav="notifications"]')).toBeNull()
    expect(screen.queryByTestId('profile-panel-notifications')).toBeNull()
  })

  it('switch on: Notifications is the Preferences group’s first page, and opens', async () => {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '1')
    render(<AdminProfileButton />)
    act(() => void fireEvent.click(document.querySelector('[data-admin-profile]') as HTMLElement))
    const panel = await screen.findByTestId('profile-panel')
    const profile = panel.querySelector('[data-profile-group="profile"]') as HTMLElement
    expect(Array.from(profile.querySelectorAll('[data-profile-nav]')).map((r) => r.getAttribute('data-profile-nav'))).toEqual([
      'profile',
      'server-profiles',
    ])
    const preferences = panel.querySelector('[data-profile-group="preferences"]') as HTMLElement
    expect(preferences.querySelector('[data-profile-nav]')?.getAttribute('data-profile-nav')).toBe('notifications')
    act(() => void fireEvent.click(preferences.querySelector('[data-profile-nav="notifications"]') as HTMLElement))
    expect(panel.contains(await screen.findByTestId('profile-panel-notifications'))).toBe(true)
  })
})
