// 0.46.6: the account server address comes from the daemon (connectDbUrl /
// K2_CONNECT_DB_URL); the default is unchanged and nothing ever switches
// hosts on its own.

import { describe, it, expect, vi, beforeEach, afterEach } from 'vitest'
import { setConnectedAirgap } from '@/lib/airgap'
import { ACCOUNT_DB, PRODUCT_NAME } from '@/lib/brand'
import {
  DEFAULT_ACCOUNT_DB_URL,
  noAccountServerLine,
  accountDbBase,
  claimSubdomain,
  listSubdomains,
  refreshSession,
  releaseSubdomain,
  setAccountDbBaseLoader,
  setAccountDbGuard,
  accountDbNeedsCheck,
  signIn,
  signOut,
  supabaseRestGet,
} from './k2-account'

function respond(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/json' } })
}

const SESSION = { access_token: 'a', refresh_token: 'r', user: { email: 'r@k2.dev' } }

let fetchMock: ReturnType<typeof vi.fn>

beforeEach(() => {
  setConnectedAirgap(false)
  setAccountDbBaseLoader(null)
  setAccountDbGuard(null)
  fetchMock = vi.fn()
  vi.stubGlobal('fetch', fetchMock)
})

afterEach(() => {
  vi.unstubAllGlobals()
  setAccountDbBaseLoader(null)
  setAccountDbGuard(null)
})

/** Every account call, each answered with a body it accepts. */
async function callEverything(): Promise<void> {
  fetchMock.mockImplementation(async (url: string) => {
    if (url.includes('/auth/v1/token')) return respond(200, SESSION)
    if (url.includes('/rest/v1/subdomains')) return respond(200, [])
    if (url.includes('/rpc/claim_subdomain')) return respond(200, [{ claimed: true }])
    return respond(200, {})
  })
  await signIn('r@k2.dev', 'pw')
  await refreshSession('r')
  await listSubdomains('a')
  await claimSubdomain('a', 'rosita', 'dev-1')
  await releaseSubdomain('a', 'rosita', 'dev-1')
  await supabaseRestGet('compute_machines?select=sub', 'a')
  await signOut('a')
}

