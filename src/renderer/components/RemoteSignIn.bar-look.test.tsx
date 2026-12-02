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
// Look: in Glass the card is the shared Surface on the dialog's material
// (rounded by the box radius) and the fields and buttons are the shared
// Input and Button; in Terminal the page is exactly as it was: square, no cut
// corners, the same classes on every field and button.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, render, screen, waitFor } from '@testing-library/react'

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

  it('follows a change of look while open', async () => {
    document.documentElement.setAttribute('data-style', 'terminal')
    const host = makeHost()
    useConnectHostStore.getState().requestSignIn(host)
    render(<RemoteSignIn host={host} swap />)
    expect(fields()[0].hasAttribute('data-k2-chamfer')).toBe(false)
    act(() => {
      document.documentElement.setAttribute('data-style', 'glass')
    })
    await waitFor(() => expect(fields()[0].getAttribute('data-k2-chamfer')).toBe('control'))
  })
})

// Today's classes, written out, so any drift in Terminal fails here.
const FIELD =
  'w-full px-2.5 py-1.5 text-[13px] bg-[var(--color-bg)] border border-[var(--color-border)] text-[var(--color-text-primary)] outline-none focus:border-[var(--color-accent)]'
const PRIMARY =
  'flex-1 px-4 py-1.5 text-[13px] text-[var(--color-on-accent)] bg-[var(--color-accent)] hover:opacity-90 cursor-pointer disabled:opacity-60 disabled:cursor-progress'
const SECONDARY =
  'px-4 py-1.5 text-[13px] border border-[var(--color-border)] text-[var(--color-text-secondary)] hover:bg-[var(--color-bg-elevated)] cursor-pointer disabled:opacity-60'
const classes = (el: Element): string[] => el.className.split(/\s+/).filter(Boolean).sort()

describe('Terminal: the page is as it was', () => {
  beforeEach(() => {
    document.documentElement.setAttribute('data-style', 'terminal')
  })

  it('the sign-in form: square card, today\'s fields and buttons, nothing cut', () => {
    const host = makeHost()
    useConnectHostStore.getState().requestSignIn(host)
    render(<RemoteSignIn host={host} swap />)
    const c = card()
    // Today's card classes, plus the Surface's radius and ring, which are 0
    // and none in Terminal; no chamfer anywhere on the page.
    expect(classes(c)).toEqual(
      classes({
        className:
          'w-[360px] max-w-[calc(var(--k2-vw)*0.9)] p-7 border border-[var(--color-border)] bg-[var(--color-bg-surface)] rounded-[var(--radius-box)] [box-shadow:var(--ring-surface)]',
      } as Element),
    )
    expect(c.hasAttribute('data-k2-chamfer')).toBe(false)
    expect(document.querySelector('[data-k2-chamfer]:not([type="checkbox"])')).toBe(null)
    expect(classes(c.querySelector('form')!)).toEqual(['flex', 'flex-col', 'gap-3.5'])
    const [user, pw] = fields()
    expect(classes(user)).toEqual(classes({ className: `${FIELD} opacity-70 disabled:opacity-60` } as Element))
    expect(classes(pw)).toEqual(classes({ className: `${FIELD} disabled:opacity-60` } as Element))
    expect(classes(buttonNamed('Connect'))).toEqual(classes({ className: PRIMARY } as Element))
    expect(buttonNamed('Connect').type).toBe('submit')
    expect(classes(buttonNamed('Cancel'))).toEqual(classes({ className: SECONDARY } as Element))
    expect(buttonNamed('Cancel').type).toBe('button')
  })

  it('the password-change step: today\'s fields and buttons', async () => {
    const host = makeHost({ token: 'restricted' })
    useConnectHostStore.getState().requestPasswordRotation(host)
    render(<RemoteSignIn host={host} swap />)
    await screen.findByText(ROTATION_COPY.title)
    expect(classes(card())).toContain('gap-3.5')
    expect(document.querySelector('[data-k2-chamfer]:not([type="checkbox"])')).toBe(null)
    expect(fields()).toHaveLength(3)
    for (const f of fields()) expect(classes(f)).toEqual(classes({ className: `${FIELD} disabled:opacity-60` } as Element))
    expect(classes(buttonNamed(ROTATION_COPY.submit))).toEqual(classes({ className: PRIMARY } as Element))
    expect(classes(buttonNamed('Cancel'))).toEqual(classes({ className: SECONDARY } as Element))
  })
})
