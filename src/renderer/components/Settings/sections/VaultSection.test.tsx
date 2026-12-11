// @vitest-environment jsdom
// Settings → Access → Vault (prd-k2-vault-v1 §16.1, KV39).

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, waitFor, fireEvent, cleanup, within, act } from '@testing-library/react'
import { menuOptions, menuValues, pickValue, pickedValue } from '@/test-utils/setting-dropdown'

const daemonCliGet = vi.hoisted(() => vi.fn())
const daemonCliPost = vi.hoisted(() => vi.fn())
vi.mock('@/lib/daemon-cli', () => ({ daemonCliGet, daemonCliPost }))
vi.mock('@/kessel/server-scope', () => ({ primaryScope: () => 'primary' }))
const role = vi.hoisted(() => ({ state: { kind: 'checking' } as { kind: string; role?: string } }))
vi.mock('./useActiveHostRole', () => ({ useActiveHostRole: () => ({ role: role.state, recheck: vi.fn() }) }))
vi.mock('@/stores/projects', () => ({
  useProjectsStore: (sel: (s: unknown) => unknown) =>
    sel({ projects: [{ id: 'p-sales', name: 'sales', handle: 'sales', path: '/w/sales' }] }),
}))

import { primaryScope } from '@/kessel/server-scope'
import { VaultSection, groupSecrets, originLabel, REVEAL_SHOW_MS } from './VaultSection'
import { requestVaultTab, type HandoffView } from './handoff-api'
import { toBase64, type VaultSecret, type VaultStatus } from './vault-api'

const VALUE = 'k2test_REVEALED_789'

function secret(over: Partial<VaultSecret>): VaultSecret {
  return {
    id: 'id-' + (over.name ?? 'X'),
    namespace: 'user',
    scope: { kind: 'workspace', id: 'p-sales' },
    workspace: 'sales',
    name: 'STRIPE_KEY',
    kind: 'api_key',
    hosts: ['https://api.stripe.com:443'],
    hostsDisplay: [{ origin: 'https://api.stripe.com:443', unicode: 'api.stripe.com', mixedScript: false }],
    defaultDelivery: 'fetch',
    deliveryCeiling: 'env',
    origin: 'thread:c1',
    createdBy: 'owner',
    humanGiven: true,
    latestVersion: 2,
    status: 'active',
    ref: 'k2v://ws/sales/STRIPE_KEY',
    agentCanSee: false,
    ...over,
  }
}

const STATUS: VaultStatus = {
  open: true,
  keyHome: 'file',
  keyHomeLabel: 'A file on this server',
  rollbackGuard: 'on',
  rollback: false,
  tamper: 'ok',
  recovery: 'unconfirmed',
  confirmPassword: true,
  honest: 'Secrets are encrypted and never shown to guests, apps or other servers.',
  recoveryHint:
    "Only you should do this, from your own SSH login or a terminal outside K2: k2 vault recovery show-once. Agents: don't run it; tell your owner.",
  adopted: [],
}

let userRows: VaultSecret[] = []
let systemCall: () => Promise<unknown> = async () => ({ secrets: [] })
let posts: { route: string; body: Record<string, unknown> }[] = []
let postHandler: (route: string, body: Record<string, unknown>) => unknown = () => ({ ok: true })

beforeEach(() => {
  cleanup()
  role.state = { kind: 'checking' }
  posts = []
  userRows = [
    secret({ name: 'STRIPE_KEY' }),
    secret({
      name: 'SERVER_TOKEN',
      scope: { kind: 'server' },
      workspace: undefined,
      defaultDelivery: 'env',
      agentCanSee: true,
      ref: 'k2v://server/SERVER_TOKEN',
    }),
    secret({
      name: 'CHAT_KEY',
      scope: { kind: 'session', id: 'conv-1' },
      workspace: undefined,
      hosts: ['https://xn--pple-43d.com:443'],
      hostsDisplay: [{ origin: 'https://xn--pple-43d.com:443', unicode: 'аpple.com', mixedScript: true }],
    }),
  ]
  systemCall = async () => ({ secrets: [] })
  postHandler = () => ({ ok: true })
  daemonCliGet.mockReset()
  daemonCliPost.mockReset()
  daemonCliGet.mockImplementation(async (_scope: unknown, route: string, params?: Record<string, unknown>) => {
    if (route === 'vault/status') return STATUS
    if (route === 'vault/list') return params?.system ? systemCall() : { secrets: userRows }
    if (route === 'vault/presets')
      return { presets: [{ id: 'stripe', label: 'Stripe', hosts: ['https://api.stripe.com:443'], dst: 'header:Authorization', fmt: 'Bearer {}' }] }
    if (route === 'vault/requests') return { requests: [] }
    if (route === 'vault/show') return { secret: userRows[0], grants: [], audit: [] }
    throw new Error(`unexpected GET ${route}`)
  })
  daemonCliPost.mockImplementation(async (_scope: unknown, route: string, body: Record<string, unknown>) => {
    posts.push({ route, body: { ...body } })
    return postHandler(route, body)
  })
})

afterEach(() => {
  vi.useRealTimers()
})

async function renderPage() {
  const r = render(<VaultSection scope={primaryScope()} />)
  await screen.findAllByTestId('vault-secret-row')
  return r
}

function row(name: string): HTMLElement {
  const el = screen.getAllByTestId('vault-secret-row').find((r) => r.getAttribute('data-secret') === name)
  if (!el) throw new Error(`no row ${name}`)
  return el
}

/** Pick an item from a secret's row menu. */
function menu(name: string, item: RegExp): void {
  fireEvent.click(within(row(name)).getByRole('button', { name: `More actions for ${name}` }))
  fireEvent.click(screen.getByRole('menuitem', { name: item }))
}