describe('account server base URL', () => {
  it('defaults to the Supabase project when no loader is installed', async () => {
    expect(DEFAULT_ACCOUNT_DB_URL).toBe('https://ttgcalfrzzgkxnfepkiu.supabase.co')
    expect(await accountDbBase()).toBe(DEFAULT_ACCOUNT_DB_URL)
    await callEverything()
    expect(fetchMock).toHaveBeenCalledTimes(7)
    for (const [url] of fetchMock.mock.calls as [string][]) {
      expect(url.startsWith(`${DEFAULT_ACCOUNT_DB_URL}/`)).toBe(true)
    }
  })

  it('sends every call to the daemon-resolved override', async () => {
    setAccountDbBaseLoader(async () => 'https://db.example.test/')
    setAccountDbGuard(async () => ({ url: 'https://db.example.test', ok: true, error: null }))
    expect(await accountDbBase()).toBe('https://db.example.test')
    await callEverything()
    expect(fetchMock).toHaveBeenCalledTimes(7)
    for (const [url] of fetchMock.mock.calls as [string][]) {
      expect(url.startsWith('https://db.example.test/')).toBe(true)
      expect(url).not.toContain('supabase.co')
    }
  })

  it('never follows a redirect: every account call says redirect: error (a 307 would replay a token)', async () => {
    await callEverything()
    expect(fetchMock).toHaveBeenCalledTimes(7)
    for (const [url, init] of fetchMock.mock.calls as [string, RequestInit][]) {
      expect(init.redirect, url).toBe('error')
    }
  })

  it('an older daemon with no answer means the default', async () => {
    setAccountDbBaseLoader(async () => null)
    expect(await accountDbBase()).toBe(DEFAULT_ACCOUNT_DB_URL)
  })

  it('the built-in default is the brand file\'s first account database', () => {
    expect(DEFAULT_ACCOUNT_DB_URL).toBe(ACCOUNT_DB[0] ?? '')
  })

  it('a daemon with no account server (its brand lists none) is an error and nothing is sent', async () => {
    const line = noAccountServerLine()
    expect(line).toBe(`${PRODUCT_NAME} has no account server set up, so there is nothing to sign in to. Nothing was sent anywhere.`)
    setAccountDbBaseLoader(async () => '')
    await expect(accountDbBase()).rejects.toThrow(line)
    await expect(signIn('r@k2.dev', 'pw')).rejects.toThrow(line)
    await expect(refreshSession('r')).rejects.toThrow(line)
    await expect(listSubdomains('a')).rejects.toThrow(line)
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it('a failed lookup is an error and nothing is sent anywhere', async () => {
    setAccountDbBaseLoader(async () => {
      throw new Error('daemon down')
    })
    await expect(signIn('r@k2.dev', 'pw')).rejects.toThrow(/account server address/)
    await expect(refreshSession('r')).rejects.toThrow(/account server address/)
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it('a 401 from the server is reported, never retried on another host', async () => {
    setAccountDbBaseLoader(async () => 'https://db.example.test')
    setAccountDbGuard(async () => ({ url: 'https://db.example.test', ok: true, error: null }))
    fetchMock.mockResolvedValue(respond(401, { error_description: 'Invalid login credentials' }))
    await expect(signIn('r@k2.dev', 'pw')).rejects.toThrow('Invalid login credentials')
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })
})

// 0.46.19 (connect-db-guard-v1): the daemon checks a non-Supabase account
// server before a password or refresh token goes to it.
describe('account server check', () => {
  const FAILED =
    'the account server db.k2.dev failed its check: its answer has no X-K2-DB: 1 header. Nothing was sent to it.'

  it('only https bases other than the Supabase project are checked', () => {
    expect(accountDbNeedsCheck(DEFAULT_ACCOUNT_DB_URL)).toBe(false)
    expect(accountDbNeedsCheck('https://db.k2.dev')).toBe(true)
    expect(accountDbNeedsCheck('https://db.k5.dev')).toBe(true)
    expect(accountDbNeedsCheck('http://127.0.0.1:5999')).toBe(false)
  })

  it('a failed check refuses the sign-in and sends nothing anywhere', async () => {
    setAccountDbBaseLoader(async () => 'https://db.k2.dev')
    const guard = vi.fn(async () => ({ url: 'https://db.k2.dev', ok: false, error: FAILED }))
    setAccountDbGuard(guard)
    await expect(signIn('r@k2.dev', 'pw')).rejects.toThrow(FAILED)
    await expect(refreshSession('r')).rejects.toThrow(FAILED)
    expect(guard).toHaveBeenCalledTimes(2)
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it('no daemon to check with means nothing is sent (never the default instead)', async () => {
    setAccountDbBaseLoader(async () => 'https://db.k2.dev')
    await expect(signIn('r@k2.dev', 'pw')).rejects.toThrow(/db\.k2\.dev can't be checked/)
    setAccountDbGuard(async () => {
      throw new Error('daemon down')
    })
    await expect(signIn('r@k2.dev', 'pw')).rejects.toThrow(/check the account server db\.k2\.dev: daemon down/)
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it('a check of another base than the one asked refuses', async () => {
    setAccountDbBaseLoader(async () => 'https://db.k2.dev')
    setAccountDbGuard(async () => ({ url: 'https://db.k5.dev', ok: true, error: null }))
    await expect(signIn('r@k2.dev', 'pw')).rejects.toThrow(/changed while signing in/)
    expect(fetchMock).not.toHaveBeenCalled()
  })

  it('a passed check lets the grant go to that host only', async () => {
    setAccountDbBaseLoader(async () => 'https://db.k2.dev')
    setAccountDbGuard(async () => ({ url: 'https://db.k2.dev', ok: true, error: null }))
    fetchMock.mockResolvedValue(respond(200, SESSION))
    await signIn('r@k2.dev', 'pw')
    expect(fetchMock).toHaveBeenCalledTimes(1)
    expect((fetchMock.mock.calls[0] as [string])[0]).toBe('https://db.k2.dev/auth/v1/token?grant_type=password')
  })

  it('a 401 or 403 checks again, and a failure then is the error shown', async () => {
    setAccountDbBaseLoader(async () => 'https://db.k2.dev')
    const answers = [true, false]
    const guard = vi.fn(async () => {
      const ok = answers.shift() ?? false
      return { url: 'https://db.k2.dev', ok, error: ok ? null : FAILED }
    })
    setAccountDbGuard(guard)
    fetchMock.mockResolvedValue(respond(403, { error_description: 'forbidden' }))
    await expect(signIn('r@k2.dev', 'pw')).rejects.toThrow(FAILED)
    expect(guard).toHaveBeenCalledTimes(2)
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  it('the Supabase project is never checked', async () => {
    const guard = vi.fn(async () => ({ url: DEFAULT_ACCOUNT_DB_URL, ok: false, error: 'never' }))
    setAccountDbGuard(guard)
    fetchMock.mockResolvedValue(respond(200, SESSION))
    await signIn('r@k2.dev', 'pw')
    expect(guard).not.toHaveBeenCalled()
  })
})
