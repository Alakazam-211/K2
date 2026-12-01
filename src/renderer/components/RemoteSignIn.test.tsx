// @vitest-environment jsdom
//
// RemoteSignIn — forced-rotation step (PRD connect-login-edge-only W1–W4)
// and the D3 404 message. Real connect-host store, stubbed fetch, mocked
// Tauri invoke (fake keychain), GateChrome mocked (it pulls the whole
// top-bar). Fail loud: exact URLs, exact bodies, exact copy.

import { describe, it, expect, beforeEach, afterEach, vi } from 'vitest'
import { render, screen, fireEvent, waitFor, cleanup, act } from '@testing-library/react'

const fakeKeychain = new Map<string, string>()
// GH #42: when set, every keychain write fails the way a locked/denied
// keychain does (k2_secret_set rejects with the Rust error string).
let failSecretSet: string | null = null
vi.mock('@tauri-apps/api/core', () => ({
  invoke: vi.fn(async (cmd: string, args?: Record<string, unknown>) => {
    switch (cmd) {
      case 'connect_hosts_read':
        return '[]'
      case 'connect_hosts_write':
        return undefined
      case 'k2_secret_set':
        if (failSecretSet) throw failSecretSet
        fakeKeychain.set(`${args!.service}:${args!.account}`, args!.secret as string)
        return undefined
      case 'k2_secret_get':
        return fakeKeychain.get(`${args!.service}:${args!.account}`) ?? null
      case 'k2_secret_delete':
        fakeKeychain.delete(`${args!.service}:${args!.account}`)
        return undefined
      default:
        throw new Error(`unexpected invoke: ${cmd}`)
    }
  }),
}))
vi.mock('./TopBar/GateChrome', () => ({ default: () => <div data-testid="gate-chrome" /> }))

import { RemoteSignIn } from './RemoteSignIn'
import {
  useConnectHostStore,
  __resetConnectHostStoreForTests,
  K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE,
  type ConnectHost,
} from '@/stores/connect-host'
import { ROTATION_COPY } from '@/lib/password-rotation'
import { LOGIN_404_K2DEV_MESSAGE } from '@/lib/login-url'
import { useToastStore } from '@/stores/toast'
import { loginCoordinator } from '@/lib/host-login-coord'
import { __resetAutoSignInForTests } from '@/lib/auto-sign-in'

function makeHost(overrides?: Partial<ConnectHost>): ConnectHost {
  return {
    id: 'alpha',
    label: 'alpha',
    hostname: 'alpha.k2.dev',
    username: 'alice',
    port: 443,
    secure: true,
    token: '',
    remember: false,
    lastConnectedAt: null,
    ...overrides,
  }
}

function jsonRes(status: number, body: unknown): Response {
  return {
    ok: status >= 200 && status < 300,
    status,
    text: async () => JSON.stringify(body),
    json: async () => body,
  } as unknown as Response
}

type Call = { url: string; init: RequestInit }
function calls(fetchMock: ReturnType<typeof vi.fn>): Call[] {
  return fetchMock.mock.calls.map(([url, init]) => ({ url: url as string, init: (init ?? {}) as RequestInit }))
}

/** A scripted daemon: temp password → restricted session; change-password
 *  revokes it; the NEW password → a full session. */
function scriptedDaemon(opts: { policy?: unknown } = {}) {
  let rotated = false
  return vi.fn(async (url: string, init?: RequestInit) => {
    if (url === 'https://alpha.app.k2.dev/cli/auth/login') {
      const body = JSON.parse((init?.body as string) ?? '{}') as { username: string; password: string }
      if (body.password === 'temp-1' && !rotated) {
        return jsonRes(200, { token: 'restricted', username: body.username, expiresAt: 'x', mustChangePassword: true })
      }
      if (body.password === 'NewPass-123' && rotated) {
        return jsonRes(200, { token: 'full', username: body.username, expiresAt: 'x', mustChangePassword: false })
      }
      return jsonRes(401, { error: 'invalid username or password' })
    }
    if (url === 'https://alpha.k2.dev/cli/users/policy?token=restricted') {
      return jsonRes(200, opts.policy ?? { minLength: 8, requireSpecial: false, requireNumber: true, requireUppercase: false })
    }
    if (url === 'https://alpha.k2.dev/cli/auth/change-password?token=restricted') {
      const body = JSON.parse((init?.body as string) ?? '{}') as { currentPassword: string; newPassword: string }
      if (body.currentPassword !== 'temp-1') return jsonRes(401, { error: 'unauthorized' })
      rotated = true
      return jsonRes(200, { success: true })
    }
    throw new Error(`unexpected fetch: ${url}`)
  })
}