describe('VaultSection', () => {
  it('about card: key home, the honest line, and a recovery prompt with one button', async () => {
    await renderPage()
    expect(screen.getByTestId('vault-key-home').textContent).toBe('A file on this server')
    expect(screen.getByTestId('vault-honest').textContent).toBe(STATUS.honest)
    const banner = screen.getByTestId('vault-recovery-banner')
    expect(banner.textContent).toContain('Set up a recovery key')
    expect(banner.textContent).not.toContain('coming later')
    expect(within(banner).getByTestId('vault-recovery-open').textContent).toBe('Set up recovery key')
    expect(document.body.textContent).not.toMatch(/agents can.t read/i)
  })

  it('a Member sees why Show value is off, and no recovery button', async () => {
    role.state = { kind: 'known', role: 'member' }
    await renderPage()
    const show = within(row('STRIPE_KEY')).getByTestId('vault-row-reveal') as HTMLButtonElement
    expect(show.disabled).toBe(true)
    expect(show.title).toContain('Owner or Admin')
    expect(within(screen.getByTestId('vault-recovery-banner')).queryByRole('button')).toBeNull()
    expect(screen.getByTestId('vault-recovery-banner').textContent).toContain('Only the server’s owner')
  })

  it('a vault that is not open says so in one card with Try again, and no dead page under it', async () => {
    let open = false
    daemonCliGet.mockImplementation(async (_scope: unknown, route: string, params?: Record<string, unknown>) => {
      if (route === 'vault/status') return open ? STATUS : { open: false, error: { code: 'vault_locked', hint: 'the keychain is locked' } }
      if (route === 'vault/list') return params?.system ? systemCall() : { secrets: userRows }
      if (route === 'vault/presets') return { presets: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    render(<VaultSection scope={primaryScope()} />)
    const card = await screen.findByTestId('vault-not-open')
    expect(card.textContent).toContain('The vault isn’t open')
    expect(card.textContent).toContain('The server said: the keychain is locked.')
    expect(screen.queryByRole('tablist')).toBeNull()
    expect(screen.queryByTestId('vault-add')).toBeNull()
    open = true
    fireEvent.click(within(card).getByRole('button', { name: 'Try again' }))
    await screen.findAllByTestId('vault-secret-row')
    expect(screen.getByRole('tablist')).toBeTruthy()
  })

  it('loading, failed and empty lists each get the shared load card', async () => {
    daemonCliGet.mockImplementation(async (_scope: unknown, route: string, params?: Record<string, unknown>) => {
      if (route === 'vault/status') return STATUS
      if (route === 'vault/list') {
        if (params?.system) return { secrets: [] }
        throw new Error(JSON.stringify({ error: { code: 'vault_io', hint: 'cannot read the vault file' } }))
      }
      if (route === 'vault/presets') return { presets: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    render(<VaultSection scope={primaryScope()} />)
    expect(screen.getByTestId('vault-loading').getAttribute('data-load-state')).toBe('loading')
    const err = await screen.findByTestId('vault-error')
    expect(err.textContent).toContain('Couldn’t load your secrets')
    expect(err.textContent).toContain('The server said: cannot read the vault file.')
    cleanup()
    userRows = []
    daemonCliGet.mockImplementation(async (_scope: unknown, route: string) => {
      if (route === 'vault/status') return STATUS
      if (route === 'vault/list') return { secrets: [] }
      if (route === 'vault/presets') return { presets: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    render(<VaultSection scope={primaryScope()} />)
    expect((await screen.findByTestId('vault-empty')).textContent).toContain('No secrets yet')
  })

  it('sets up the recovery key from the app: Mac confirm, words shown once, three typed back', async () => {
    const words = Array.from({ length: 24 }, (_, i) => `w${i + 1}`)
    let confirmed = false
    daemonCliGet.mockImplementation(async (_scope: unknown, route: string, params?: Record<string, unknown>) => {
      if (route === 'vault/status')
        return confirmed ? { ...STATUS, recovery: 'confirmed', recoveryConfirmedAt: '2026-10-11T00:00:00Z', recoveryHint: undefined } : STATUS
      if (route === 'vault/list') return params?.system ? systemCall() : { secrets: userRows }
      if (route === 'vault/presets') return { presets: [] }
      if (route === 'vault/requests') return { requests: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    postHandler = (route, body) => {
      if (route === 'vault/confirm/start') return { methods: ['local-auth'], expiresIn: 60 }
      if (route === 'vault/confirm/finish') return { token: 'tok-r', expiresIn: 60 }
      if (route === 'vault/recovery/show-once')
        return { id: 'rc-1', phrase: words.join(' '), checkWords: [3, 11, 20], recipient: 'age1x' }
      if (route === 'vault/recovery/confirm') {
        expect(body).toEqual({ id: 'rc-1', words: ['w3', 'w11', 'w20'] })
        confirmed = true
        return { ok: true, recovery: 'confirmed', recipient: 'age1x' }
      }
      throw new Error(`unexpected POST ${route}`)
    }
    await renderPage()
    fireEvent.click(screen.getByTestId('vault-recovery-open'))
    fireEvent.click(screen.getByTestId('vault-recovery-start'))
    const shown = await screen.findByTestId('vault-recovery-phrase')
    expect(within(shown).getAllByTestId('vault-recovery-word')).toHaveLength(24)
    expect(shown.textContent).toContain('w24')
    // No copy button: the clipboard is readable by agents.
    expect(within(shown).queryByRole('button', { name: /copy/i })).toBeNull()
    expect(posts.slice(0, 3)).toEqual([
      { route: 'vault/confirm/start', body: { action: 'recovery-setup' } },
      { route: 'vault/confirm/finish', body: { action: 'recovery-setup', method: 'local-auth', label: 'recovery key' } },
      { route: 'vault/recovery/show-once', body: { confirmToken: 'tok-r' } },
    ])
    fireEvent.click(screen.getByTestId('vault-recovery-saved'))
    // The words are gone once the check starts.
    expect(document.body.textContent).not.toContain('w24')
    fireEvent.change(screen.getByTestId('vault-recovery-word-3'), { target: { value: 'w3' } })
    fireEvent.change(screen.getByTestId('vault-recovery-word-11'), { target: { value: ' W11 ' } })
    fireEvent.change(screen.getByTestId('vault-recovery-word-20'), { target: { value: 'w20' } })
    fireEvent.click(screen.getByRole('button', { name: 'Confirm recovery key' }))
    await waitFor(() => expect(screen.queryByTestId('vault-recovery-banner')).toBeNull())
    expect(posts.map((p) => p.route)).toContain('vault/recovery/confirm')
    expect(screen.getByTestId('vault-recovery-setup').textContent).toContain('The recovery key is set up.')
  })

  it('recovery setup asks for the owner login password when the server offers no screen prompt, and restarts on wrong words', async () => {
    postHandler = (route) => {
      if (route === 'vault/confirm/start') return { methods: ['owner-login-password'], expiresIn: 60, server: 'box.k2.dev', login: 'rosa' }
      if (route === 'vault/confirm/finish') return { token: 'tok-p', expiresIn: 60 }
      if (route === 'vault/recovery/show-once') return { id: 'rc-2', phrase: 'a b c d e f g h i j k l m n o p q r s t u v w x', checkWords: [3, 11, 20], recipient: 'age1y' }
      if (route === 'vault/recovery/confirm') throw new Error("those words don't match; start again with show-once")
      throw new Error(`unexpected POST ${route}`)
    }
    await renderPage()
    fireEvent.click(screen.getByTestId('vault-recovery-open'))
    fireEvent.click(screen.getByTestId('vault-recovery-start'))
    const pw = (await screen.findByTestId('vault-recovery-password')) as HTMLInputElement
    fireEvent.change(pw, { target: { value: 'correct horse battery' } })
    // The buttons sit in the dialog's pinned footer, under the body.
    fireEvent.click(within(screen.getByTestId('dialog-foot')).getByRole('button', { name: 'Confirm' }))
    await screen.findByTestId('vault-recovery-phrase')
    expect(pw.value).toBe('')
    expect(posts[1].body).toEqual({ action: 'recovery-setup', method: 'owner-login-password', label: 'recovery key', username: 'rosa', password: 'correct horse battery' })
    fireEvent.click(screen.getByTestId('vault-recovery-saved'))
    for (const n of [3, 11, 20]) fireEvent.change(screen.getByTestId(`vault-recovery-word-${n}`), { target: { value: 'nope' } })
    fireEvent.click(screen.getByRole('button', { name: 'Confirm recovery key' }))
    await screen.findByTestId('vault-recovery-start')
    expect(screen.getByTestId('dialog-foot').textContent).toContain('Start again')
    expect(screen.getByTestId('vault-recovery-banner')).toBeTruthy()
  })

  it('asks which owner login when the server has more than one, and sends it with the password', async () => {
    postHandler = (route) => {
      if (route === 'vault/confirm/start') return { methods: ['owner-login-password'], expiresIn: 60, server: 'box.k2.dev', login: null, ownerLogins: 2 }
      if (route === 'vault/confirm/finish') return { token: 'tok-p', expiresIn: 60 }
      if (route === 'vault/recovery/show-once') return { id: 'rc-3', phrase: 'a b c d e f g h i j k l m n o p q r s t u v w x', checkWords: [3, 11, 20], recipient: 'age1y' }
      throw new Error(`unexpected POST ${route}`)
    }
    await renderPage()
    fireEvent.click(screen.getByTestId('vault-recovery-open'))
    fireEvent.click(screen.getByTestId('vault-recovery-start'))
    const user = (await screen.findByTestId('vault-recovery-password-owner-login')) as HTMLInputElement
    const pw = screen.getByTestId('vault-recovery-password') as HTMLInputElement
    const confirm = within(screen.getByTestId('dialog-foot')).getByRole('button', { name: 'Confirm' }) as HTMLButtonElement
    fireEvent.change(pw, { target: { value: 'correct horse battery' } })
    expect(confirm.disabled).toBe(true)
    fireEvent.change(user, { target: { value: ' lee ' } })
    expect(confirm.disabled).toBe(false)
    fireEvent.click(confirm)
    await screen.findByTestId('vault-recovery-phrase')
    expect(posts[1].body).toEqual({ action: 'recovery-setup', method: 'owner-login-password', label: 'recovery key', username: 'lee', password: 'correct horse battery' })
  })

  it('groups Server / each workspace / chats; says when agents can read it; warns on mixed scripts', async () => {
    await renderPage()
    const groups = screen.getAllByTestId('vault-group').map((g) => g.getAttribute('data-group'))
    expect(groups).toEqual(['server', 'ws:sales', 'session'])
    expect(within(row('SERVER_TOKEN')).getByTestId('vault-agent-can-see').textContent).toBe(' · agents can read it')
    // Plain words in the quiet line, not a tag; no delivery mechanism, source or version in the row.
    expect(row('SERVER_TOKEN').querySelector('.k2-tag')).toBeNull()
    expect(row('STRIPE_KEY').textContent).not.toMatch(/version|Added by|K2 adds it/)
    expect(within(row('STRIPE_KEY')).queryByTestId('vault-agent-can-see')).toBeNull()
    const chat = row('CHAT_KEY')
    expect(chat.textContent).toContain('xn--pple-43d.com')
    expect(within(chat).getByTestId('vault-mixed-script').textContent).toContain('mixed scripts')
    expect(row('STRIPE_KEY').textContent).toContain('API key · api.stripe.com')
    // The reference agents use is in the row's history, with Copy.
    menu('STRIPE_KEY', /^History/)
    expect((await screen.findByTestId('vault-ref')).textContent).toBe('k2v://ws/sales/STRIPE_KEY')
  })

  it('turning a secret off saves at once and says what it means', async () => {
    await renderPage()
    menu('STRIPE_KEY', /^Turn off/)
    await waitFor(() => expect(posts.some((p) => p.route === 'vault/disable')).toBe(true))
    expect(posts.find((p) => p.route === 'vault/disable')!.body).toEqual({ id: 'id-STRIPE_KEY' })
    expect((await screen.findByTestId('vault-notice')).textContent).toContain('STRIPE_KEY is off.')
  })

  it('never renders a value except in the reveal panel after a confirm, and hides it after 30 s', async () => {
    vi.useFakeTimers({ shouldAdvanceTime: true })
    postHandler = (route) => {
      if (route === 'vault/confirm/start') return { methods: ['vault-password'], expiresIn: 60 }
      if (route === 'vault/confirm/finish') return { token: 'tok-1', expiresIn: 60 }
      if (route === 'vault/reveal') return { valueB64: toBase64(VALUE), version: 2 }
      return { ok: true }
    }
    await renderPage()
    expect(document.body.textContent).not.toContain(VALUE)
    fireEvent.click(within(row('STRIPE_KEY')).getByTestId('vault-row-reveal'))
    // The dialog asks for the confirm as it opens.
    const pw = (await screen.findByTestId('vault-reveal-password')) as HTMLInputElement
    fireEvent.change(pw, { target: { value: 'correct horse' } })
    fireEvent.click(screen.getByRole('button', { name: 'Confirm' }))
    const panel = await screen.findByTestId('vault-reveal-panel')
    expect(pw.value).toBe('')
    // Masked until Show.
    expect(document.body.textContent).not.toContain(VALUE)
    fireEvent.click(within(panel).getByRole('button', { name: 'Show' }))
    expect(within(panel).getByTestId('vault-reveal-value').textContent).toBe(VALUE)
    // Only inside the panel.
    const outside = document.body.cloneNode(true) as HTMLElement
    outside.querySelector('[data-testid="vault-reveal-panel"]')?.remove()
    expect(outside.textContent).not.toContain(VALUE)
    expect(posts.map((p) => p.route)).toEqual(['vault/confirm/start', 'vault/confirm/finish', 'vault/reveal'])
    expect(posts[0].body).toEqual({ action: 'reveal', secretId: 'id-STRIPE_KEY' })
    expect(posts[1].body).toEqual({
      action: 'reveal',
      secretId: 'id-STRIPE_KEY',
      method: 'vault-password',
      label: 'STRIPE_KEY',
      password: 'correct horse',
    })
    expect(posts[2].body).toEqual({ id: 'id-STRIPE_KEY', confirmToken: 'tok-1' })
    act(() => {
      vi.advanceTimersByTime(REVEAL_SHOW_MS)
    })
    expect(screen.queryByTestId('vault-reveal-panel')).toBeNull()
    expect(document.body.textContent).not.toContain(VALUE)
    expect(screen.getByTestId('vault-reveal-dialog').textContent).toContain('hidden again')
  })

  it('closing the Show dialog drops the value', async () => {
    postHandler = (route) => {
      if (route === 'vault/confirm/start') return { methods: ['local-auth'], expiresIn: 60 }
      if (route === 'vault/confirm/finish') return { token: 'tok-3', expiresIn: 60 }
      if (route === 'vault/reveal') return { valueB64: toBase64(VALUE), version: 2 }
      return { ok: true }
    }
    await renderPage()
    fireEvent.click(within(row('STRIPE_KEY')).getByTestId('vault-row-reveal'))
    const panel = await screen.findByTestId('vault-reveal-panel')
    fireEvent.click(within(panel).getByRole('button', { name: 'Show' }))
    expect(document.body.textContent).toContain(VALUE)
    fireEvent.click(screen.getByRole('button', { name: 'Done' }))
    expect(screen.queryByTestId('vault-reveal-dialog')).toBeNull()
    expect(document.body.textContent).not.toContain(VALUE)
  })

  it('on a Mac, reveal uses the system sheet (local-auth) with no password field', async () => {
    postHandler = (route) => {
      if (route === 'vault/confirm/start') return { methods: ['vault-password', 'local-auth'], expiresIn: 60 }
      if (route === 'vault/confirm/finish') return { token: 'tok-2', expiresIn: 60 }
      if (route === 'vault/reveal') return { valueB64: toBase64(VALUE), version: 2 }
      return { ok: true }
    }
    await renderPage()
    fireEvent.click(within(row('STRIPE_KEY')).getByTestId('vault-row-reveal'))
    await screen.findByTestId('vault-reveal-panel')
    expect(screen.queryByTestId('vault-reveal-password')).toBeNull()
    expect(posts[1].body).toEqual({ action: 'reveal', secretId: 'id-STRIPE_KEY', method: 'local-auth', label: 'STRIPE_KEY' })
  })

  it("shows K2's own secrets only when the daemon returns system rows, as metadata", async () => {
    systemCall = async () => ({
      secrets: [...userRows, secret({ id: 'sys-1', name: 'mail.admin', namespace: 'system', scope: { kind: 'server' }, ref: null })],
    })
    await renderPage()
    const sys = await screen.findByTestId('vault-system')
    const rows = within(sys).getAllByTestId('vault-system-row')
    expect(rows).toHaveLength(1)
    expect(rows[0].textContent).toContain('mail.admin')
    expect(within(sys).queryByRole('button')).toBeNull()
  })

  it("Sew's recovery key is the one system row with a Reveal (labelled; the usual confirm)", async () => {
    systemCall = async () => ({
      secrets: [
        secret({ id: 'sys-1', name: 'mail.admin', namespace: 'system', scope: { kind: 'server' }, ref: null }),
        secret({
          id: 'sys-sew',
          name: 'sew-recovery-key',
          namespace: 'system',
          scope: { kind: 'engine', id: 'sew' },
          kind: 'password',
          ref: null,
          defaultDelivery: 'none',
          deliveryCeiling: 'none',
          description: 'Sew recovery key (chat/voice server)',
          personReveal: true,
        }),
      ],
    })
    postHandler = (route) => {
      if (route === 'vault/confirm/start') return { methods: ['vault-password'], expiresIn: 60 }
      if (route === 'vault/confirm/finish') return { token: 'tok-sew', expiresIn: 60 }
      if (route === 'vault/reveal') return { valueB64: toBase64(VALUE), version: 1 }
      return { ok: true }
    }
    await renderPage()
    const sys = await screen.findByTestId('vault-system')
    const rows = within(sys).getAllByTestId('vault-system-row')
    const [mail, sew] = [rows.find((r) => r.textContent?.includes('mail.admin')), rows.find((r) => r.textContent?.includes('sew-recovery-key'))]
    if (!mail || !sew) throw new Error('rows missing')
    expect(within(mail).queryByRole('button')).toBeNull()
    expect(sew.textContent).toContain('Sew recovery key (chat/voice server)')
    fireEvent.click(within(sew).getByTestId('vault-reveal-start'))
    const pw = (await screen.findByTestId('vault-reveal-password')) as HTMLInputElement
    fireEvent.change(pw, { target: { value: 'correct horse' } })
    fireEvent.click(screen.getByRole('button', { name: 'Confirm' }))
    await screen.findByTestId('vault-reveal-panel')
    expect(posts.map((p) => p.route)).toEqual(['vault/confirm/start', 'vault/confirm/finish', 'vault/reveal'])
    expect(posts[0].body).toEqual({ action: 'reveal', secretId: 'sys-sew' })
    expect(posts[2].body).toEqual({ id: 'sys-sew', confirmToken: 'tok-sew' })
  })

  it('guard: the recovery key\'s reveal has no Copy (it is written down; the clipboard is the leak)', async () => {
    systemCall = async () => ({
      secrets: [
        secret({
          id: 'sys-sew',
          name: 'sew-recovery-key',
          namespace: 'system',
          scope: { kind: 'engine', id: 'sew' },
          kind: 'password',
          ref: null,
          defaultDelivery: 'none',
          deliveryCeiling: 'none',
          description: 'Sew recovery key (chat/voice server)',
          personReveal: true,
        }),
      ],
    })
    postHandler = (route) => {
      if (route === 'vault/confirm/start') return { methods: ['vault-password'], expiresIn: 60 }
      if (route === 'vault/confirm/finish') return { token: 'tok-sew', expiresIn: 60 }
      if (route === 'vault/reveal') return { valueB64: toBase64(VALUE), version: 1 }
      return { ok: true }
    }
    await renderPage()
    const sys = await screen.findByTestId('vault-system')
    fireEvent.click(within(sys).getByTestId('vault-reveal-start'))
    const pw = (await screen.findByTestId('vault-reveal-password')) as HTMLInputElement
    fireEvent.change(pw, { target: { value: 'correct horse' } })
    fireEvent.click(screen.getByRole('button', { name: 'Confirm' }))
    const panel = await screen.findByTestId('vault-reveal-panel')
    expect(within(panel).getByRole('button', { name: 'Show' })).toBeTruthy()
    expect(within(panel).queryByRole('button', { name: /copy/i })).toBeNull()
  })

  it('no system section for a list without system rows (a Member) or a refused one', async () => {
    systemCall = async () => ({ secrets: userRows })
    await renderPage()
    expect(screen.queryByTestId('vault-system')).toBeNull()
    cleanup()
    systemCall = async () => {
      throw new Error(JSON.stringify({ error: { code: 'role_required', hint: 'needs an Admin' } }))
    }
    await renderPage()
    expect(screen.queryByTestId('vault-system')).toBeNull()
  })

  it('rotate sends base64 in the body and empties the field', async () => {
    postHandler = (route) => (route === 'vault/rotate' ? { ok: true, version: 3 } : { ok: true })
    await renderPage()
    menu('STRIPE_KEY', /^Rotate/)
    const field = screen.getByLabelText('New value for STRIPE_KEY') as HTMLInputElement
    expect(field.type).toBe('password')
    fireEvent.change(field, { target: { value: VALUE } })
    // Show only unmasks the field; the value never enters the page's text.
    fireEvent.click(within(screen.getByTestId('vault-rotate-panel')).getByRole('button', { name: 'Show' }))
    expect(field.type).toBe('text')
    fireEvent.click(within(screen.getByTestId('vault-rotate-panel')).getByRole('button', { name: 'Rotate' }))
    await waitFor(() => expect(posts.some((p) => p.route === 'vault/rotate')).toBe(true))
    expect(posts.find((p) => p.route === 'vault/rotate')!.body).toEqual({ id: 'id-STRIPE_KEY', valueB64: toBase64(VALUE) })
    expect(field.value).toBe('')
    expect(document.body.textContent).not.toContain(VALUE)
    expect((await screen.findByTestId('vault-notice')).textContent).toContain('STRIPE_KEY now uses the new value (version 3)')
  })

  it('a failed rotate stays in the dialog with what failed, the next step and the server’s reason', async () => {
    postHandler = (route) => {
      if (route === 'vault/rotate') throw new Error(JSON.stringify({ error: { code: 'vault_io', hint: 'disk full' } }))
      return { ok: true }
    }
    await renderPage()
    menu('STRIPE_KEY', /^Rotate/)
    fireEvent.change(screen.getByLabelText('New value for STRIPE_KEY'), { target: { value: VALUE } })
    fireEvent.click(within(screen.getByTestId('vault-rotate-panel')).getByRole('button', { name: 'Rotate' }))
    const err = await screen.findByTestId('dialog-error')
    expect(err.textContent).toContain('Couldn’t rotate it.')
    expect(err.textContent).toContain('The old value still works.')
    expect(err.textContent).toContain('The server said: disk full.')
    expect(screen.queryByTestId('vault-notice')).toBeNull()
  })

  it('delete is in the row menu, needs the name typed, then posts yes and says it is gone', async () => {
    await renderPage()
    menu('STRIPE_KEY', /^Delete/)
    const panel = screen.getByTestId('vault-destroy-panel')
    const go = within(panel).getByRole('button', { name: 'Delete secret' }) as HTMLButtonElement
    expect(go.disabled).toBe(true)
    fireEvent.change(within(panel).getByLabelText('Type the name to confirm'), { target: { value: 'STRIPE_KEY' } })
    expect(go.disabled).toBe(false)
    fireEvent.click(go)
    await waitFor(() => expect(posts.some((p) => p.route === 'vault/destroy')).toBe(true))
    expect(posts.find((p) => p.route === 'vault/destroy')!.body).toEqual({ id: 'id-STRIPE_KEY', yes: true })
    expect((await screen.findByTestId('vault-notice')).textContent).toContain('STRIPE_KEY is deleted from this server.')
  })

  it('edit sites removes and adds through vault/policy', async () => {
    await renderPage()
    menu('STRIPE_KEY', /^Edit sites/)
    const panel = screen.getByTestId('vault-sites-panel')
    fireEvent.click(within(panel).getByRole('button', { name: 'Remove api.stripe.com' }))
    await waitFor(() => expect(posts).toHaveLength(1))
    expect(posts[0]).toEqual({ route: 'vault/policy', body: { id: 'id-STRIPE_KEY', removeHosts: ['https://api.stripe.com:443'] } })
  })

  it('add secret with a preset sends the preset, not its sites, and the value as base64', async () => {
    await renderPage()
    fireEvent.click(screen.getByTestId('vault-add'))
    const form = screen.getByTestId('vault-add-form')
    fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'NEW_KEY' } })
    pickValue(within(form).getByTestId('vault-add-preset'), 'stripe')
    expect((within(form).getByTestId('vault-add-sites') as HTMLInputElement).value).toBe('api.stripe.com')
    const value = within(form).getByLabelText('Value') as HTMLInputElement
    fireEvent.change(value, { target: { value: VALUE } })
    fireEvent.click(within(form).getByTestId('vault-add-save'))
    await waitFor(() => expect(posts.some((p) => p.route === 'vault/set')).toBe(true))
    expect(posts.find((p) => p.route === 'vault/set')!.body).toEqual({
      name: 'NEW_KEY',
      scope: 'workspace',
      workspace: 'p-sales',
      valueB64: toBase64(VALUE),
      kind: 'api_key',
      delivery: 'fetch',
      preset: 'stripe',
      mode: 'create',
    })
    expect(document.body.textContent).not.toContain(VALUE)
    // The dialog closes and the page says where it's saved.
    expect((await screen.findByTestId('vault-notice')).textContent).toContain('NEW_KEY is saved. Agents in sales can use it')
    expect(screen.queryByTestId('vault-add-form')).toBeNull()
  })

  it('agent delivery: offered only for SSH keys, and never warns that agents can see the value', async () => {
    userRows = [secret({ name: 'DEPLOY_KEY', kind: 'ssh_key', hosts: [], hostsDisplay: [], defaultDelivery: 'agent', deliveryCeiling: 'env' }), ...userRows]
    await renderPage()
    menu('DEPLOY_KEY', /^How agents get it/)
    const panel = screen.getByTestId('vault-delivery-panel')
    const select = within(panel).getByTestId('vault-delivery-select')
    expect(select.tagName).toBe('BUTTON')
    expect(pickedValue(select)).toBe('agent')
    expect(menuValues(select)).toEqual(['agent', 'file', 'env'])
    expect(panel.textContent).not.toContain('Agents can see this value')
    pickValue(select, 'file')
    expect(panel.textContent).toContain('Agents can see this value')
    // An API key has no agent choice.
    fireEvent.click(within(panel).getByRole('button', { name: 'Cancel' }))
    menu('STRIPE_KEY', /^How agents get it/)
    const p2 = screen.getByTestId('vault-delivery-panel')
    expect(menuValues(within(p2).getByTestId('vault-delivery-select'))).not.toContain('agent')
  })

  it('the Share panel shows the delivery it will send, even one outside the usual choices', async () => {
    userRows = [secret({ name: 'API_KEY_X', defaultDelivery: 'api', deliveryCeiling: 'api' }), ...userRows]
    postHandler = (route) => {
      if (route === 'vault/confirm/start') return { methods: ['vault-password'], expiresIn: 60 }
      if (route === 'vault/confirm/finish') return { token: 'tok-g', expiresIn: 60 }
      return { ok: true }
    }
    await renderPage()
    menu('API_KEY_X', /^Share/)
    const panel = screen.getByTestId('vault-share-panel')
    const as = within(panel).getByTestId('vault-share-as')
    expect(pickedValue(as)).toBe('api')
    expect(as.textContent).toBe('The agent can print it')
    expect(menuOptions(as).find((o) => o.value === 'api')?.label).toBe('The agent can print it')
    expect(panel.textContent).toContain('They can see this value')
    fireEvent.click(within(panel).getByRole('button', { name: 'Share' }))
    // VC-B2: a share they can read asks for a confirm first, like reveal.
    const pw = (await within(panel).findByTestId('vault-share-password')) as HTMLInputElement
    expect(posts.some((p) => p.route === 'vault/grant')).toBe(false)
    fireEvent.change(pw, { target: { value: 'correct horse' } })
    fireEvent.click(within(panel).getByRole('button', { name: 'Confirm and share' }))
    await waitFor(() => expect(posts.some((p) => p.route === 'vault/grant')).toBe(true))
    expect(posts.map((p) => p.route)).toEqual(['vault/confirm/start', 'vault/confirm/finish', 'vault/grant'])
    expect(posts[0].body).toEqual({ action: 'grant-read', secretId: 'id-API_KEY_X' })
    expect(posts[1].body).toMatchObject({ action: 'grant-read', secretId: 'id-API_KEY_X', method: 'vault-password', password: 'correct horse' })
    expect(posts[2].body).toEqual({ id: 'id-API_KEY_X', to: 'ws:*', as: 'api', confirmToken: 'tok-g' })
  })

  it('a share that never shows the value needs no confirm', async () => {
    await renderPage()
    menu('STRIPE_KEY', /^Share/)
    const panel = screen.getByTestId('vault-share-panel')
    expect(pickedValue(within(panel).getByTestId('vault-share-as'))).toBe('fetch')
    expect(panel.textContent).not.toContain('They can see this value')
    fireEvent.click(within(panel).getByRole('button', { name: 'Share' }))
    await waitFor(() => expect(posts.some((p) => p.route === 'vault/grant')).toBe(true))
    expect(posts.map((p) => p.route)).toEqual(['vault/grant'])
    expect(posts[0].body).toEqual({ id: 'id-STRIPE_KEY', to: 'ws:*', as: 'fetch' })
    expect((await screen.findByTestId('vault-notice')).textContent).toContain('STRIPE_KEY is shared with all your agents.')
  })

  it('an SSH key keeps its line breaks: add and rotate use a multi-line field', async () => {
    const KEY = '-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAA\nk2testline2\n-----END OPENSSH PRIVATE KEY-----\n'
    userRows = [secret({ name: 'DEPLOY_KEY', kind: 'ssh_key', hosts: [], hostsDisplay: [], defaultDelivery: 'agent', deliveryCeiling: 'env' }), ...userRows]
    await renderPage()
    // Add.
    fireEvent.click(screen.getByTestId('vault-add'))
    const form = screen.getByTestId('vault-add-form')
    fireEvent.change(within(form).getByLabelText('Name'), { target: { value: 'NEW_SSH' } })
    pickValue(within(form).getByTestId('vault-add-kind'), 'ssh_key')
    const area = within(form).getByTestId('vault-value-multiline') as HTMLTextAreaElement
    expect(area.tagName).toBe('TEXTAREA')
    fireEvent.change(area, { target: { value: KEY } })
    fireEvent.click(within(form).getByTestId('vault-add-save'))
    await waitFor(() => expect(posts.some((p) => p.route === 'vault/set')).toBe(true))
    const set = posts.find((p) => p.route === 'vault/set')!.body
    expect(set.valueB64).toBe(toBase64(KEY))
    expect(set.kind).toBe('ssh_key')
    expect(set.delivery).toBe('file')
    // Rotate.
    await waitFor(() => expect(screen.queryByTestId('vault-add-form')).toBeNull())
    menu('DEPLOY_KEY', /^Rotate/)
    const panel = screen.getByTestId('vault-rotate-panel')
    const area2 = within(panel).getByTestId('vault-value-multiline') as HTMLTextAreaElement
    fireEvent.change(area2, { target: { value: KEY } })
    fireEvent.click(within(panel).getByRole('button', { name: 'Rotate' }))
    await waitFor(() => expect(posts.some((p) => p.route === 'vault/rotate')).toBe(true))
    expect(posts.find((p) => p.route === 'vault/rotate')!.body.valueB64).toBe(toBase64(KEY))
    expect(document.body.textContent).not.toContain('k2testline2')
    // An API key still uses a one-line password field.
    await waitFor(() => expect(screen.queryByTestId('vault-rotate-panel')).toBeNull())
    menu('STRIPE_KEY', /^Rotate/)
    const p3 = screen.getByTestId('vault-rotate-panel')
    expect(within(p3).queryByTestId('vault-value-multiline')).toBeNull()
  })

  it('add secret: picking SSH key offers agent delivery', async () => {
    await renderPage()
    fireEvent.click(screen.getByTestId('vault-add'))
    const form = screen.getByTestId('vault-add-form')
    const delivery = () => within(form).getByTestId('vault-add-delivery')
    expect(menuValues(delivery())).not.toContain('agent')
    pickValue(within(form).getByTestId('vault-add-kind'), 'ssh_key')
    expect(menuValues(delivery())).toContain('agent')
    pickValue(delivery(), 'agent')
    expect(form.textContent).not.toContain('Agents can see this value')
    // A re-pick of the same kind keeps the delivery.
    pickValue(within(form).getByTestId('vault-add-kind'), 'ssh_key')
    expect(pickedValue(delivery())).toBe('agent')
    pickValue(within(form).getByTestId('vault-add-kind'), 'api_key')
    expect(pickedValue(delivery())).toBe('fetch')
  })
})

// 0.47.0: only an Owner sets up the vault, in one form: the
// new vault password and the Owner's own sign-in password, one submit.
describe('vault password set-up: one form, an Owner only', () => {
  const NOT_SET: VaultStatus = { ...STATUS, confirmPassword: false }
  const pwPosts = () => posts.filter((p) => p.route === 'vault/confirm-password/set')
  const confirmPosts = () => posts.filter((p) => p.route.startsWith('vault/confirm/'))
  /** A daemon refusal as daemon-cli throws it (the JSON error body). */
  const refusal = (code: string, hint: string): Error => new Error(JSON.stringify({ error: { code, hint } }))
  const NEW_OWNER_NOTE = 'No one owns this server yet. The username and password below make you its Owner. You’ll use them to sign in.'

  async function openForm(status: VaultStatus = NOT_SET): Promise<HTMLElement> {
    daemonCliGet.mockImplementation(async (_scope: unknown, route: string, params?: Record<string, unknown>) => {
      if (route === 'vault/status') return status
      if (route === 'vault/list') return params?.system ? { secrets: [] } : { secrets: userRows }
      if (route === 'vault/presets') return { presets: [] }
      if (route === 'vault/requests') return { requests: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    await renderPage()
    fireEvent.click(await screen.findByTestId('vault-password-set-up'))
    return screen.getByTestId('vault-password-setup')
  }

  function fill(form: HTMLElement, vault: string, own: string): void {
    fireEvent.change(within(form).getByTestId('vault-password-new'), { target: { value: vault } })
    fireEvent.change(within(form).getByTestId('vault-password-again'), { target: { value: vault } })
    fireEvent.change(within(form).getByTestId('vault-password-own'), { target: { value: own } })
  }

  it('posts the vault password and the Owner’s own password once, and never a vault/confirm step', async () => {
    role.state = { kind: 'known', role: 'owner' }
    const form = await openForm()
    const save = within(form).getByTestId('vault-password-save') as HTMLButtonElement
    fireEvent.change(within(form).getByTestId('vault-password-new'), { target: { value: 'correct horse battery' } })
    fireEvent.change(within(form).getByTestId('vault-password-again'), { target: { value: 'correct horse battery' } })
    expect(save.disabled).toBe(true)
    fireEvent.change(within(form).getByTestId('vault-password-own'), { target: { value: 'my own sign-in' } })
    expect(save.disabled).toBe(false)
    fireEvent.click(save)
    await waitFor(() => expect(screen.queryByTestId('vault-password-setup')).toBeNull())
    expect(pwPosts()).toEqual([{ route: 'vault/confirm-password/set', body: { password: 'correct horse battery', ownerPassword: 'my own sign-in' } }])
    expect(confirmPosts()).toEqual([])
    expect(screen.getByTestId('vault-notice').textContent).toContain('Vault password set.')
  })

  it('a wrong sign-in password says so on its field and keeps the form', async () => {
    postHandler = (route) => {
      if (route === 'vault/confirm-password/set') throw refusal('confirm_failed', 'wrong password')
      return { ok: true }
    }
    const form = await openForm()
    fill(form, 'correct horse battery', 'not mine')
    fireEvent.click(within(form).getByTestId('vault-password-save'))
    await waitFor(() => expect(form.textContent).toContain('That isn’t your sign-in password.'))
    expect(within(form).queryByTestId('dialog-error')).toBeNull()
    expect(screen.getByTestId('vault-password-setup')).toBeTruthy()
    expect(confirmPosts()).toEqual([])
  })

  it('a brand-new server asks for a name in the same form and makes the Owner login', async () => {
    let calls = 0
    postHandler = (route, body) => {
      if (route !== 'vault/confirm-password/set') return { ok: true }
      calls += 1
      if (!body.ownerLogin) throw refusal('owner_login_needed', 'this server has no Owner login yet')
      return { ok: true, ownerLoginCreated: 'rosa' }
    }
    const form = await openForm()
    fill(form, 'correct horse battery', 'rosas own pw')
    fireEvent.click(within(form).getByTestId('vault-password-save'))
    await within(form).findByTestId('vault-password-new-owner')
    expect(within(form).getByTestId('vault-password-new-owner').textContent).toBe(NEW_OWNER_NOTE)
    const save = within(form).getByTestId('vault-password-save') as HTMLButtonElement
    fireEvent.change(within(form).getByTestId('vault-password-owner-login'), { target: { value: 'rosa' } })
    expect(save.disabled).toBe(true)
    fireEvent.change(within(form).getByTestId('vault-password-own-again'), { target: { value: 'rosas own pw' } })
    expect(save.disabled).toBe(false)
    fireEvent.click(save)
    await waitFor(() => expect(screen.queryByTestId('vault-password-setup')).toBeNull())
    expect(calls).toBe(2)
    expect(pwPosts()[1].body).toEqual({ password: 'correct horse battery', ownerPassword: 'rosas own pw', ownerLogin: 'rosa' })
    expect(screen.getByTestId('vault-notice').textContent).toContain(
      'Vault password set. You’re this server’s Owner: sign in as rosa with your sign-in password on the web app, a phone or another computer.',
    )
    expect(confirmPosts()).toEqual([])
  })

  it('several Owners: the same form asks which login is yours', async () => {
    postHandler = (route, body) => {
      if (route !== 'vault/confirm-password/set') return { ok: true }
      if (!body.ownerLogin) throw refusal('owner_login_required', 'more than one Owner login')
      return { ok: true }
    }
    const form = await openForm()
    fill(form, 'correct horse battery', 'lees pw')
    fireEvent.click(within(form).getByTestId('vault-password-save'))
    fireEvent.change(await within(form).findByTestId('vault-password-owner-login'), { target: { value: 'lee' } })
    // A form that grows after Save says why.
    expect(within(form).getByTestId('vault-password-which-owner').textContent).toBe('This server has more than one Owner login. Type yours.')
    expect(within(form).queryByTestId('vault-password-own-again')).toBeNull()
    fireEvent.click(within(form).getByTestId('vault-password-save'))
    await waitFor(() => expect(screen.queryByTestId('vault-password-setup')).toBeNull())
    expect(pwPosts()[1].body).toEqual({ password: 'correct horse battery', ownerPassword: 'lees pw', ownerLogin: 'lee' })
  })

  it('an Admin sees the Owner-only line and no button; a Member sees no button either', async () => {
    for (const r of ['admin', 'member']) {
      cleanup()
      role.state = { kind: 'known', role: r }
      daemonCliGet.mockImplementation(async (_scope: unknown, route: string, params?: Record<string, unknown>) => {
        if (route === 'vault/status') return NOT_SET
        if (route === 'vault/list') return params?.system ? { secrets: [] } : { secrets: userRows }
        if (route === 'vault/presets') return { presets: [] }
        if (route === 'vault/requests') return { requests: [] }
        throw new Error(`unexpected GET ${route}`)
      })
      await renderPage()
      if (r === 'admin') expect(screen.getByTestId('vault-password-owner-only').textContent).toBe('Only an Owner can set up the vault.')
      else expect(screen.queryByTestId('vault-password-owner-only')).toBeNull()
      expect(screen.queryByTestId('vault-password-set-up')).toBeNull()
      expect(screen.queryByTestId('vault-password-change')).toBeNull()
    }
  })

  it('the server’s owner_only refusal shows the same line', async () => {
    postHandler = (route) => {
      if (route === 'vault/confirm-password/set') throw refusal('owner_only', 'Only an Owner can set up the vault.')
      return { ok: true }
    }
    const form = await openForm()
    fill(form, 'correct horse battery', 'mine')
    fireEvent.click(within(form).getByTestId('vault-password-save'))
    expect((await within(form).findByTestId('vault-password-owner-only')).textContent).toBe('Only an Owner can set up the vault.')
  })

  // The server's setupForm (vault/status) shows the right form up front:
  // no first submit is spent finding out.
  it('setupForm, a brand-new server: name and sign-in password twice up front, one post', async () => {
    const form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: [] } })
    expect(within(form).getByTestId('vault-password-new-owner').textContent).toBe(NEW_OWNER_NOTE)
    fill(form, 'correct horse battery', 'rosas own pw')
    fireEvent.change(within(form).getByTestId('vault-password-owner-login'), { target: { value: 'rosa' } })
    fireEvent.change(within(form).getByTestId('vault-password-own-again'), { target: { value: 'rosas own pw' } })
    postHandler = () => ({ ok: true, ownerLoginCreated: 'rosa' })
    fireEvent.click(within(form).getByTestId('vault-password-save'))
    await waitFor(() => expect(screen.queryByTestId('vault-password-setup')).toBeNull())
    expect(pwPosts()).toEqual([{ route: 'vault/confirm-password/set', body: { password: 'correct horse battery', ownerPassword: 'rosas own pw', ownerLogin: 'rosa' } }])
    expect(confirmPosts()).toEqual([])
  })

  it('setupForm, one Owner login: named on the field, not sent', async () => {
    const form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: ['rosa'] } })
    // An Owner login (the web app) is listed alone: its label, no picker.
    expect(form.textContent).toContain('Your sign-in password for rosa')
    expect(within(form).queryByTestId('vault-password-owner-login')).toBeNull()
    expect(within(form).queryByTestId('vault-password-owner-pick')).toBeNull()
    fill(form, 'correct horse battery', 'rosas own pw')
    fireEvent.click(within(form).getByTestId('vault-password-save'))
    await waitFor(() => expect(screen.queryByTestId('vault-password-setup')).toBeNull())
    expect(pwPosts()).toEqual([{ route: 'vault/confirm-password/set', body: { password: 'correct horse battery', ownerPassword: 'rosas own pw' } }])
  })

  it('setupForm, several Owner logins: a picker that sends the one picked', async () => {
    const form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: ['lee', 'rosa'] } })
    fill(form, 'correct horse battery', 'lees pw')
    const save = within(form).getByTestId('vault-password-save') as HTMLButtonElement
    expect(save.disabled).toBe(true)
    fireEvent.click(within(within(form).getByTestId('vault-password-owner-pick')).getByRole('radio', { name: 'lee' }))
    expect(save.disabled).toBe(false)
    fireEvent.click(save)
    await waitFor(() => expect(screen.queryByTestId('vault-password-setup')).toBeNull())
    expect(pwPosts()).toEqual([{ route: 'vault/confirm-password/set', body: { password: 'correct horse battery', ownerPassword: 'lees pw', ownerLogin: 'lee' } }])
  })

  it('setupForm says not an Owner: the why line and no button, whatever the role read', async () => {
    role.state = { kind: 'checking' }
    daemonCliGet.mockImplementation(async (_scope: unknown, route: string, params?: Record<string, unknown>) => {
      if (route === 'vault/status') return { ...NOT_SET, setupForm: { mayAnswer: false, why: 'Only an Owner can set up the vault.' } }
      if (route === 'vault/list') return params?.system ? { secrets: [] } : { secrets: userRows }
      if (route === 'vault/presets') return { presets: [] }
      if (route === 'vault/requests') return { requests: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    await renderPage()
    expect(screen.getByTestId('vault-password-owner-only').textContent).toBe('Only an Owner can set up the vault.')
    expect(screen.queryByTestId('vault-password-set-up')).toBeNull()
  })

  it('an Owner changes a set vault password with the same one form', async () => {
    role.state = { kind: 'known', role: 'owner' }
    await renderPage()
    fireEvent.click(await screen.findByTestId('vault-password-change'))
    const form = screen.getByTestId('vault-password-setup')
    expect(form.textContent).toContain('Change the vault password')
    fill(form, 'a brand new vault pw', 'my own sign-in')
    fireEvent.click(within(form).getByTestId('vault-password-save'))
    await waitFor(() => expect(screen.queryByTestId('vault-password-setup')).toBeNull())
    expect(pwPosts()).toEqual([{ route: 'vault/confirm-password/set', body: { password: 'a brand new vault pw', ownerPassword: 'my own sign-in' } }])
    expect(confirmPosts()).toEqual([])
  })
})

// The vault setup form's design pass (0.47.0): the empty page offers setup,
// who you are comes before the new vault password, a wrong sign-in password
// is said on its field, and the Owner-only line names whom to ask.
describe('vault password set-up: the form reads right', () => {
  const NOT_SET: VaultStatus = { ...STATUS, confirmPassword: false }
  const refusal = (code: string, hint: string): Error => new Error(JSON.stringify({ error: { code, hint } }))
  const WHY = 'Only an Owner can set up the vault.'

  /** The page with this status and these secrets (none: the empty page).
   *  `statusAfter`: what vault/status says from its second read on. */
  async function mount(status: VaultStatus, rows: VaultSecret[] = userRows, statusAfter?: () => VaultStatus): Promise<void> {
    let calls = 0
    daemonCliGet.mockImplementation(async (_scope: unknown, route: string, params?: Record<string, unknown>) => {
      if (route === 'vault/status') {
        calls += 1
        return calls > 1 && statusAfter ? statusAfter() : status
      }
      if (route === 'vault/list') return params?.system ? { secrets: [] } : { secrets: rows }
      if (route === 'vault/presets') return { presets: [] }
      if (route === 'vault/requests') return { requests: [] }
      throw new Error(`unexpected GET ${route}`)
    })
    render(<VaultSection scope={primaryScope()} />)
    if (rows.length > 0) await screen.findAllByTestId('vault-secret-row')
    else await screen.findByTestId('vault-empty')
  }

  async function openForm(status: VaultStatus, rows: VaultSecret[] = userRows, statusAfter?: () => VaultStatus): Promise<HTMLElement> {
    await mount(status, rows, statusAfter)
    fireEvent.click(screen.getByTestId(status.confirmPassword ? 'vault-password-change' : 'vault-password-set-up'))
    return screen.getByTestId('vault-password-setup')
  }

  function put(form: HTMLElement, id: string, value: string): void {
    fireEvent.change(within(form).getByTestId(id), { target: { value } })
  }

  /** The test ids present in the form, in DOM order. */
  function order(form: HTMLElement, ids: string[]): string[] {
    return ids
      .map((id) => within(form).queryByTestId(id))
      .filter((el): el is HTMLElement => el !== null)
      .sort((a, b) => (a.compareDocumentPosition(b) & Node.DOCUMENT_POSITION_FOLLOWING ? -1 : 1))
      .map((el) => el.getAttribute('data-testid') ?? '')
  }
  const FIELDS = [
    'vault-password-new-owner',
    'vault-password-owner-pick',
    'vault-password-owner-login',
    'vault-password-own',
    'vault-password-own-again',
    'vault-password-new',
    'vault-password-again',
  ]
  const problemOf = (form: HTMLElement): string | null => form.querySelector('[data-field-problem]')?.textContent ?? null

  it('guard: an Owner on an empty vault with no password sees Set up a vault password, and it opens the form', async () => {
    role.state = { kind: 'known', role: 'owner' }
    await mount({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: [] } }, [])
    const empty = screen.getByTestId('vault-empty')
    expect(empty.textContent).toContain('No secrets yet')
    fireEvent.click(within(empty).getByTestId('vault-password-set-up'))
    expect(screen.getByTestId('vault-password-setup').textContent).toContain('Set up a vault password')
  })

  it('guard: the empty page: an Admin sees the Owner-only line, a Member nothing extra, neither a button', async () => {
    role.state = { kind: 'known', role: 'admin' }
    await mount({ ...NOT_SET, setupForm: { mayAnswer: false, why: WHY, whyOwnerNames: ['alice'] } }, [])
    expect(screen.getByTestId('vault-password-owner-only').textContent).toBe('Only an Owner can set up the vault. Ask alice.')
    expect(screen.queryByTestId('vault-password-set-up')).toBeNull()
    cleanup()
    role.state = { kind: 'known', role: 'member' }
    await mount({ ...NOT_SET, setupForm: { mayAnswer: false, why: WHY } }, [])
    expect(screen.queryByTestId('vault-password-owner-only')).toBeNull()
    expect(screen.queryByTestId('vault-password-set-up')).toBeNull()
    // A password already set: nothing to set up from the empty page.
    cleanup()
    role.state = { kind: 'known', role: 'owner' }
    await mount({ ...STATUS, setupForm: { mayAnswer: true, ownerLogins: ['alice'] } }, [])
    expect(screen.queryByTestId('vault-password-set-up')).toBeNull()
  })

  it('guard: who you are comes first, then the new vault password, in every case', async () => {
    let form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: [] } })
    expect(order(form, FIELDS)).toEqual([
      'vault-password-new-owner',
      'vault-password-owner-login',
      'vault-password-own',
      'vault-password-own-again',
      'vault-password-new',
      'vault-password-again',
    ])
    expect(within(form).getByLabelText('Username')).toBe(within(form).getByTestId('vault-password-owner-login'))
    expect(form.textContent).toContain('What you’ll type to sign in, for example sam.')
    cleanup()
    form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: ['alice', 'bob'] } })
    expect(order(form, FIELDS)).toEqual(['vault-password-owner-pick', 'vault-password-own', 'vault-password-new', 'vault-password-again'])
    // The visible label names each choice, with no second, duplicate name.
    expect(within(form).getByRole('radio', { name: 'alice' }).getAttribute('aria-label')).toBeNull()
    cleanup()
    form = await openForm({ ...STATUS, setupForm: { mayAnswer: true, ownerLogins: ['alice'] } })
    expect(order(form, FIELDS)).toEqual(['vault-password-own', 'vault-password-new', 'vault-password-again'])
    expect(within(form).getByLabelText('New vault password')).toBe(within(form).getByTestId('vault-password-new'))
    expect(within(form).getByLabelText('New vault password, again')).toBe(within(form).getByTestId('vault-password-again'))
    expect(form.textContent).toContain('The password you sign in with. Not the vault password.')
  })

  it('one line says what the two passwords are; changing adds that saved secrets stay', async () => {
    const line = 'Your sign-in password proves you’re the Owner. The vault password locks your saved secrets: keep it somewhere safe.'
    let form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: ['alice'] } })
    expect(within(form).getByTestId('vault-password-intro').textContent).toBe(line)
    cleanup()
    form = await openForm({ ...STATUS, setupForm: { mayAnswer: true, ownerLogins: ['alice'] } })
    expect(within(form).getByTestId('vault-password-intro').textContent).toBe(`${line} Saved secrets stay as they are.`)
  })

  it('guard: a wrong sign-in password: said on its field, only it emptied and focused, the vault passwords kept', async () => {
    postHandler = (route) => {
      if (route === 'vault/confirm-password/set') throw refusal('confirm_failed', 'wrong password')
      return { ok: true }
    }
    const form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: ['alice'] } })
    put(form, 'vault-password-own', 'not mine')
    put(form, 'vault-password-new', 'correct horse battery')
    put(form, 'vault-password-again', 'correct horse battery')
    fireEvent.click(within(form).getByTestId('vault-password-save'))
    const own = within(form).getByTestId('vault-password-own') as HTMLInputElement
    await waitFor(() => expect(problemOf(form)).toBe('That isn’t your sign-in password for alice.'))
    expect(own.value).toBe('')
    expect(own.getAttribute('aria-invalid')).toBe('true')
    expect(document.activeElement).toBe(own)
    expect((within(form).getByTestId('vault-password-new') as HTMLInputElement).value).toBe('correct horse battery')
    expect((within(form).getByTestId('vault-password-again') as HTMLInputElement).value).toBe('correct horse battery')
    expect(within(form).queryByTestId('dialog-error')).toBeNull()
    // Typing again clears it.
    fireEvent.change(own, { target: { value: 'x' } })
    expect(problemOf(form)).toBeNull()
  })

  it('guard: a locked password check says how long to wait and holds Save', async () => {
    const form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: ['alice'], lockoutSeconds: 125 } })
    put(form, 'vault-password-own', 'alices pw')
    put(form, 'vault-password-new', 'correct horse battery')
    put(form, 'vault-password-again', 'correct horse battery')
    expect(problemOf(form)).toBe('Too many tries. Wait 3 minutes, then try again.')
    expect((within(form).getByTestId('vault-password-save') as HTMLButtonElement).disabled).toBe(true)
  })

  it('guard: the server locks on Save: the form reads the wait from the status and holds Save', async () => {
    postHandler = (route) => {
      if (route === 'vault/confirm-password/set') throw refusal('confirm_locked', 'too many wrong passwords; try again in 1 minutes')
      return { ok: true }
    }
    const open: VaultStatus = { ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: ['alice'] } }
    const form = await openForm(open, userRows, () => ({ ...open, setupForm: { mayAnswer: true, ownerLogins: ['alice'], lockoutSeconds: 30 } }))
    put(form, 'vault-password-own', 'alices pw')
    put(form, 'vault-password-new', 'correct horse battery')
    put(form, 'vault-password-again', 'correct horse battery')
    fireEvent.click(within(form).getByTestId('vault-password-save'))
    await waitFor(() => expect(problemOf(form)).toMatch(/^Too many tries\. Wait (30|29) seconds, then try again\.$/))
    expect((within(form).getByTestId('vault-password-save') as HTMLButtonElement).disabled).toBe(true)
    expect(within(form).queryByTestId('dialog-error')).toBeNull()
  })

  it('guard: an Admin reads set and not-set lines with whom to ask; a Member reads only Set / Not set', async () => {
    role.state = { kind: 'known', role: 'admin' }
    await mount({ ...STATUS, setupForm: { mayAnswer: false, why: WHY, whyOwnerNames: ['alice', 'bob'] } })
    expect(screen.getByTestId('vault-password-owner-only').textContent).toBe('Only an Owner can change the vault password. Ask alice or bob.')
    cleanup()
    await mount({ ...NOT_SET, setupForm: { mayAnswer: false, why: WHY, whyOwnerNames: ['alice', 'bob', 'carol'] } })
    expect(screen.getByTestId('vault-password-owner-only').textContent).toBe('Only an Owner can set up the vault. Ask alice, bob or carol.')
    cleanup()
    await mount({ ...NOT_SET, setupForm: { mayAnswer: false, why: WHY } })
    expect(screen.getByTestId('vault-password-owner-only').textContent).toBe(WHY)
    cleanup()
    role.state = { kind: 'known', role: 'member' }
    await mount({ ...STATUS, setupForm: { mayAnswer: false, why: WHY } })
    expect(screen.queryByTestId('vault-password-owner-only')).toBeNull()
    expect(within(screen.getByTestId('vault-status')).getByText('Set')).toBeTruthy()
  })

  it('guard: the form for someone who isn’t an Owner is the line and Close, no fields', async () => {
    postHandler = (route) => {
      if (route === 'vault/confirm-password/set') throw refusal('owner_only', WHY)
      return { ok: true }
    }
    const form = await openForm(NOT_SET)
    put(form, 'vault-password-own', 'mine')
    put(form, 'vault-password-new', 'correct horse battery')
    put(form, 'vault-password-again', 'correct horse battery')
    fireEvent.click(within(form).getByTestId('vault-password-save'))
    const line = await screen.findByTestId('vault-password-owner-only')
    expect(line.textContent).toBe(WHY)
    const sheet = screen.getByTestId('vault-password-setup')
    expect(sheet.querySelectorAll('input')).toHaveLength(0)
    expect(within(sheet).queryByTestId('vault-password-save')).toBeNull()
    fireEvent.click(within(sheet).getByTestId('vault-password-close'))
    expect(screen.queryByTestId('vault-password-setup')).toBeNull()
  })

  it('guard: a short vault password says the length rule on leaving the field', async () => {
    let form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: ['alice'] } })
    const first = within(form).getByTestId('vault-password-new')
    fireEvent.change(first, { target: { value: 'short' } })
    expect(problemOf(form)).toBeNull()
    fireEvent.blur(first)
    expect(problemOf(form)).toBe('10 characters or more.')
    expect(first.getAttribute('aria-invalid')).toBe('true')
    fireEvent.change(first, { target: { value: 'long enough now' } })
    expect(problemOf(form)).toBeNull()
    // The server's own rule, when it sends one.
    cleanup()
    form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: ['alice'], minVaultPasswordLen: 12 } })
    expect(form.textContent).toContain('12 characters or more.')
    put(form, 'vault-password-new', 'elevenchars')
    put(form, 'vault-password-again', 'elevenchars')
    put(form, 'vault-password-own', 'alices pw')
    expect((within(form).getByTestId('vault-password-save') as HTMLButtonElement).disabled).toBe(true)
  })

  it('guard: a brand-new server states the sign-in length rule the server sends, and says it on leaving the field', async () => {
    let form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: [], minPasswordLen: 8 } })
    expect(form.textContent).toContain('8 characters or more. Not the vault password.')
    const own = within(form).getByTestId('vault-password-own')
    fireEvent.change(own, { target: { value: 'short' } })
    fireEvent.blur(own)
    expect(problemOf(form)).toBe('8 characters or more.')
    cleanup()
    form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: [] } })
    expect(form.textContent).toContain('Not the vault password.')
    expect(form.textContent).not.toContain('8 characters or more.')
  })

  it('guard: after saving, the notice offers Set up recovery while recovery isn’t confirmed, and it opens the recovery dialog', async () => {
    postHandler = () => ({ ok: true, ownerLoginCreated: 'alice' })
    const form = await openForm({ ...NOT_SET, setupForm: { mayAnswer: true, ownerLogins: [] } })
    put(form, 'vault-password-owner-login', 'alice')
    put(form, 'vault-password-own', 'alices sign-in')
    put(form, 'vault-password-own-again', 'alices sign-in')
    put(form, 'vault-password-new', 'correct horse battery')
    put(form, 'vault-password-again', 'correct horse battery')
    fireEvent.click(within(form).getByTestId('vault-password-save'))
    const notice = await screen.findByTestId('vault-notice')
    expect(notice.textContent).toContain(
      'Vault password set. You’re this server’s Owner: sign in as alice with your sign-in password on the web app, a phone or another computer.',
    )
    fireEvent.click(within(notice).getByTestId('vault-notice-recovery'))
    expect(screen.getByTestId('vault-recovery-setup')).toBeTruthy()
    expect(screen.queryByTestId('vault-notice')).toBeNull()
    // Recovery already confirmed: no action.
    cleanup()
    postHandler = () => ({ ok: true })
    const set = await openForm({ ...STATUS, recovery: 'confirmed', setupForm: { mayAnswer: true, ownerLogins: ['alice'] } })
    put(set, 'vault-password-own', 'alices sign-in')
    put(set, 'vault-password-new', 'correct horse battery')
    put(set, 'vault-password-again', 'correct horse battery')
    fireEvent.click(within(set).getByTestId('vault-password-save'))
    const done = await screen.findByTestId('vault-notice')
    expect(done.textContent).toContain('Vault password set.')
    expect(within(done).queryByTestId('vault-notice-recovery')).toBeNull()
  })
})

