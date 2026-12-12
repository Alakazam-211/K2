// @vitest-environment jsdom
//
// The sign-in page's bar and look.
//
// Bar: the page tells GateChrome to draw the pending bar for this server
// (`signInTo`) only when signing in moves a window that already showed a bar
// (`swap`, from ConnectionGate) — not at startup, and not for the tile's
// management sign-in, which never moves the window. GateChrome itself is
// tested in TopBar/PendingNavBar.test.tsx.
//
// Look: in both looks the card is the shared Surface on the dialog's
// material and the fields and buttons are the shared Input and Button:
// rounded in Glass, cut in Terminal.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { cleanup, render, screen } from '@testing-library/react'

vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string) => {
    if (cmd === 'connect_hosts_read') return '[]'
    return null
  }),
}))
vi.mock('./TopBar/GateChrome', () => ({
  default: ({ signInTo }: { signInTo?: { id: string } }) => (
    <div data-testid="gate-chrome" data-sign-in-to={signInTo ? signInTo.id : ''} />
  ),
}))

import { RemoteSignIn } from './RemoteSignIn'
import { useConnectHostStore, __resetConnectHostStoreForTests, type ConnectHost } from '@/stores/connect-host'
import { ROTATION_COPY } from '@/lib/password-rotation'
import { __resetAutoSignInForTests } from '@/lib/auto-sign-in'

// A host outside the served zones, so the page asks no server about brands.
function makeHost(overrides?: Partial<ConnectHost>): ConnectHost {
  return {
    id: 'alpha',
    label: 'alpha',
    hostname: 'alpha.example.test',
    username: 'alice',
    port: 443,
    secure: true,
    token: '',
    remember: false,
    lastConnectedAt: null,
    ...overrides,
  }
}

const barTarget = (): string | null => screen.getByTestId('gate-chrome').getAttribute('data-sign-in-to')

let lookBefore: string | null = null
beforeEach(() => {
  __resetConnectHostStoreForTests()
  localStorage.clear()
  __resetAutoSignInForTests()
  vi.stubGlobal('fetch', vi.fn(async (url: string) => {
    throw new Error(`unexpected fetch: ${url}`)
  }))
  lookBefore = document.documentElement.getAttribute('data-style')
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
  if (lookBefore === null) document.documentElement.removeAttribute('data-style')
  else document.documentElement.setAttribute('data-style', lookBefore)
})

describe('the bar: the pending bar for this server only when signing in moves the window', () => {
  it('a sign-in that switches a window which showed a bar: the pending bar for this server', () => {
    const host = makeHost()
    useConnectHostStore.getState().requestSignIn(host)
    render(<RemoteSignIn host={host} swap />)
    expect(barTarget()).toBe('alpha')
  })

  it('the startup sign-in (no bar shown yet): today\'s bar', () => {
    const host = makeHost()
    useConnectHostStore.getState().requestSignIn(host)
    render(<RemoteSignIn host={host} />)
    expect(barTarget()).toBe('')
  })

  it('the tile\'s management sign-in (the window stays): today\'s bar', () => {
    const host = makeHost()
    useConnectHostStore.getState().signInForManagement(host)
    render(<RemoteSignIn host={host} swap />)
    expect(barTarget()).toBe('')
  })

  it('the password-change step keeps the same bar', async () => {
    const host = makeHost({ token: 'restricted' })
    useConnectHostStore.getState().requestPasswordRotation(host)
    render(<RemoteSignIn host={host} swap />)
    await screen.findByText(ROTATION_COPY.title)
    expect(barTarget()).toBe('alpha')
  })
})

const card = (): HTMLElement => {
  const el = document.querySelector<HTMLElement>('[data-sign-in-card]')
  if (!el) throw new Error('no card')
  return el
}
const fields = (): HTMLInputElement[] =>
  Array.from(card().querySelectorAll<HTMLInputElement>('input:not([type="checkbox"])'))
const buttonNamed = (name: string): HTMLButtonElement => screen.getByRole('button', { name }) as HTMLButtonElement