beforeEach(() => {
  fakeKeychain.clear()
  failSecretSet = null
  useToastStore.setState({ toasts: [] })
  __resetConnectHostStoreForTests()
  // The automatic sign-in gate's blocks and budget live in localStorage.
  localStorage.clear()
  __resetAutoSignInForTests()
})
afterEach(() => {
  cleanup()
  vi.unstubAllGlobals()
})

describe('RemoteSignIn — forced rotation after a temporary-password login (W1/W3)', () => {
  it('login → "Set a new password" (not switched) → change-password body → re-login → switched', async () => {
    const host = makeHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().requestSignIn(host)
    const fetchMock = scriptedDaemon()
    vi.stubGlobal('fetch', fetchMock)

    render(<RemoteSignIn host={host} />)

    fireEvent.change(screen.getByPlaceholderText('Server password'), { target: { value: 'temp-1' } })
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }))

    // The rotation step, with the W3 copy, and NOT signed in yet.
    await screen.findByText(ROTATION_COPY.title)
    expect(screen.getByText(ROTATION_COPY.lead)).toBeTruthy()
    expect(useConnectHostStore.getState().activeHost).toBe('local')
    // Temp password prefilled from what was just typed.
    const tempInput = screen.getByLabelText(ROTATION_COPY.currentLabel) as HTMLInputElement
    expect(tempInput.value).toBe('temp-1')
    // Policy hint reflects the host's policy (requireNumber).
    await screen.findByText('At least 8 characters · a number')

    // Client-side policy check fires before any network call.
    fireEvent.change(screen.getByLabelText(ROTATION_COPY.newLabel), { target: { value: 'nonumbers' } })
    fireEvent.change(screen.getByLabelText(ROTATION_COPY.confirmLabel), { target: { value: 'nonumbers' } })
    fireEvent.click(screen.getByRole('button', { name: ROTATION_COPY.submit }))
    await screen.findByText('Password must include a number.')
    expect(calls(fetchMock).some((c) => c.url.includes('change-password'))).toBe(false)

    // Mismatch check.
    fireEvent.change(screen.getByLabelText(ROTATION_COPY.newLabel), { target: { value: 'NewPass-123' } })
    fireEvent.change(screen.getByLabelText(ROTATION_COPY.confirmLabel), { target: { value: 'NewPass-124' } })
    fireEvent.click(screen.getByRole('button', { name: ROTATION_COPY.submit }))
    await screen.findByText(ROTATION_COPY.mismatch)

    // Real submit.
    fireEvent.change(screen.getByLabelText(ROTATION_COPY.confirmLabel), { target: { value: 'NewPass-123' } })
    fireEvent.click(screen.getByRole('button', { name: ROTATION_COPY.submit }))

    await waitFor(() => {
      expect(useConnectHostStore.getState().activeHost).not.toBe('local')
    })
    const s = useConnectHostStore.getState()
    expect((s.activeHost as ConnectHost).token).toBe('full')
    expect(s.pendingSignIn).toBeNull()
    expect(s.signInRotate).toBe(false)

    const seq = calls(fetchMock)
    const change = seq.find((c) => c.url.includes('/cli/auth/change-password'))!
    expect(change.init.method).toBe('POST')
    expect(JSON.parse(change.init.body as string)).toEqual({ currentPassword: 'temp-1', newPassword: 'NewPass-123' })
    // Two logins, both through the edge URL: temp, then the NEW password.
    const logins = seq.filter((c) => c.url === 'https://alpha.app.k2.dev/cli/auth/login')
    expect(logins.map((c) => (JSON.parse(c.init.body as string) as { password: string }).password)).toEqual([
      'temp-1',
      'NewPass-123',
    ])
    // Order: login → policy → change-password → login.
    const order = seq.map((c) => c.url.replace(/\?.*$/, ''))
    expect(order.indexOf('https://alpha.k2.dev/cli/auth/change-password')).toBeGreaterThan(
      order.indexOf('https://alpha.k2.dev/cli/users/policy'),
    )
    expect(order.lastIndexOf('https://alpha.app.k2.dev/cli/auth/login')).toBeGreaterThan(
      order.indexOf('https://alpha.k2.dev/cli/auth/change-password'),
    )
  })

  it('"Remember password" stores the NEW password, never the temporary one', async () => {
    const host = makeHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().requestSignIn(host)
    vi.stubGlobal('fetch', scriptedDaemon())
    render(<RemoteSignIn host={host} />)

    fireEvent.click(screen.getByLabelText(/Remember password/))
    fireEvent.change(screen.getByPlaceholderText('Server password'), { target: { value: 'temp-1' } })
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }))
    await screen.findByText(ROTATION_COPY.title)
    fireEvent.change(screen.getByLabelText(ROTATION_COPY.newLabel), { target: { value: 'NewPass-123' } })
    fireEvent.change(screen.getByLabelText(ROTATION_COPY.confirmLabel), { target: { value: 'NewPass-123' } })
    fireEvent.click(screen.getByRole('button', { name: ROTATION_COPY.submit }))

    await waitFor(() => {
      expect(fakeKeychain.get(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:alpha`)).toBe('NewPass-123')
    })
    expect(useConnectHostStore.getState().hosts.find((h) => h.id === 'alpha')?.remember).toBe(true)
  })

  it('a wrong temporary password on change-password surfaces the 401 copy and stays on the step', async () => {
    const host = makeHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().requestSignIn(host)
    vi.stubGlobal('fetch', scriptedDaemon())
    render(<RemoteSignIn host={host} />)
    fireEvent.change(screen.getByPlaceholderText('Server password'), { target: { value: 'temp-1' } })
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }))
    await screen.findByText(ROTATION_COPY.title)
    fireEvent.change(screen.getByLabelText(ROTATION_COPY.currentLabel), { target: { value: 'temp-WRONG' } })
    fireEvent.change(screen.getByLabelText(ROTATION_COPY.newLabel), { target: { value: 'NewPass-123' } })
    fireEvent.change(screen.getByLabelText(ROTATION_COPY.confirmLabel), { target: { value: 'NewPass-123' } })
    fireEvent.click(screen.getByRole('button', { name: ROTATION_COPY.submit }))
    await screen.findByText(ROTATION_COPY.badCurrent)
    expect(useConnectHostStore.getState().activeHost).toBe('local')
    expect(screen.getByText(ROTATION_COPY.title)).toBeTruthy()
  })
})

describe('RemoteSignIn — opened directly on the rotation step (W2 / pickHost)', () => {
  it('signInRotate: no login attempt; the saved temp password is NOT read back (typed); completes with a switch', async () => {
    const host = makeHost({ token: 'restricted', remember: true })
    useConnectHostStore.getState().addHost(host)
    fakeKeychain.set(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:alpha`, 'temp-1')
    useConnectHostStore.getState().requestPasswordRotation(host)
    const fetchMock = scriptedDaemon()
    vi.stubGlobal('fetch', fetchMock)

    render(<RemoteSignIn host={host} />)
    await screen.findByText(ROTATION_COPY.title)
    // The must-change answer came from another flow: no prefill from the
    // keychain; the person types the temporary password.
    await new Promise((r) => setTimeout(r, 20))
    expect((screen.getByLabelText(ROTATION_COPY.currentLabel) as HTMLInputElement).value).toBe('')
    fireEvent.change(screen.getByLabelText(ROTATION_COPY.currentLabel), { target: { value: 'temp-1' } })
    // No password-form login was fired — the session already exists.
    expect(calls(fetchMock).filter((c) => c.url.includes('/cli/auth/login'))).toHaveLength(0)

    fireEvent.change(screen.getByLabelText(ROTATION_COPY.newLabel), { target: { value: 'NewPass-123' } })
    fireEvent.change(screen.getByLabelText(ROTATION_COPY.confirmLabel), { target: { value: 'NewPass-123' } })
    fireEvent.click(screen.getByRole('button', { name: ROTATION_COPY.submit }))
    await waitFor(() => {
      expect(useConnectHostStore.getState().activeHost).not.toBe('local')
    })
    expect((useConnectHostStore.getState().activeHost as ConnectHost).token).toBe('full')
    expect(fakeKeychain.get(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:alpha`)).toBe('NewPass-123')
  })

  it('Cancel on the direct step closes the overlay', async () => {
    const host = makeHost({ token: 'restricted' })
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().requestPasswordRotation(host)
    vi.stubGlobal('fetch', scriptedDaemon())
    render(<RemoteSignIn host={host} />)
    await screen.findByText(ROTATION_COPY.title)
    fireEvent.click(screen.getByRole('button', { name: 'Cancel' }))
    expect(useConnectHostStore.getState().pendingSignIn).toBeNull()
    expect(useConnectHostStore.getState().signInRotate).toBe(false)
  })
})

describe('RemoteSignIn — D3: 404 from a hosted host', () => {
  it('shows the update-both-sides message', async () => {
    const host = makeHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().requestSignIn(host)
    vi.stubGlobal('fetch', vi.fn(async () => jsonRes(404, { error: 'not_found' })))
    render(<RemoteSignIn host={host} />)
    fireEvent.change(screen.getByPlaceholderText('Server password'), { target: { value: 'pw' } })
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }))
    await screen.findByText(LOGIN_404_K2DEV_MESSAGE)
    expect(useConnectHostStore.getState().activeHost).toBe('local')
  })
})

describe('RemoteSignIn — 0.46.20: a locked login says how long to wait', () => {
  function lockedRes(retryAfterSecs: number, header: string | null): Response {
    const body = { error: 'Too many tries. Try again in 15 minutes.', code: 'signin_locked', retryAfterSecs }
    return {
      ok: false,
      status: 423,
      headers: new Headers(header === null ? {} : { 'Retry-After': header }),
      text: async () => JSON.stringify(body),
      json: async () => body,
    } as unknown as Response
  }

  function signIn(res: Response): void {
    const host = makeHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().requestSignIn(host)
    vi.stubGlobal('fetch', vi.fn(async () => res))
    render(<RemoteSignIn host={host} />)
    fireEvent.change(screen.getByPlaceholderText('Server password'), { target: { value: 'pw' } })
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }))
  }

  it('shows the minutes from Retry-After, not a wrong-password message', async () => {
    signIn(lockedRes(900, '900'))
    await screen.findByText('Too many tries. Try again in 15 minutes.')
    expect(screen.queryByText('Invalid username or password.')).toBeNull()
    expect(useConnectHostStore.getState().activeHost).toBe('local')
  })

  it('rounds up to whole minutes', async () => {
    signIn(lockedRes(61, '61'))
    await screen.findByText('Too many tries. Try again in 2 minutes.')
  })

  it('says "1 minute" for under a minute', async () => {
    signIn(lockedRes(30, '30'))
    await screen.findByText('Too many tries. Try again in 1 minute.')
  })

  it('falls back to the body when the header is missing', async () => {
    signIn(lockedRes(1800, null))
    await screen.findByText('Too many tries. Try again in 30 minutes.')
  })
})

describe('RemoteSignIn — remembered password and the keychain (GH #42)', () => {
  it('a failed keychain write is shown and the host is NOT saved as remembered', async () => {
    failSecretSet = 'failed to store secret: User interaction is not allowed.'
    const host = makeHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().requestSignIn(host)
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      if (url === 'https://alpha.app.k2.dev/cli/auth/login') {
        return jsonRes(200, { token: 'full', username: 'alice', expiresAt: 'x', mustChangePassword: false })
      }
      throw new Error(`unexpected fetch: ${url}`)
    }))
    render(<RemoteSignIn host={host} />)

    fireEvent.click(screen.getByLabelText(/Remember password/))
    fireEvent.change(screen.getByPlaceholderText('Server password'), { target: { value: 'pw-1' } })
    fireEvent.click(screen.getByRole('button', { name: 'Connect' }))

    // Still signs in (the login itself worked)…
    await waitFor(() => {
      expect((useConnectHostStore.getState().activeHost as ConnectHost).token).toBe('full')
    })
    // …but nothing claims the password is remembered.
    expect(fakeKeychain.get(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:alpha`)).toBeUndefined()
    expect(useConnectHostStore.getState().hosts.find((h) => h.id === 'alpha')?.remember).toBe(false)
    expect((useConnectHostStore.getState().activeHost as ConnectHost).remember).toBe(false)
    const toasts = useToastStore.getState().toasts
    expect(toasts).toHaveLength(1)
    expect(toasts[0].type).toBe('error')
    expect(toasts[0].message).toBe(
      "Signed in, but your password couldn't be saved to the keychain " +
        '(failed to store secret: User interaction is not allowed.). ' +
        "You'll need to enter it next time.",
    )
  })

  it('remember is on but the keychain has no password: says so instead of a silent empty field', async () => {
    const host = makeHost({ remember: true })
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().requestSignIn(host)
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      throw new Error(`unexpected fetch: ${url}`)
    }))
    render(<RemoteSignIn host={host} />)

    await screen.findByText(
      'Your saved password was not found in the keychain. Enter it again to sign in and save it.',
    )
    expect((screen.getByPlaceholderText('Server password') as HTMLInputElement).value).toBe('')
  })
})