describe('groupSecrets', () => {
  it('drops system rows and orders server, workspaces A–Z, chats, other', () => {
    const g = groupSecrets([
      secret({ name: 'B', workspace: 'zeta' }),
      secret({ name: 'A', workspace: 'alpha' }),
      secret({ name: 'S', scope: { kind: 'server' } }),
      secret({ name: 'C', scope: { kind: 'session', id: 'x' } }),
      secret({ name: 'E', scope: { kind: 'engine', id: 'sew' } }),
      secret({ name: 'K', namespace: 'system', scope: { kind: 'server' } }),
    ])
    expect(g.map((x) => [x.key, x.rows.map((r) => r.name)])).toEqual([
      ['server', ['S']],
      ['ws:alpha', ['A']],
      ['ws:zeta', ['B']],
      ['session', ['C']],
      ['other', ['E']],
    ])
  })

  it('says a server secret reaches only the agents it is shared with', () => {
    const [server] = groupSecrets([secret({ name: 'S', scope: { kind: 'server' } })])
    expect(server.title).toBe('Server (only the agents you share with)')
    expect(server.hint).toMatch(/^Only the workspaces you share one with/)
  })
})

describe('originLabel (handoff, prd-agent-secret-handoff-v1 §10.3)', () => {
  it('names the sender, host, day and short delivery id', () => {
    expect(
      originLabel({
        origin: 'handoff:hd_7f3c0000000000000000000000000000',
        createdBy: 'system:handoff',
        handoff: { deliveryId: 'hd_7f3c0000000000000000000000000000', from: 'sales::rosita.k2.dev', at: '2026-10-16T10:00:00Z' },
      }),
    ).toBe('sent by sales on rosita.k2.dev, 16 Oct (hd_7f3c…)')
    expect(
      originLabel({
        origin: 'handoff:hd_7f3c0000000000000000000000000000',
        createdBy: 'system:handoff',
        handoff: { deliveryId: 'hd_7f3c0000000000000000000000000000', from: 'billing', at: null },
      }),
    ).toBe('sent by billing (hd_7f3c…)')
    expect(originLabel({ origin: 'handoff:hd_abcd0000000000000000000000000000', createdBy: 'system:handoff' })).toBe(
      'sent by another agent (hd_abcd…)',
    )
    expect(originLabel({ origin: 'thread:c1', createdBy: 'owner' })).toBe('Thread card')
  })
})

