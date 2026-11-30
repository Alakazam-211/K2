// @vitest-environment jsdom
//
// Settings → Skin Access. Mock daemonCli*; never hit Caddy/Hydra.
// Fail loud: errors surface, mint without secret throws, routes are exact.

import { describe, it, expect, beforeEach, vi } from 'vitest'
import { render, screen, waitFor, fireEvent, cleanup, within } from '@testing-library/react'

const h = vi.hoisted(() => ({
  daemonCliGet: vi.fn(),
  daemonCliPost: vi.fn(),
}))

vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly((...a: unknown[]) => h.daemonCliGet(...a)),
    daemonCliPost: primaryOnly((...a: unknown[]) => h.daemonCliPost(...a)),
  }
})

import {
  SkinAccessSection,
  SKIN_ACCESS_MANIFEST,
  DEFAULT_FRONT_DOOR,
  DEFAULT_SKIN_CAPS,
  SKIN_ACTIVITY_CAPS,
  SKIN_CAP_CHOICES,
  SKIN_DOWNLOAD_CAPS,
  SKIN_CAP_LABELS,
  SKIN_HEARTBEAT_CAPS,
  skinCapChoices,
  SKIN_AGENT_IDENTITY_CAPS,
  SKIN_FILE_CAPS,
  SKIN_STORE_CAPS,
  SKIN_AGENT_CONFIG_CAP,
  SKIN_AGENT_CONFIG_LABEL,
  toggleSkinCap,
  SKIN_CHAT_CAPS,
  SKIN_RECORD_CAP,
  ROLE_CAP_LABELS,
  roleCapChoices,
  parseFrontDoor,
  parseSkinUsers,
  appPeopleChoices,
  parseSkinTokens,
  parseHydra,
  mintSecretFrom,
  prefixLabel,
} from './SkinAccessSection'
import { searchManifest, SECTION_LABELS } from '../searchManifest'

const USER_ALICE = { username: 'alice', createdAt: '2026-08-01T00:00:00Z' }
const USER_BOB = { username: 'bob' }
const KEY_ROW = {
  id: 'tok-1',
  prefix: 'k2skn_deadbeefab12',
  name: 'vercel',
  caps: ['thread:read', 'thread:post'],
  rooms: ['proj-sales'],
  roomHandles: ['sales'],
}
const WS_SALES = { id: 'proj-sales', handle: 'sales', name: 'Sales' }
const WS_SUPPORT = { id: 'proj-support', handle: 'support', name: 'Support' }

const HYDRA_UNSUPPORTED = {
  supported: false,
  enabled: false,
  running: false,
  publicUrl: 'http://127.0.0.1:4444/',
  adminUrl: 'http://127.0.0.1:4445/',
  hint: 'THIS FEATURE ONLY WORKS ON LINUX DEPLOYMENTS, THIS PAGE IS JUST HERE FOR EXAMPLE PURPOSES.',
}

const HYDRA_SUPPORTED = {
  supported: true,
  enabled: false,
  running: false,
  publicUrl: 'http://127.0.0.1:4444/',
  adminUrl: 'http://127.0.0.1:4445/',
  hint: 'Off. Enabling skins does not start Hydra. Subject = skin principal id; no users in Hydra.',
}

function mockOk(): void {
  h.daemonCliGet.mockImplementation(async (route: string) => {
    if (route === 'skin/front-door') {
      return { mode: 'connect', connectUrl: 'https://skin.acme.k2.dev', subdomain: 'acme' }
    }
    if (route === 'skin/users') return { users: [USER_ALICE, USER_BOB] }
    if (route === 'skin/roles') return { roles: [] }
    if (route === 'skin-tokens') return { tokens: [KEY_ROW] }
    if (route === 'skin/hydra') return HYDRA_UNSUPPORTED
    if (route === 'projects/list') return [WS_SALES, WS_SUPPORT]
    if (route === 'skin/grants') return { grants: [] }
    if (route === 'publish/list') return { services: [] }
    // app-mobile-access-v1: the App's People section (its own tests in AppPeopleAccess.test.tsx).
    if (route === 'skin/access') return { app: 'host', agents: [], people: [], devices: [], settings: { listed: false, staySignedInDays: 30 } }
    if (route === 'skin/roles/suggest') return { templates: [] }
    // Add an App (its own tests in AppsCatalogSection.test.tsx).
    if (route === 'app/catalog') return { ok: true, entries: [] }
    throw new Error(`unexpected GET ${route}`)
  })
  h.daemonCliPost.mockResolvedValue({ ok: true })
}

async function loaded(): Promise<void> {
  await waitFor(() => {
    expect(screen.queryByText('Loading…')).toBeNull()
    expect(screen.getByRole('heading', { level: 2, name: 'Apps' })).not.toBeNull()
  })
}

async function openHost(): Promise<void> {
  await loaded()
  fireEvent.click(screen.getByRole('button', { name: 'Host' }))
  await waitFor(() => {
    expect(screen.getByText('Key ending in ab12')).not.toBeNull()
  })
}

beforeEach(() => {
  cleanup()
  h.daemonCliGet.mockReset()
  h.daemonCliPost.mockReset()
  mockOk()
})

describe('parsers', () => {
  it('parseFrontDoor defaults to connect stub URLs', () => {
    expect(parseFrontDoor({})).toEqual(DEFAULT_FRONT_DOOR)
    expect(parseFrontDoor({ mode: 'direct', subdomain: 'acme' }).connectUrl).toBe(
      'https://skin.acme.k2.dev',
    )
    expect(parseFrontDoor({ mode: 'direct' }).mode).toBe('direct')
  })

  it('parseFrontDoor accepts old daemon {mode,url,hint} and ignores extra keys', () => {
    expect(
      parseFrontDoor({
        mode: 'connect',
        url: 'https://skin.acme.k2.dev',
        hint: 'Nested hostname',
      }),
    ).toMatchObject({
      mode: 'connect',
      url: 'https://skin.acme.k2.dev',
      hint: 'Nested hostname',
      connectUrl: 'https://skin.acme.k2.dev',
      uiPort: null,
      error: null,
    })
    expect(parseFrontDoor({ mode: 'direct', url: 'https://skin.app.com' }).connectUrl).toBe(
      'https://skin.<sub>.k2.dev',
    )
    const parsed = parseFrontDoor({
      mode: 'direct',
      listen: 'Caddy :443 → 127.0.0.1:9',
      uiPort: 5173,
      applied: true,
      caddy: {
        running: false,
        missing: true,
        pid: null,
        binary: null,
        configPath: '/tmp/Caddyfile',
      },
      nested: {
        label: 'skin',
        host: 'skin.acme.k2.dev',
        target: '127.0.0.1:9',
        registered: true,
      },
      error: 'caddy: not installed',
      extraFuture: { foo: 1 },
    })
    expect(parsed.listen).toBe('Caddy :443 → 127.0.0.1:9')
    expect(parsed.uiPort).toBe(5173)
    expect(parsed.applied).toBe(true)
    expect(parsed.caddy).toEqual({
      running: false,
      missing: true,
      pid: null,
      binary: null,
      configPath: '/tmp/Caddyfile',
    })
    expect(parsed.nested?.host).toBe('skin.acme.k2.dev')
    expect(parsed.nested?.registered).toBe(true)
    expect(parsed.error).toBe('caddy: not installed')
  })

  it('parseSkinUsers reads roster, never invents connect-users fields', () => {
    expect(parseSkinUsers({ users: [USER_ALICE] })).toEqual([
      {
        id: null,
        username: 'alice',
        createdAt: '2026-08-01T00:00:00Z',
        defaultRooms: [],
        defaultRoomHandles: [],
        hasPassword: false,
        roleId: null,
        roleName: null,
        email: null,
      },
    ])
    expect(parseSkinUsers([USER_BOB])).toEqual([
      {
        id: null,
        username: 'bob',
        createdAt: null,
        defaultRooms: [],
        defaultRoomHandles: [],
        hasPassword: false,
        roleId: null,
        roleName: null,
        email: null,
      },
    ])
    expect(parseSkinUsers({ users: [{ id: 'p-ada', username: 'ada' }] })[0].id).toBe('p-ada')
    expect(
      parseSkinUsers({ users: [{ username: 'cara', email: 'cara@clinic.com' }] })[0].email,
    ).toBe('cara@clinic.com')
    expect(
      parseSkinUsers({ users: [{ username: 'cara', hasPassword: true }] })[0].hasPassword,
    ).toBe(true)
  })

  it('parseHydra reads supported/enabled/running and URLs', () => {
    expect(parseHydra(HYDRA_UNSUPPORTED)).toEqual({
      supported: false,
      enabled: false,
      running: false,
      publicUrl: 'http://127.0.0.1:4444/',
      adminUrl: 'http://127.0.0.1:4445/',
      hint: HYDRA_UNSUPPORTED.hint,
    })
    expect(parseHydra({ supported: true, enabled: true, running: false }).supported).toBe(true)
  })

  it('parseSkinTokens keeps prefix + caps; mintSecretFrom is once-only', () => {
    expect(parseSkinTokens({ tokens: [KEY_ROW] })[0]).toEqual({
      id: 'tok-1',
      prefix: 'k2skn_deadbeefab12',
      name: 'vercel',
      caps: ['thread:read', 'thread:post'],
      rooms: ['proj-sales'],
      roomHandles: ['sales'],
    })
    expect(mintSecretFrom({ secret: 'k2skn_once' })).toBe('k2skn_once')
    expect(mintSecretFrom({ id: 'tok-1' })).toBeNull()
    expect(prefixLabel('k2skn_deadbeefab12')).toBe('k2skn_…ab12')
  })
})