describe('RemoteSignIn — one request per sign-in', () => {
  /** A login that answers only when told to, counting POSTs. */
  function pendingLogin() {
    const answers: ((r: Response) => void)[] = []
    const fetchMock = vi.fn(async (url: string) => {
      if (url !== 'https://alpha.app.k2.dev/cli/auth/login') throw new Error(`unexpected fetch: ${url}`)
      return new Promise<Response>((r) => answers.push(r))
    })
    vi.stubGlobal('fetch', fetchMock)
    return { fetchMock, answers }
  }

  function openForm(): { form: HTMLFormElement; button: HTMLButtonElement } {
    const host = makeHost()
    useConnectHostStore.getState().addHost(host)
    useConnectHostStore.getState().requestSignIn(host)
    render(<RemoteSignIn host={host} />)
    fireEvent.change(screen.getByPlaceholderText('Server password'), { target: { value: 'pw-1' } })
    const button = screen.getByRole('button', { name: 'Connect' }) as HTMLButtonElement
    return { form: button.closest('form')!, button }
  }

  // Enter in a field submits the form (implicit submission).
  const enter = (form: HTMLFormElement): boolean =>
    form.dispatchEvent(new Event('submit', { bubbles: true, cancelable: true }))

  it('Enter and a click before the re-render send ONE login', async () => {
    const { fetchMock } = pendingLogin()
    const { form, button } = openForm()
    act(() => {
      enter(form)
      button.click()
    })
    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(1))
    // A late Enter while it is in flight sends nothing either.
    act(() => {
      enter(form)
    })
    await new Promise((r) => setTimeout(r, 20))
    expect(fetchMock).toHaveBeenCalledTimes(1)
    expect(button.disabled).toBe(true)
  })

  it('a double click sends ONE login', async () => {
    const { fetchMock } = pendingLogin()
    const { button } = openForm()
    act(() => {
      button.click()
      button.click()
    })
    await new Promise((r) => setTimeout(r, 20))
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  it('after a 401 the button works again, and a second deliberate submit sends a second login', async () => {
    const { fetchMock, answers } = pendingLogin()
    const { button } = openForm()
    fireEvent.click(button)
    await waitFor(() => expect(answers).toHaveLength(1))
    answers[0]!(jsonRes(401, { error: 'invalid username or password' }))
    await screen.findByText('Invalid username or password.')
    expect(button.disabled).toBe(false)
    fireEvent.click(button)
    await waitFor(() => expect(fetchMock).toHaveBeenCalledTimes(2))
  })
})

describe('RemoteSignIn — the saved password goes through the automatic sign-in gate', () => {
  it('when an automatic try already failed for this server, it makes none and says why', async () => {
    const host = makeHost({ remember: true })
    useConnectHostStore.getState().addHost(host)
    fakeKeychain.set(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:alpha`, 'old-password')
    loginCoordinator.setBlock('alpha.k2.dev', 'refused')
    useConnectHostStore.getState().requestSignIn(host)
    const fetchMock = vi.fn(async (url: string) => {
      throw new Error(`unexpected fetch: ${url}`)
    })
    vi.stubGlobal('fetch', fetchMock)
    render(<RemoteSignIn host={host} />)
    await screen.findByText('alpha refused the saved password. Sign in again.')
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it('one automatic try; when it is refused, opening the form again tries nothing', async () => {
    const host = makeHost({ remember: true })
    useConnectHostStore.getState().addHost(host)
    fakeKeychain.set(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:alpha`, 'old-password')
    useConnectHostStore.getState().requestSignIn(host)
    const fetchMock = vi.fn(async () => jsonRes(401, { error: 'invalid username or password' }))
    vi.stubGlobal('fetch', fetchMock)
    const first = render(<RemoteSignIn host={host} />)
    await screen.findByText('Invalid username or password.')
    expect(fetchMock).toHaveBeenCalledTimes(1)
    first.unmount()
    render(<RemoteSignIn host={host} />)
    await screen.findByText('alpha refused the saved password. Sign in again.')
    await screen.findByRole('button', { name: 'Forget saved password' })
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })
})

describe('RemoteSignIn — after the saved password is refused', () => {
  it('the field is empty, and "Forget saved password" is offered; nothing is forgotten until it is chosen', async () => {
    const host = makeHost({ remember: true })
    useConnectHostStore.getState().addHost(host)
    fakeKeychain.set(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:alpha`, 'old-password')
    useConnectHostStore.getState().requestSignIn(host)
    vi.stubGlobal('fetch', vi.fn(async () => jsonRes(401, { error: 'invalid username or password' })))
    render(<RemoteSignIn host={host} />)
    await screen.findByText('Invalid username or password.')
    const offer = await screen.findByRole('button', { name: 'Forget saved password' })
    expect((screen.getByPlaceholderText('Server password') as HTMLInputElement).value).toBe('')
    // Offered, not done.
    expect(fakeKeychain.get(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:alpha`)).toBe('old-password')
    expect(useConnectHostStore.getState().hosts.find((h) => h.id === 'alpha')?.remember).toBe(true)

    fireEvent.click(offer)
    await screen.findByText('Saved password forgotten.')
    expect(screen.queryByRole('button', { name: 'Forget saved password' })).toBeNull()
    expect(fakeKeychain.get(`${K2_CONNECT_PASSWORD_KEYCHAIN_SERVICE}:alpha`)).toBeUndefined()
    expect(useConnectHostStore.getState().hosts.find((h) => h.id === 'alpha')?.remember).toBe(false)
    expect((screen.getByLabelText(/Remember password/) as HTMLInputElement).checked).toBe(false)
  })

  it('no offer when no password is saved', async () => {
    const host = makeHost({ remember: true })
    useConnectHostStore.getState().addHost(host)
    loginCoordinator.setBlock('alpha.k2.dev', 'refused')
    useConnectHostStore.getState().requestSignIn(host)
    vi.stubGlobal('fetch', vi.fn(async (url: string) => {
      throw new Error(`unexpected fetch: ${url}`)
    }))
    render(<RemoteSignIn host={host} />)
    await screen.findByText('alpha refused the saved password. Sign in again.')
    await new Promise((r) => setTimeout(r, 20))
    expect(screen.queryByRole('button', { name: 'Forget saved password' })).toBeNull()
  })
})