describe('Glass: the card, fields and buttons read as Glass', () => {
  beforeEach(() => {
    document.documentElement.setAttribute('data-style', 'glass')
  })

  it('the sign-in form: the dialog\'s material and radius, the shared Input and Button', () => {
    const host = makeHost()
    useConnectHostStore.getState().requestSignIn(host)
    render(<RemoteSignIn host={host} swap />)
    const c = card()
    expect(c.getAttribute('data-material')).toBe('tile')
    expect(c.hasAttribute('data-floating')).toBe(true)
    expect(c.getAttribute('data-surface')).toBe('surface')
    expect(c.className).toContain('rounded-[var(--radius-box)]')
    expect(c.querySelector('form')).not.toBe(null)
    expect(fields()).toHaveLength(2)
    for (const f of fields()) {
      expect(f.getAttribute('data-k2-chamfer')).toBe('control')
      expect(f.className).toContain('rounded-[var(--radius-field)]')
      expect(f.className).toContain('border-[var(--color-control-edge)]')
      expect(f.className).toContain('w-full')
    }
    const connect = buttonNamed('Connect')
    expect(connect.type).toBe('submit')
    expect(connect.className).toContain('rounded-[var(--radius-field)]')
    expect(connect.className).toContain('bg-[var(--color-accent-fill)]')
    expect(connect.className).toContain('flex-1')
    const cancel = buttonNamed('Cancel')
    expect(cancel.type).toBe('button')
    expect(cancel.className).toContain('rounded-[var(--radius-field)]')
    expect(cancel.className).toContain('border-[var(--color-control-edge)]')
  })

  it('the password-change step: the same card, fields and buttons', async () => {
    const host = makeHost({ token: 'restricted' })
    useConnectHostStore.getState().requestPasswordRotation(host)
    render(<RemoteSignIn host={host} swap />)
    await screen.findByText(ROTATION_COPY.title)
    const c = card()
    expect(c.getAttribute('data-material')).toBe('tile')
    expect(c.className).toContain('rounded-[var(--radius-box)]')
    expect(fields()).toHaveLength(3)
    for (const f of fields()) {
      expect(f.getAttribute('data-k2-chamfer')).toBe('control')
      expect(f.className).toContain('rounded-[var(--radius-field)]')
    }
    expect(buttonNamed(ROTATION_COPY.submit).className).toContain('bg-[var(--color-accent-fill)]')
    expect(buttonNamed('Cancel').className).toContain('rounded-[var(--radius-field)]')
  })
})

describe('Terminal: the same shared card, fields and buttons, cut like every other Terminal form', () => {
  beforeEach(() => {
    document.documentElement.setAttribute('data-style', 'terminal')
  })

  it('guard: the sign-in form has the cut card, the shared fields (3:1 edge) and the accent fill', () => {
    const host = makeHost()
    useConnectHostStore.getState().requestSignIn(host)
    render(<RemoteSignIn host={host} swap />)
    expect(card().getAttribute('data-k2-chamfer')).toBe('surface')
    expect(fields()).toHaveLength(2)
    for (const f of fields()) {
      expect(f.getAttribute('data-k2-chamfer')).toBe('control')
      expect(f.className).toContain('border-[var(--color-control-edge)]')
      expect(f.className).toContain('placeholder:text-[var(--color-text-muted)]')
    }
    // The locked username keeps its edge at full strength (no fading).
    expect(fields()[0].readOnly).toBe(true)
    expect(fields()[0].className).not.toMatch(/(^|\s)opacity-\d/)
    expect(fields()[0].className).toContain('text-[var(--color-text-secondary)]')
    const connect = buttonNamed('Connect')
    expect(connect.getAttribute('data-k2-chamfer')).toBe('control')
    expect(connect.className).toContain('bg-[var(--color-accent-fill)]')
    expect(connect.className).not.toContain('bg-[var(--color-accent)]')
    expect(buttonNamed('Cancel').getAttribute('data-k2-chamfer')).toBe('control')
  })

  it('guard: the password-change step too, and its long label never wraps', async () => {
    const host = makeHost({ token: 'restricted' })
    useConnectHostStore.getState().requestPasswordRotation(host)
    render(<RemoteSignIn host={host} swap />)
    await screen.findByText(ROTATION_COPY.title)
    expect(card().getAttribute('data-k2-chamfer')).toBe('surface')
    expect(fields()).toHaveLength(3)
    for (const f of fields()) expect(f.getAttribute('data-k2-chamfer')).toBe('control')
    const submit = buttonNamed(ROTATION_COPY.submit)
    expect(submit.className).toContain('bg-[var(--color-accent-fill)]')
    expect(submit.className).toContain('whitespace-nowrap')
  })
})