describe('SKIN_ACCESS_MANIFEST', () => {
  it('is the Apps section (route id skin-access), not Server Access', () => {
    expect(SKIN_ACCESS_MANIFEST.every((e) => e.section === 'skin-access')).toBe(true)
    expect(SKIN_ACCESS_MANIFEST.map((e) => e.id)).toEqual([
      'skin-access.roles',
      'skin-access.keys',
      'skin-access.hydra',
    ])
    expect(SKIN_ACCESS_MANIFEST.some((e) => /caddy/i.test(e.label + (e.group ?? '')))).toBe(false)
    expect(SKIN_ACCESS_MANIFEST.map((e) => e.id).join(' ')).not.toContain(
      'agents-can-manage-skin',
    )
    for (const e of SKIN_ACCESS_MANIFEST) {
      expect(e.keywords ?? []).toEqual(expect.arrayContaining(['skin', 'app']))
    }
  })
})

describe('SkinAccessSection', () => {
  it('nav/h2 is Apps, not Skin Access or Server Access', async () => {
    expect(SECTION_LABELS['skin-access']).toBe('Apps')
    expect(SECTION_LABELS['skin-access']).not.toBe('Skin Access')
    expect(SECTION_LABELS['k2-access']).toBe('Admin Access')
    render(<SkinAccessSection />)
    await loaded()
    expect(screen.getByRole('heading', { level: 2, name: 'Apps' })).not.toBeNull()
    expect(screen.queryByRole('heading', { name: 'Skin Access' })).toBeNull()
    expect(screen.queryByRole('heading', { name: 'Server Access' })).toBeNull()
    expect(screen.queryByRole('heading', { name: 'Admin Access' })).toBeNull()
    expect(screen.queryByRole('heading', { name: 'Roles' })).toBeNull()
  })

  it('search skin and app both hit the Apps page', () => {
    const skinHits = searchManifest(SKIN_ACCESS_MANIFEST, 'skin')
    const appHits = searchManifest(SKIN_ACCESS_MANIFEST, 'app')
    expect(skinHits.length).toBeGreaterThan(0)
    expect(appHits.length).toBeGreaterThan(0)
    expect(skinHits.every((e) => e.section === 'skin-access')).toBe(true)
    expect(appHits.every((e) => e.section === 'skin-access')).toBe(true)
  })

  it('loads users, roles, and tokens — never front-door or /cli/users', async () => {
    render(<SkinAccessSection />)
    await openHost()
    const gets = h.daemonCliGet.mock.calls.map((c) => c[0])
    expect(gets).not.toContain('skin/front-door')
    expect(gets).toContain('skin/users')
    expect(gets).toContain('skin/roles')
    expect(gets).toContain('skin-tokens')
    expect(gets.some((r: string) => r === 'users' || r.startsWith('users/'))).toBe(false)
    expect(screen.queryByText('Leftover Caddy (optional)')).toBeNull()
    expect(screen.queryByRole('radio')).toBeNull()
    expect(screen.getByText('Key ending in ab12')).not.toBeNull()
    // The token's permissions in words, never raw cap ids.
    expect(screen.getByTestId('apps-token-tok-1').textContent).toContain('Read the Thread')
    expect(screen.getByTestId('apps-token-tok-1').textContent).not.toContain('k2skn_')
    expect(screen.queryByText('thread:read')).toBeNull()
    expect(screen.queryByText(/Stub URLs only/i)).toBeNull()
  })

  it('does not render Leftover Caddy or the guest create form', async () => {
    render(<SkinAccessSection />)
    await loaded()
    expect(screen.queryByRole('heading', { name: 'Leftover Caddy (optional)' })).toBeNull()
    expect(screen.queryByRole('heading', { name: 'Guests' })).toBeNull()
    expect(screen.queryByLabelText('New skin username')).toBeNull()
    expect(screen.queryByRole('radio', { name: /Use K2 Connect/i })).toBeNull()
    expect(screen.queryByRole('radio', { name: /Direct \/ this box/i })).toBeNull()
    expect(screen.queryByText(/brew install caddy/)).toBeNull()
  })

  it('surfaces a users GET error without a front-door failure', async () => {
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'skin/users') throw new Error('users roster down')
      if (route === 'skin/roles') return { roles: [] }
      if (route === 'skin-tokens') return { tokens: [KEY_ROW] }
      if (route === 'skin/hydra') return HYDRA_UNSUPPORTED
      if (route === 'projects/list') return [WS_SALES, WS_SUPPORT]
      if (route === 'skin/grants') return { grants: [] }
      if (route === 'publish/list') return { services: [] }
      // app-mobile-access-v1: the App's People section (its own tests in AppPeopleAccess.test.tsx).
      if (route === 'skin/access') return { app: 'host', agents: [], people: [], devices: [], settings: { listed: false, staySignedInDays: 30 } }
      if (route === 'skin/roles/suggest') return { templates: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    render(<SkinAccessSection />)
    // The page's own error card: what failed in words, then the server's reason.
    await waitFor(() => {
      expect(screen.getByTestId('apps-page-error').textContent).toMatch(/users roster down/)
    })
    expect(screen.getByTestId('apps-page-error').textContent).toMatch(/K2 couldn’t read everything on this page/)
    expect(screen.getByTestId('apps-page-error').textContent).not.toMatch(/front-door/)
    expect(screen.queryByText('Leftover Caddy (optional)')).toBeNull()
  })

  it('mints a secret once and lists prefix + caps without the secret', async () => {
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'skin-tokens') {
        return { id: 'tok-new', prefix: 'k2skn_ffff', name: 'vercel', secret: 'k2skn_ONCESECRET' }
      }
      return { ok: true }
    })
    render(<SkinAccessSection />)
    await openHost()
    fireEvent.change(screen.getByLabelText('Key name'), { target: { value: 'vercel' } })
    fireEvent.click(screen.getByLabelText('Mint agent sales'))
    fireEvent.click(screen.getByRole('button', { name: 'Create key' }))
    await waitFor(() => {
      expect(screen.getByText('k2skn_ONCESECRET')).not.toBeNull()
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('skin-tokens', {
      name: 'vercel',
      caps: ['thread:read', 'thread:post'],
      rooms: ['sales'],
    })
    expect(DEFAULT_SKIN_CAPS).toEqual(['thread:read', 'thread:post'])
    expect(DEFAULT_SKIN_CAPS).not.toContain('activity:read')
    expect(SKIN_FILE_CAPS).toEqual(['files:read', 'files:write'])
    expect(SKIN_FILE_CAPS).not.toContain('activity:read')
    expect(SKIN_ACTIVITY_CAPS).toEqual(['activity:read'])
    expect(SKIN_STORE_CAPS).toEqual(['store:read', 'store:write'])
    expect(SKIN_CAP_CHOICES).toEqual([
      'thread:read',
      'thread:post',
      'files:read',
      'files:write',
      'tickets:read',
      'tickets:post',
      'wiki:read',
      'store:read',
      'store:write',
      'activity:read',
      'heartbeats:read',
      'heartbeats:write',
      'agent:identity',
      'agent:handle',
      'files:download',
    ])
    expect(screen.getByText('Copy this key now. K2 can’t show it again.')).not.toBeNull()
    expect(screen.getByText('Key ending in ab12')).not.toBeNull()
  })

  it('T14: heartbeat caps are their own group, labelled, never default, and gated by app-heartbeats', async () => {
    expect(SKIN_HEARTBEAT_CAPS).toEqual(['heartbeats:read', 'heartbeats:write'])
    expect(DEFAULT_SKIN_CAPS).not.toContain('heartbeats:read')
    expect(DEFAULT_SKIN_CAPS).not.toContain('heartbeats:write')
    expect(SKIN_FILE_CAPS).not.toContain('heartbeats:read')
    expect(SKIN_ACTIVITY_CAPS).not.toContain('heartbeats:read')
    for (const cap of SKIN_CAP_CHOICES) {
      expect(SKIN_CAP_LABELS[cap].length).toBeGreaterThan(0)
    }
    expect(skinCapChoices(true, true)).toEqual(SKIN_CAP_CHOICES)
    const older = skinCapChoices(false, true)
    expect(older).not.toContain('heartbeats:read')
    expect(older).not.toContain('heartbeats:write')
    expect(older).toContain('activity:read')
    expect(older).toContain('agent:identity')
    expect(older.length).toBe(SKIN_CAP_CHOICES.length - 2)

    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'skin-tokens') {
        return { id: 'tok-hb', prefix: 'k2skn_hbhb', name: 'kiosk', secret: 'k2skn_HBSECRET' }
      }
      return { ok: true }
    })
    render(<SkinAccessSection />)
    await openHost()
    const read = screen.getByLabelText('Mint cap heartbeats:read') as HTMLInputElement
    const write = screen.getByLabelText('Mint cap heartbeats:write') as HTMLInputElement
    expect(read.checked).toBe(false)
    expect(write.checked).toBe(false)
    expect(read.closest('label')?.getAttribute('title')).toBe(SKIN_CAP_LABELS['heartbeats:read'])
    fireEvent.change(screen.getByLabelText('Key name'), { target: { value: 'kiosk' } })
    fireEvent.click(screen.getByLabelText('Mint agent sales'))
    fireEvent.click(read)
    fireEvent.click(write)
    fireEvent.click(screen.getByRole('button', { name: 'Create key' }))
    await waitFor(() => {
      expect(screen.getByText('k2skn_HBSECRET')).not.toBeNull()
    })
    const mintCall = h.daemonCliPost.mock.calls.find((c) => c[0] === 'skin-tokens')
    expect(mintCall).toBeTruthy()
    const body = mintCall![1] as { caps: string[] }
    expect(body.caps).toEqual(['thread:read', 'thread:post', 'heartbeats:read', 'heartbeats:write'])
  })

  it('offers files read/write checkboxes next to Thread and mints them when checked', async () => {
    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'skin-tokens') {
        return { id: 'tok-files', prefix: 'k2skn_ffff', name: 'vercel', secret: 'k2skn_FILESECRET' }
      }
      return { ok: true }
    })
    render(<SkinAccessSection />)
    await openHost()
    expect(screen.getByLabelText('Mint cap files:read')).not.toBeNull()
    expect(screen.getByLabelText('Mint cap files:write')).not.toBeNull()
    fireEvent.change(screen.getByLabelText('Key name'), { target: { value: 'vercel' } })
    fireEvent.click(screen.getByLabelText('Mint agent sales'))
    fireEvent.click(screen.getByLabelText('Mint cap files:read'))
    fireEvent.click(screen.getByLabelText('Mint cap files:write'))
    fireEvent.click(screen.getByRole('button', { name: 'Create key' }))
    await waitFor(() => {
      expect(screen.getByText('k2skn_FILESECRET')).not.toBeNull()
    })
    const mintCall = h.daemonCliPost.mock.calls.find((c) => c[0] === 'skin-tokens')
    expect(mintCall).toBeTruthy()
    const body = mintCall![1] as { caps: string[] }
    expect(body.caps).toContain('thread:read')
    expect(body.caps).toContain('thread:post')
    expect(body.caps).toContain('files:read')
    expect(body.caps).toContain('files:write')
  })

  it('fails loud when mint returns no secret', async () => {
    h.daemonCliPost.mockResolvedValue({ id: 'tok-new', prefix: 'k2skn_ffff' })
    render(<SkinAccessSection />)
    await openHost()
    fireEvent.change(screen.getByLabelText('Key name'), { target: { value: 'vercel' } })
    fireEvent.click(screen.getByLabelText('Mint agent sales'))
    fireEvent.click(screen.getByRole('button', { name: 'Create key' }))
    await waitFor(() => {
      expect(screen.getByRole('alert').textContent).toMatch(/the server sent no key back/)
    })
    expect(screen.queryByText('Copy this key now. K2 can’t show it again.')).toBeNull()
  })

  it('fails loud when GET routes reject', async () => {
    h.daemonCliGet.mockRejectedValue(new Error('skin routes missing'))
    render(<SkinAccessSection />)
    await waitFor(() => {
      expect(screen.getByTestId('apps-page-error').textContent).toMatch(/skin routes missing/)
    })
    const card = screen.getByTestId('apps-page-error')
    expect(card.textContent).not.toMatch(/front-door/)
    expect(card.textContent).toMatch(/users/)
    expect(card.textContent).toMatch(/keys/)
    expect(within(card).getByRole('button', { name: 'Try again' })).toBeTruthy()
  })

  it('revokes via skin-tokens/revoke', async () => {
    const confirm = vi.spyOn(window, 'confirm').mockReturnValue(true)
    render(<SkinAccessSection />)
    await openHost()
    fireEvent.click(screen.getByRole('button', { name: 'Revoke' }))
    // Asks first in a dialog (never window.confirm); nothing is sent until it's confirmed.
    expect(confirm).not.toHaveBeenCalled()
    expect(h.daemonCliPost).not.toHaveBeenCalledWith('skin-tokens/revoke', expect.anything())
    fireEvent.click(within(screen.getByTestId('apps-confirm')).getByRole('button', { name: 'Revoke key' }))
    await waitFor(() => {
      expect(h.daemonCliPost).toHaveBeenCalledWith('skin-tokens/revoke', { id: 'tok-1' })
    })
    confirm.mockRestore()
  })

  it('unsupported Hydra toggle is disabled and does not POST', async () => {
    render(<SkinAccessSection />)
    await openHost()
    expect(h.daemonCliGet.mock.calls.map((c) => c[0])).toContain('skin/hydra')
    expect(screen.getByTestId('apps-hydra-linux').textContent).toBe('This runs on Linux servers. This server can’t turn it on.')
    expect(screen.queryByText(/THIS FEATURE ONLY WORKS/)).toBeNull()
    const sw = screen.getByRole('switch', { name: 'Turn on Hydra OIDC issuer' })
    expect(sw.getAttribute('aria-checked')).toBe('false')
    expect((sw as HTMLButtonElement).disabled).toBe(true)
    fireEvent.click(sw)
    expect(h.daemonCliPost.mock.calls.map((c) => String(c[0])).join(' ')).not.toMatch(/hydra/i)
  })

  // GH#84: on a Linux server the page never says "Linux only": not while
  // skin/hydra is still loading, not after it answers supported, and a
  // failed read says it couldn't read, never "Linux only".
  it('GH#84: the Linux-only note follows the connected server’s answer, never the default', async () => {
    let answerHydra: (v: unknown) => void = () => {}
    const base = h.daemonCliGet.getMockImplementation()!
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'skin/hydra') return new Promise((resolve) => (answerHydra = resolve))
      return base(route)
    })
    render(<SkinAccessSection />)
    await waitFor(() => {
      expect(h.daemonCliGet.mock.calls.map((c) => c[0])).toContain('skin/hydra')
    })
    expect(screen.queryByTestId('apps-hydra-linux')).toBeNull()
    expect(screen.queryByText(/only works on linux/i)).toBeNull()
    answerHydra(HYDRA_SUPPORTED)
    await openHost()
    expect(screen.queryByTestId('apps-hydra-linux')).toBeNull()
    expect(screen.queryByTestId('apps-hydra-unread')).toBeNull()
    expect(screen.queryByText(/only works on linux/i)).toBeNull()
    expect((screen.getByRole('switch', { name: 'Turn on Hydra OIDC issuer' }) as HTMLButtonElement).disabled).toBe(false)
  })

  it('GH#84: a failed skin/hydra read says it couldn’t read, never “Linux only”', async () => {
    const base = h.daemonCliGet.getMockImplementation()!
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'skin/hydra') throw new Error('hydra read failed')
      return base(route)
    })
    render(<SkinAccessSection />)
    await openHost()
    expect(screen.getByTestId('apps-hydra-unread').textContent).toBe('Couldn’t read whether this server can run it. Try again in a moment.')
    expect(screen.queryByTestId('apps-hydra-linux')).toBeNull()
    expect(screen.queryByText(/only works on linux/i)).toBeNull()
    expect((screen.getByRole('switch', { name: 'Turn on Hydra OIDC issuer' }) as HTMLButtonElement).disabled).toBe(true)
  })

  it('supported Hydra toggle POSTs {enabled, apply:true} when owner', async () => {
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'skin/front-door') {
        return { mode: 'connect', connectUrl: 'https://skin.acme.k2.dev', subdomain: 'acme' }
      }
      if (route === 'skin/users') return { users: [USER_ALICE, USER_BOB] }
      if (route === 'skin/roles') return { roles: [] }
      if (route === 'skin-tokens') return { tokens: [KEY_ROW] }
      if (route === 'skin/hydra') return HYDRA_SUPPORTED
      if (route === 'projects/list') return [WS_SALES, WS_SUPPORT]
      if (route === 'skin/grants') return { grants: [] }
      if (route === 'publish/list') return { services: [] }
      // app-mobile-access-v1: the App's People section (its own tests in AppPeopleAccess.test.tsx).
      if (route === 'skin/access') return { app: 'host', agents: [], people: [], devices: [], settings: { listed: false, staySignedInDays: 30 } }
      if (route === 'skin/roles/suggest') return { templates: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    h.daemonCliPost.mockImplementation(async (route: string, body?: unknown) => {
      if (route === 'skin/hydra') {
        const rec = (body ?? {}) as { enabled?: boolean }
        return { ...HYDRA_SUPPORTED, enabled: rec.enabled === true, running: rec.enabled === true }
      }
      return { ok: true }
    })
    render(<SkinAccessSection />)
    await openHost()
    const sw = screen.getByRole('switch', { name: 'Turn on Hydra OIDC issuer' })
    expect((sw as HTMLButtonElement).disabled).toBe(false)
    fireEvent.click(sw)
    await waitFor(() => {
      expect(h.daemonCliPost).toHaveBeenCalledWith('skin/hydra', { enabled: true, apply: true })
    })
  })

  it('banners live keys with empty rooms and dismiss does not POST rooms', async () => {
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'skin/front-door') {
        return { mode: 'connect', connectUrl: 'https://skin.acme.k2.dev', subdomain: 'acme' }
      }
      if (route === 'skin/users') return { users: [USER_ALICE, USER_BOB] }
      if (route === 'skin/roles') return { roles: [] }
      if (route === 'skin-tokens') {
        return { tokens: [{ ...KEY_ROW, rooms: [], roomHandles: [] }] }
      }
      if (route === 'skin/hydra') return HYDRA_UNSUPPORTED
      if (route === 'projects/list') return [WS_SALES, WS_SUPPORT]
      if (route === 'skin/grants') return { grants: [] }
      if (route === 'publish/list') return { services: [] }
      // app-mobile-access-v1: the App's People section (its own tests in AppPeopleAccess.test.tsx).
      if (route === 'skin/access') return { app: 'host', agents: [], people: [], devices: [], settings: { listed: false, staySignedInDays: 30 } }
      if (route === 'skin/roles/suggest') return { templates: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    render(<SkinAccessSection />)
    await openHost()
    expect(screen.getByText(/Give these keys an agent/i)).not.toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Dismiss' }))
    expect(screen.queryByText(/Give these keys an agent/i)).toBeNull()
    expect(h.daemonCliPost.mock.calls.map((c) => String(c[0])).join(' ')).not.toMatch(/rooms/)
  })

  it('mints disabled until an agent is checked', async () => {
    render(<SkinAccessSection />)
    await openHost()
    fireEvent.change(screen.getByLabelText('Key name'), { target: { value: 'vercel' } })
    expect((screen.getByRole('button', { name: 'Create key' }) as HTMLButtonElement).disabled).toBe(
      true,
    )
    fireEvent.click(screen.getByLabelText('Mint agent sales'))
    expect((screen.getByRole('button', { name: 'Create key' }) as HTMLButtonElement).disabled).toBe(
      false,
    )
  })

  it('loads skin/roles, assigns via POST, and does not offer Connect names', async () => {
    const dentist = {
      id: 'role-1',
      name: 'dentist',
      caps: ['thread:read', 'thread:post', 'files:read'],
      rooms: ['proj-sales'],
      roomHandles: ['sales'],
      roomAccess: [
        { handle: 'sales', caps: ['thread:read', 'thread:post', 'files:read'] },
      ],
    }
    const wikiReader = {
      id: 'role-wiki',
      name: 'wiki-reader',
      appId: 'svc-wiki',
      roomAccess: [],
    }
    const bob = {
      id: 'p-bob',
      username: 'bob',
      defaultRoomHandles: ['secret-room'],
    }
    h.daemonCliGet.mockImplementation(async (route: string) => {
      if (route === 'skin/users') return { users: [USER_ALICE, bob] }
      if (route === 'skin/roles') return { roles: [dentist, wikiReader] }
      if (route === 'skin-tokens') return { tokens: [KEY_ROW] }
      if (route === 'skin/hydra') return HYDRA_UNSUPPORTED
      if (route === 'projects/list') return [WS_SALES, WS_SUPPORT]
      if (route === 'skin/grants') {
        return {
          grants: [{
            id: 'gh-bob',
            subjectKind: 'principal',
            subjectId: 'p-bob',
            kind: 'app',
            targetId: 'host',
            roleId: 'role-other',
            enabled: true,
          }],
        }
      }
      if (route === 'publish/list') return { services: [] }
      // app-mobile-access-v1: the App's People section (its own tests in AppPeopleAccess.test.tsx).
      if (route === 'skin/access') return { app: 'host', agents: [], people: [], devices: [], settings: { listed: false, staySignedInDays: 30 } }
      if (route === 'skin/roles/suggest') return { templates: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    const view = render(<SkinAccessSection />)
    await loaded()
    expect(h.daemonCliGet.mock.calls.map((c) => c[0])).toContain('skin/roles')
    fireEvent.click(screen.getByRole('button', { name: 'Host' }))
    expect(view.container.querySelector('select')).toBeNull()
    expect(screen.queryByRole('combobox')).toBeNull()
    expect(screen.queryByText('role-other')).toBeNull()
    expect(screen.getByText('No role yet, so they reach only secret-room’s Thread.')).toBeTruthy()
    expect(
      screen.getByText(/These aren’t the server’s Owner, Admin or Member roles/),
    ).not.toBeNull()
    fireEvent.click(screen.getByLabelText('bob login role'))
    const menu = screen.getByTestId('setting-dropdown-menu')
    const optionNames = [...menu.querySelectorAll('button')].map((b) => b.textContent)
    expect(optionNames).toContain('None')
    expect(optionNames).toContain('dentist')
    expect(optionNames).not.toContain('wiki-reader')
    expect(optionNames).not.toContain('owner')
    expect(optionNames).not.toContain('admin')
    expect(optionNames).not.toContain('member')
    expect(optionNames).not.toContain('viewer')
    fireEvent.click(screen.getByRole('button', { name: 'dentist' }))
    await waitFor(() => {
      expect(h.daemonCliPost).toHaveBeenCalledWith('skin/roles/assign', {
        username: 'bob',
        role: 'dentist',
      })
    })
    expect(
      h.daemonCliGet.mock.calls
        .map((c) => String(c[0]))
        .some((r) => r === 'users' || r.startsWith('users/')),
    ).toBe(false)
  })

  it('creates a role with per-room roomAccess, not caps+rooms', async () => {
    render(<SkinAccessSection />)
    await loaded()
    fireEvent.click(screen.getByRole('button', { name: 'Host' }))
    fireEvent.change(screen.getByLabelText('New skin role name'), { target: { value: 'dentist' } })
    fireEvent.click(screen.getByLabelText('Role agent sales'))
    fireEvent.click(screen.getByLabelText('Role sales files:read'))
    fireEvent.click(screen.getByRole('button', { name: 'Create role' }))
    await waitFor(() => {
      expect(h.daemonCliPost).toHaveBeenCalledWith('skin/roles', {
        name: 'dentist',
        roomAccess: [
          { handle: 'sales', caps: ['thread:read', 'thread:post', 'files:read'] },
        ],
      })
    })
    const posts = h.daemonCliPost.mock.calls.filter((c) => c[0] === 'skin/roles')
    const body = posts[0][1] as { caps?: unknown; rooms?: unknown; appId?: unknown }
    expect(body.caps).toBeUndefined()
    expect(body.rooms).toBeUndefined()
    expect(body.appId).toBeUndefined()
  })

  it('GH#72: the .k2 folder opt-in shows only under files:write, is off by default, and drops with it', async () => {
    expect(SKIN_AGENT_CONFIG_CAP).toBe('files:agentconfig')
    expect(SKIN_AGENT_CONFIG_LABEL).toBe("Also allow writing the agent's .k2 folder and root instruction files (not recommended)")
    expect(SKIN_CAP_CHOICES as readonly string[]).not.toContain('files:agentconfig')
    expect(DEFAULT_SKIN_CAPS as readonly string[]).not.toContain('files:agentconfig')
    expect([...toggleSkinCap(new Set(['files:write', 'files:agentconfig']), 'files:write', false)]).toEqual([])
    expect([...toggleSkinCap(new Set(['files:write']), 'files:agentconfig', true)]).toEqual([
      'files:write',
      'files:agentconfig',
    ])

    render(<SkinAccessSection />)
    await loaded()
    fireEvent.click(screen.getByRole('button', { name: 'Host' }))
    fireEvent.change(screen.getByLabelText('New skin role name'), { target: { value: 'editor' } })
    fireEvent.click(screen.getByLabelText('Role agent sales'))
    const label = 'Role sales agent .k2 folder'
    expect(screen.queryByLabelText(label)).toBeNull()
    fireEvent.click(screen.getByLabelText('Role sales files:write'))
    const box = screen.getByLabelText(label) as HTMLInputElement
    expect(box.checked).toBe(false)
    expect(screen.getAllByText(SKIN_AGENT_CONFIG_LABEL).length).toBeGreaterThan(0)
    // Unticking files:write hides the box and drops the opt-in.
    fireEvent.click(box)
    fireEvent.click(screen.getByLabelText('Role sales files:write'))
    expect(screen.queryByLabelText(label)).toBeNull()
    fireEvent.click(screen.getByLabelText('Role sales files:write'))
    expect((screen.getByLabelText(label) as HTMLInputElement).checked).toBe(false)
    fireEvent.click(screen.getByLabelText(label))
    fireEvent.click(screen.getByRole('button', { name: 'Create role' }))
    await waitFor(() => {
      expect(h.daemonCliPost).toHaveBeenCalledWith('skin/roles', {
        name: 'editor',
        roomAccess: [
          { handle: 'sales', caps: ['thread:read', 'thread:post', 'files:write', 'files:agentconfig'] },
        ],
      })
    })
  })

  it('GH#72: a role without the opt-in never sends files:agentconfig', async () => {
    render(<SkinAccessSection />)
    await loaded()
    fireEvent.click(screen.getByRole('button', { name: 'Host' }))
    fireEvent.change(screen.getByLabelText('New skin role name'), { target: { value: 'writer' } })
    fireEvent.click(screen.getByLabelText('Role agent sales'))
    fireEvent.click(screen.getByLabelText('Role sales files:write'))
    fireEvent.click(screen.getByRole('button', { name: 'Create role' }))
    await waitFor(() => {
      expect(h.daemonCliPost).toHaveBeenCalledWith('skin/roles', {
        name: 'writer',
        roomAccess: [{ handle: 'sales', caps: ['thread:read', 'thread:post', 'files:write'] }],
      })
    })
  })

  it('lists Add an App under Host and opens it as its own pane, not This server', async () => {
    render(<SkinAccessSection />)
    await loaded()
    const rail = screen.getByRole('complementary', { name: 'Apps' })
    const rows = Array.from(rail.querySelectorAll('[data-apps-rail]')).map((el) => el.getAttribute('data-apps-rail'))
    expect(rows.slice(0, 3)).toEqual(['server', 'host', ':add-app'])
    expect(screen.queryByTestId('apps-catalog')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Add an App' }))
    expect(await screen.findByRole('heading', { level: 2, name: 'Add an App' })).toBeTruthy()
    expect(screen.getByTestId('apps-catalog')).toBeTruthy()
    expect(screen.getByRole('button', { name: 'Add an App' }).getAttribute('aria-current')).toBe('page')
    expect(screen.queryByTestId('apps-server')).toBeNull()
    await waitFor(() => expect(h.daemonCliGet.mock.calls.some((c) => c[0] === 'app/catalog')).toBe(true))
    fireEvent.click(screen.getByRole('button', { name: 'This server' }))
    expect(screen.queryByTestId('apps-catalog')).toBeNull()
  })

  it('shows tokens and Hydra only after Host, and never Guests or Leftover Caddy', async () => {
    render(<SkinAccessSection />)
    await loaded()
    expect(screen.queryByRole('heading', { name: 'Guests' })).toBeNull()
    expect(screen.queryByRole('heading', { name: 'Leftover Caddy (optional)' })).toBeNull()
    expect(screen.queryByRole('heading', { name: 'Keys for other sites' })).toBeNull()
    expect(screen.queryByRole('heading', { name: 'Sign-in for other sites' })).toBeNull()
    expect(screen.queryByRole('heading', { name: 'Roles' })).toBeNull()
    expect(screen.queryByLabelText('New skin username')).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Host' }))
    expect(screen.getByRole('heading', { name: 'Roles' })).toBeTruthy()
    expect(screen.getByRole('heading', { name: 'Keys for other sites' })).toBeTruthy()
    expect(screen.getByRole('heading', { name: 'Sign-in for other sites' })).toBeTruthy()
    expect(screen.getByLabelText('New skin role name')).toBeTruthy()
    expect(screen.queryByRole('heading', { name: 'Leftover Caddy (optional)' })).toBeNull()
    expect(screen.queryByRole('heading', { name: 'Guests' })).toBeNull()
    expect(screen.queryByLabelText('New skin username')).toBeNull()
  })

  it('lists cmd and skin from each workspace and resolves workspace grants by project id', async () => {
    h.daemonCliGet.mockImplementation(async (route: string, params?: { project?: string }) => {
      if (route === 'skin/front-door') {
        return { mode: 'connect', connectUrl: 'https://skin.acme.k2.dev', subdomain: 'acme' }
      }
      if (route === 'skin/users') return { users: [USER_ALICE, USER_BOB] }
      if (route === 'skin/roles') return { roles: [] }
      if (route === 'skin-tokens') return { tokens: [KEY_ROW] }
      if (route === 'skin/hydra') return HYDRA_UNSUPPORTED
      if (route === 'projects/list') return [WS_SALES, WS_SUPPORT]
      if (route === 'skin/grants') {
        return {
          grants: [
            {
              id: 'gw',
              subjectKind: 'workspace',
              subjectId: 'proj-sales',
              kind: 'app',
              targetId: 'svc-wiki',
              roleId: null,
              enabled: true,
            },
            {
              id: 'gx',
              subjectKind: 'workspace',
              subjectId: 'not-a-project',
              kind: 'app',
              targetId: 'svc-wiki',
              roleId: null,
              enabled: false,
            },
          ],
        }
      }
      if (route === 'publish/list') {
        if (!params?.project) throw new Error('publish/list without project')
        if (params.project === 'proj-sales') {
          return {
            services: [
              { id: 'svc-wiki', projectId: 'proj-sales', name: 'wiki', kind: 'skin', status: 'running', expose: 'local', url: null },
              { id: 'svc-sh', projectId: 'proj-sales', name: 'shell', kind: 'cmd', status: 'stopped', expose: 'public', url: 'https://sh.example' },
              { id: 'svc-boot', projectId: 'proj-sales', name: 'boot', kind: 'skin', status: 'starting', expose: 'public', url: 'https://boot.example' },
              { id: 'svc-old', projectId: 'proj-sales', name: 'old', kind: 'cmd', status: 'exited', expose: 'public', url: 'https://old.example' },
            ],
          }
        }
        if (params.project === 'proj-support') {
          return {
            services: [
              { id: 'svc-mail', projectId: 'proj-support', name: 'mailer', kind: 'skin', status: 'unhealthy', expose: 'public', url: 'https://m.example' },
            ],
          }
        }
        throw new Error(`unexpected project ${params.project}`)
      }
      // app-mobile-access-v1: the App's People section (its own tests in AppPeopleAccess.test.tsx).
      if (route === 'skin/access') return { app: 'host', agents: [], people: [], devices: [], settings: { listed: false, staySignedInDays: 30 } }
      if (route === 'skin/roles/suggest') return { templates: [] }
      // Tauri core TC-11: the opened App's Releases panel (its own tests in AppReleases.test.tsx).
      if (route === 'app/updates') return { channels: [], releases: [] }
      if (route === 'app/updates/stats') return { ok: true, downloads: { available: false, why: 'none' } }
      throw new Error(`unexpected GET ${route}`)
    })
    h.daemonCliPost.mockRejectedValueOnce(new Error("role 'wiki-editor' already exists"))
    render(<SkinAccessSection />)
    await loaded()
    const publishCalls = h.daemonCliGet.mock.calls.filter((c) => c[0] === 'publish/list')
    expect(publishCalls.map((c) => c[1])).toEqual([
      { project: 'proj-sales' },
      { project: 'proj-support' },
    ])
    // Each App's state in words beside its dot (cmd and skin publishes alike).
    expect(screen.getByRole('button', { name: 'Open wiki' }).textContent).toMatch(/Running · only on this server/)
    expect(screen.getByRole('button', { name: 'Open shell' }).textContent).toMatch(/Stopped/)
    expect(screen.getByRole('button', { name: 'Open boot' }).textContent).toMatch(/Starting/)
    expect(screen.getByRole('button', { name: 'Open old' }).textContent).toMatch(/Stopped/)
    expect(screen.getByRole('button', { name: 'Open mailer' }).textContent).toMatch(/Not healthy/)
    fireEvent.click(screen.getByRole('button', { name: 'Open wiki' }))
    expect(screen.getByRole('heading', { name: 'Roles' })).toBeTruthy()
    expect(screen.getByText('Sales · workspace')).toBeTruthy()
    expect(screen.getByText('not-a-project · workspace')).toBeTruthy()
    expect(screen.getByRole('switch', { name: 'Enable grant gw' }).getAttribute('aria-checked')).toBe('true')
    fireEvent.change(screen.getByLabelText('New skin role name'), { target: { value: 'wiki-editor' } })
    fireEvent.click(screen.getByRole('button', { name: 'Create role' }))
    await waitFor(() => {
      expect(screen.getByRole('alert').textContent).toMatch(/already exists/)
    })
    expect(h.daemonCliPost).toHaveBeenCalledWith('skin/roles', {
      name: 'wiki-editor',
      roomAccess: [],
      appId: 'svc-wiki',
    })
    // Running: the header's one action is Stop.
    expect(screen.queryByRole('button', { name: 'Start wiki' })).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Stop wiki' }))
    await waitFor(() => {
      expect(h.daemonCliPost).toHaveBeenCalledWith('publish/stop', {
        name: 'wiki',
        project: 'proj-sales',
      })
    })
  })

  it('adds an existing person to the selected app as a grants row', async () => {
    const ada = { id: 'p-ada', username: 'ada' }
    const wikiReader = {
      id: 'role-wiki',
      name: 'wiki-reader',
      appId: 'svc-wiki',
      roomAccess: [],
    }
    const dentist = { id: 'role-1', name: 'dentist', roomAccess: [] }
    h.daemonCliGet.mockImplementation(async (route: string, params?: { project?: string }) => {
      if (route === 'skin/users') return { users: [ada] }
      if (route === 'skin/roles') return { roles: [wikiReader, dentist] }
      if (route === 'skin-tokens') return { tokens: [] }
      if (route === 'skin/hydra') return HYDRA_UNSUPPORTED
      if (route === 'projects/list') return [WS_SALES]
      if (route === 'skin/grants') return { grants: [] }
      if (route === 'publish/list') {
        if (params?.project !== 'proj-sales') throw new Error(`unexpected project ${params?.project}`)
        return {
          services: [
            { id: 'svc-wiki', projectId: 'proj-sales', name: 'wiki', kind: 'skin', status: 'running', expose: 'local', url: null },
          ],
        }
      }
      // app-mobile-access-v1: the App's People section (its own tests in AppPeopleAccess.test.tsx).
      if (route === 'skin/access') return { app: 'host', agents: [], people: [], devices: [], settings: { listed: false, staySignedInDays: 30 } }
      if (route === 'skin/roles/suggest') return { templates: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    render(<SkinAccessSection />)
    await loaded()
    expect(screen.queryByRole('heading', { name: 'Keys for other sites' })).toBeNull()
    fireEvent.click(screen.getByRole('button', { name: 'Open wiki' }))
    expect(screen.queryByRole('heading', { name: 'Keys for other sites' })).toBeNull()
    expect(screen.queryByRole('heading', { name: 'Sign-in for other sites' })).toBeNull()
    fireEvent.click(screen.getByLabelText('App user'))
    fireEvent.click(screen.getByRole('button', { name: 'ada' }))
    fireEvent.click(screen.getByLabelText('App user role'))
    const roleMenu = screen.getByTestId('setting-dropdown-menu')
    const roleNames = [...roleMenu.querySelectorAll('button')].map((b) => b.textContent)
    expect(roleNames).toContain('wiki-reader')
    expect(roleNames).not.toContain('dentist')
    fireEvent.click(screen.getByRole('button', { name: 'wiki-reader' }))
    fireEvent.click(screen.getByRole('button', { name: 'Add user' }))
    await waitFor(() => {
      expect(h.daemonCliPost).toHaveBeenCalledWith('skin/grants', {
        subjectKind: 'principal',
        subjectId: 'p-ada',
        kind: 'app',
        targetId: 'svc-wiki',
        roleId: 'role-wiki',
      })
    })
    expect(h.daemonCliPost.mock.calls.map((c) => c[0])).not.toContain('skin/users')
  })

  it('lists this server’s logins in their own group and gives one a login on the App, never touching their server sign-in', async () => {
    const ada = { id: 'p-ada', username: 'ada', boxLogin: false }
    const bo = { id: 'p-bo', username: 'bo', boxLogin: true }
    const cy = { id: 'p-cy', username: 'cy', boxLogin: true }
    const wikiReader = { id: 'role-wiki', name: 'wiki-reader', appId: 'svc-wiki', roomAccess: [] }
    h.daemonCliGet.mockImplementation(async (route: string, params?: { project?: string }) => {
      if (route === 'skin/users') return { users: [ada, bo, cy] }
      if (route === 'skin/roles') return { roles: [wikiReader] }
      if (route === 'skin-tokens') return { tokens: [] }
      if (route === 'skin/hydra') return HYDRA_UNSUPPORTED
      if (route === 'projects/list') return [WS_SALES]
      if (route === 'skin/grants') {
        return {
          grants: [
            // cy already has a login on wiki: their role changes on their row, not here.
            { id: 'g-cy-wiki', subjectKind: 'principal', subjectId: 'p-cy', kind: 'app', targetId: 'svc-wiki', roleId: 'role-wiki', scope: null, enabled: true },
            { id: 'g-bo-host', subjectKind: 'principal', subjectId: 'p-bo', kind: 'app', targetId: 'host', roleId: null, scope: '[]', enabled: true },
          ],
        }
      }
      if (route === 'publish/list') {
        if (params?.project !== 'proj-sales') throw new Error(`unexpected project ${params?.project}`)
        return {
          services: [{ id: 'svc-wiki', projectId: 'proj-sales', name: 'wiki', kind: 'skin', status: 'running', expose: 'local', url: null }],
        }
      }
      if (route === 'skin/access') return { app: 'host', agents: [], people: [], devices: [], settings: { listed: false, staySignedInDays: 30 } }
      if (route === 'skin/roles/suggest') return { templates: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    render(<SkinAccessSection />)
    await loaded()
    fireEvent.click(screen.getByRole('button', { name: 'Open wiki' }))
    expect(screen.getByText(/This server’s logins are listed too/)).toBeTruthy()
    fireEvent.click(screen.getByLabelText('App user'))
    const menu = screen.getByTestId('setting-dropdown-menu')
    expect(menu.textContent).toContain('App users')
    expect(menu.textContent).toContain('This server’s logins')
    const names = [...menu.querySelectorAll('button')].map((b) => b.textContent)
    expect(names).toEqual(['ada', 'bo'])
    // The group headings come in that order: App users, then the server's logins.
    expect(menu.textContent!.indexOf('App users')).toBeLessThan(menu.textContent!.indexOf('This server’s logins'))
    expect(menu.textContent!.indexOf('This server’s logins')).toBeLessThan(menu.textContent!.indexOf('bo'))
    fireEvent.click(screen.getByRole('button', { name: 'bo' }))
    fireEvent.click(screen.getByLabelText('App user role'))
    fireEvent.click(screen.getByRole('button', { name: 'wiki-reader' }))
    fireEvent.click(screen.getByRole('button', { name: 'Add user' }))
    await waitFor(() => {
      expect(h.daemonCliPost).toHaveBeenCalledWith('skin/grants', {
        subjectKind: 'principal',
        subjectId: 'p-bo',
        kind: 'app',
        targetId: 'svc-wiki',
        roleId: 'role-wiki',
      })
    })
    expect(h.daemonCliPost.mock.calls.map((c) => c[0])).not.toContain('skin/grants/host')
  })

  it('appPeopleChoices: one flat list with no server logins, and on Host', () => {
    const users = [
      { id: 'p-a', username: 'a', defaultRooms: [], defaultRoomHandles: [], hasPassword: false, roleId: null, roleName: null, email: null, boxLogin: false },
      { id: 'p-b', username: 'b', defaultRooms: [], defaultRoomHandles: [], hasPassword: false, roleId: null, roleName: null, email: null },
      { id: 'p-c', username: 'c', defaultRooms: [], defaultRoomHandles: [], hasPassword: false, roleId: null, roleName: null, email: null, boxLogin: true },
    ]
    expect(appPeopleChoices(users.slice(0, 2), [], 'svc-wiki')).toEqual([
      { value: 'p-a', label: 'a' },
      { value: 'p-b', label: 'b' },
    ])
    // Host is the server sign-in itself: no groups; who has it already is left out.
    expect(appPeopleChoices(users, [{ subjectKind: 'principal', subjectId: 'p-c' }], 'host')).toEqual([
      { value: 'p-a', label: 'a' },
      { value: 'p-b', label: 'b' },
    ])
  })

  it('S24: App detail says logins are per App, shows role-less rooms, a waiting helper, and copies box logins', async () => {
    const ada = { id: 'p-ada', username: 'ada' }
    h.daemonCliGet.mockImplementation(async (route: string, params?: { project?: string }) => {
      if (route === 'skin/users') return { users: [ada] }
      if (route === 'skin/roles') return { roles: [] }
      if (route === 'skin-tokens') return { tokens: [] }
      if (route === 'skin/hydra') return HYDRA_UNSUPPORTED
      if (route === 'projects/list') return [WS_SALES, WS_SUPPORT]
      if (route === 'skin/grants') {
        return {
          grants: [
            {
              id: 'g-ada-wiki',
              subjectKind: 'principal',
              subjectId: 'p-ada',
              kind: 'app',
              targetId: 'svc-wiki',
              roleId: null,
              scope: '["proj-support"]',
              enabled: true,
              createdBy: 'upgrade:0.45.5',
            },
          ],
        }
      }
      if (route === 'publish/list') {
        if (params?.project === 'proj-sales') {
          return {
            services: [
              {
                id: 'svc-wiki',
                projectId: 'proj-sales',
                name: 'wiki',
                kind: 'skin',
                status: 'running',
                expose: 'local',
                url: null,
                helperNeedsRestart: true,
              },
            ],
          }
        }
        return { services: [] }
      }
      // app-mobile-access-v1: the App's People section (its own tests in AppPeopleAccess.test.tsx).
      if (route === 'skin/access') return { app: 'host', agents: [], people: [], devices: [], settings: { listed: false, staySignedInDays: 30 } }
      if (route === 'skin/roles/suggest') return { templates: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    h.daemonCliPost.mockResolvedValue({ ok: true, app: 'svc-wiki', added: [] })
    render(<SkinAccessSection />)
    await loaded()
    fireEvent.click(screen.getByRole('button', { name: 'Open wiki' }))
    expect(screen.getByText(/Only the people here can sign in to this App/)).toBeTruthy()
    expect(screen.getByText(/Waiting for a restart/).getAttribute('role')).toBe('status')
    expect(screen.getByText('No role yet, so they reach only Support’s Thread.')).toBeTruthy()
    fireEvent.click(screen.getByRole('button', { name: 'Add them all' }))
    await waitFor(() => {
      expect(h.daemonCliPost).toHaveBeenCalledWith('skin/grants/copy-host', { app: 'svc-wiki' })
    })
    // The host row has no copy-host button (it IS the box login).
    fireEvent.click(screen.getByRole('button', { name: 'Host' }))
    expect(screen.queryByRole('button', { name: 'Add them all' })).toBeNull()
  })
})

describe('TUWA10: Settings → Apps reads the shared cap table', () => {
  it('SKIN_CAP_LABELS equals today’s twelve labels, word for word', () => {
    expect(SKIN_CAP_LABELS).toEqual({
      'thread:read': 'Read the Thread',
      'thread:post': 'Post to the Thread',
      'files:read': 'Read files (also shows heartbeat instructions)',
      'files:write': "Write files (not the agent's .k2 folder or root CLAUDE.md, AGENTS.md, GEMINI.md)",
      'tickets:read': 'Read tickets and get live ticket updates',
      'tickets:post': 'Open, answer, assign and set status on tickets',
      'wiki:read': 'Read the wiki',
      'store:read': 'Read the workspace store',
      'store:write': 'Change dump-table rows',
      'activity:read': 'See when the agent is working',
      'heartbeats:read': 'See heartbeats: schedule, next fire, history',
      'heartbeats:write': 'Add, edit, turn on or off, archive and fire heartbeats',
      'agent:identity': "Change the agent's name, color and picture",
      'agent:handle': "Change the agent's handle (its address)",
      'files:download': 'Download Thread files (a save, not just a view)',
    })
  })

  it('A1: chat caps are role-line only, never default, gated by the server, and voice:video rides voice:join', () => {
    expect(SKIN_CHAT_CAPS).toEqual(['chat:read', 'chat:post', 'chat:respond', 'voice:join', 'voice:video'])
    for (const cap of SKIN_CHAT_CAPS) {
      expect(DEFAULT_SKIN_CAPS as readonly string[]).not.toContain(cap)
      expect(SKIN_CAP_CHOICES as readonly string[]).not.toContain(cap)
      expect(ROLE_CAP_LABELS[cap].length).toBeGreaterThan(0)
    }
    const base = skinCapChoices(true, true, true)
    expect(roleCapChoices(base, false)).toEqual(base)
    expect(roleCapChoices(base, true)).toEqual([...base, ...SKIN_CHAT_CAPS])
    const on = toggleSkinCap(new Set(['thread:read']), 'voice:video', true)
    expect([...on].sort()).toEqual(['thread:read', 'voice:join', 'voice:video'])
    const off = toggleSkinCap(on, 'voice:join', false)
    expect([...off]).toEqual(['thread:read'])
    expect([...toggleSkinCap(on, 'voice:video', false)].sort()).toEqual(['thread:read', 'voice:join'])
  })

  it('Sew 0.9.0: Record rides Voice like video, and shows only on a server that takes voice:record', () => {
    const base = skinCapChoices(true, true, true)
    expect(roleCapChoices(base, true)).not.toContain(SKIN_RECORD_CAP)
    expect(roleCapChoices(base, true, true)).toEqual([...base, ...SKIN_CHAT_CAPS, 'voice:record'])
    expect(roleCapChoices(base, false, true)).toEqual(base)
    expect(ROLE_CAP_LABELS[SKIN_RECORD_CAP]).toContain('each person still consents')
    const on = toggleSkinCap(new Set(['thread:read']), 'voice:record', true)
    expect([...on].sort()).toEqual(['thread:read', 'voice:join', 'voice:record'])
    expect([...toggleSkinCap(on, 'voice:join', false)]).toEqual(['thread:read'])
    expect([...toggleSkinCap(on, 'voice:record', false)].sort()).toEqual(['thread:read', 'voice:join'])
  })

  it('files:download is its own group, never default, never a files cap, and gated by the server', () => {
    expect(SKIN_DOWNLOAD_CAPS).toEqual(['files:download'])
    expect(DEFAULT_SKIN_CAPS).not.toContain('files:download')
    expect(SKIN_FILE_CAPS).not.toContain('files:download')
    expect(skinCapChoices(true, true, true)).toContain('files:download')
    const older = skinCapChoices(true, true, false)
    expect(older).not.toContain('files:download')
    expect(older.length).toBe(SKIN_CAP_CHOICES.length - 1)
  })

  it('agent identity caps are their own pair, never default, and gated by agent-identity', async () => {
    expect(SKIN_AGENT_IDENTITY_CAPS).toEqual(['agent:identity', 'agent:handle'])
    expect(DEFAULT_SKIN_CAPS).not.toContain('agent:identity')
    expect(DEFAULT_SKIN_CAPS).not.toContain('agent:handle')
    const older = skinCapChoices(true, false)
    expect(older).not.toContain('agent:identity')
    expect(older).not.toContain('agent:handle')
    expect(older).toContain('heartbeats:write')
    expect(older.length).toBe(SKIN_CAP_CHOICES.length - 2)
    const oldest = skinCapChoices(false, false)
    expect(oldest.length).toBe(SKIN_CAP_CHOICES.length - 4)

    h.daemonCliPost.mockImplementation(async (route: string) => {
      if (route === 'skin-tokens') {
        return { id: 'tok-id', prefix: 'k2skn_idid', name: 'kiosk', secret: 'k2skn_IDSECRET' }
      }
      return { ok: true }
    })
    render(<SkinAccessSection />)
    await openHost()
    const ident = screen.getByLabelText('Mint cap agent:identity') as HTMLInputElement
    const handle = screen.getByLabelText('Mint cap agent:handle') as HTMLInputElement
    expect(ident.checked).toBe(false)
    expect(handle.checked).toBe(false)
    expect(ident.closest('label')?.getAttribute('title')).toBe(SKIN_CAP_LABELS['agent:identity'])
    fireEvent.change(screen.getByLabelText('Key name'), { target: { value: 'kiosk' } })
    fireEvent.click(screen.getByLabelText('Mint agent sales'))
    fireEvent.click(ident)
    fireEvent.click(screen.getByRole('button', { name: 'Create key' }))
    await waitFor(() => {
      expect(screen.getByText('k2skn_IDSECRET')).not.toBeNull()
    })
    const mintCall = h.daemonCliPost.mock.calls.find((c) => c[0] === 'skin-tokens')
    expect(mintCall).toBeTruthy()
    const body = mintCall![1] as { caps: string[] }
    expect(body.caps).toEqual(['thread:read', 'thread:post', 'agent:identity'])
  })
})