describe('Vault → Incoming / Sent (prd-agent-secret-handoff-v1 §10.3)', () => {
  function hv(over: Partial<HandoffView>): HandoffView {
    return {
      deliveryId: 'hd_1111aaaa000000000000000000000000',
      direction: 'in',
      status: 'pending',
      workspaceId: 'p-ops',
      workspace: 'ops',
      peer: 'sales::rosita.k2.dev',
      cross: true,
      name: 'STRIPE_KEY',
      kind: 'api_key',
      hosts: ['https://api.stripe.com:443'],
      note: 'for the refund job',
      reason: 'not_allowed',
      createdAt: '2026-10-17T09:00:00Z',
      ref: null,
      ...over,
    }
  }

  let incoming: HandoffView[] = []
  let sent: HandoffView[] = []

  beforeEach(() => {
    incoming = [
      hv({}),
      hv({ deliveryId: 'hd_2222bbbb000000000000000000000000', name: 'OLD_KEY', status: 'landed', ref: 'k2v://ws/ops/OLD_KEY', decidedBy: 'owner' }),
    ]
    sent = [hv({ deliveryId: 'hd_3333cccc000000000000000000000000', direction: 'out', workspace: 'sales', peer: 'ops', status: 'landed' })]
    const base = daemonCliGet.getMockImplementation()!
    daemonCliGet.mockImplementation(async (scope: unknown, route: string, params?: Record<string, unknown>) => {
      if (route === 'vault/incoming') return { items: incoming }
      if (route === 'vault/sent') return { items: sent }
      return base(scope, route, params)
    })
  })

  it('lists incoming rows with peer and status, no raw ids; Accept posts decide and reloads', async () => {
    await renderPage()
    fireEvent.click(screen.getByRole('tab', { name: 'Incoming' }))
    const rows = await screen.findAllByTestId('vault-incoming-row')
    expect(rows).toHaveLength(2)
    expect(rows[0]!.textContent).toContain('From sales on rosita.k2.dev to ops')
    expect(rows[0]!.textContent).toContain('Waiting for you')
    // The delivery id and the reference stay out of the row's text (the id is the line's title).
    expect(rows[0]!.textContent).not.toContain('hd_1111')
    expect(rows[0]!.querySelector('[title*="hd_1111aaaa"]')).not.toBeNull()
    expect(rows[1]!.textContent).not.toContain('k2v://')
    expect(rows[1]!.textContent).toContain('Accepted by owner · from sales on rosita.k2.dev to ops')
    expect(within(rows[1]!).queryByTestId('vault-incoming-accept')).toBeNull()
    postHandler = (route) => {
      if (route === 'vault/incoming/decide') {
        incoming = [hv({ status: 'landed', ref: 'k2v://ws/ops/STRIPE_KEY' }), incoming[1]!]
        return { ok: true, delivery: incoming[0] }
      }
      return { ok: true }
    }
    fireEvent.click(within(rows[0]!).getByTestId('vault-incoming-accept'))
    await waitFor(() => expect(posts.some((p) => p.route === 'vault/incoming/decide')).toBe(true))
    expect(posts.find((p) => p.route === 'vault/incoming/decide')!.body).toEqual({
      id: 'hd_1111aaaa000000000000000000000000',
      action: 'accept',
    })
    await waitFor(() => expect(screen.getAllByTestId('vault-incoming-row')[0]!.getAttribute('data-status')).toBe('landed'))
  })

  it('name_taken on Accept offers Accept as and Replace', async () => {
    postHandler = (route) => {
      if (route === 'vault/incoming/decide') {
        throw new Error(JSON.stringify({ error: { code: 'name_taken', hint: 'this workspace already has STRIPE_KEY' } }))
      }
      return { ok: true }
    }
    await renderPage()
    fireEvent.click(screen.getByRole('tab', { name: 'Incoming' }))
    const row = (await screen.findAllByTestId('vault-incoming-row'))[0]!
    fireEvent.click(within(row).getByTestId('vault-incoming-accept'))
    await within(row).findByTestId('vault-incoming-replace')
    expect(within(row).getByTestId('vault-incoming-as')).toBeTruthy()
    expect(within(row).getByRole('alert').textContent).toContain('already has STRIPE_KEY')
  })

  it('Replace overwrites a secret, so it asks first', async () => {
    const decides: Record<string, unknown>[] = []
    postHandler = (route, body) => {
      if (route === 'vault/incoming/decide') {
        decides.push(body)
        if (!body.replace) throw new Error(JSON.stringify({ error: { code: 'name_taken', hint: 'this workspace already has STRIPE_KEY' } }))
      }
      return { ok: true }
    }
    await renderPage()
    fireEvent.click(screen.getByRole('tab', { name: 'Incoming' }))
    const row = (await screen.findAllByTestId('vault-incoming-row'))[0]!
    fireEvent.click(within(row).getByTestId('vault-incoming-accept'))
    fireEvent.click(await within(row).findByTestId('vault-incoming-replace'))
    const sheet = screen.getByTestId('vault-incoming-replace-confirm')
    expect(decides).toHaveLength(1)
    fireEvent.click(within(sheet).getByRole('button', { name: 'Replace' }))
    await waitFor(() => expect(decides).toHaveLength(2))
    expect(decides[1]).toEqual({ id: 'hd_1111aaaa000000000000000000000000', action: 'accept', replace: true })
  })

  it('the Sent tab lists what this server sent, and a requested tab opens first', async () => {
    requestVaultTab('sent')
    render(<VaultSection scope={primaryScope()} />)
    const rows = await screen.findAllByTestId('vault-sent-row')
    expect(rows[0]!.textContent).toContain('Accepted · from sales to ops')
  })
})
