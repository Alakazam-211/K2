// A partner build whose brand file names its own account server and no anon
// key: no account call carries an apikey, and never ours.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/lib/brand', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/brand')>()),
  ACCOUNT_DB: ['https://db.partner.example'],
  ACCOUNT_DB_ANON_KEY: null,
}))

import { setConnectedAirgap } from '@/lib/airgap'
import {
  DEFAULT_ACCOUNT_DB_URL,
  anonKeyHeader,
  claimSubdomain,
  listSubdomains,
  refreshSession,
  setAccountDbBaseLoader,
  setAccountDbGuard,
  signIn,
  signOut,
} from './k2-account'

/** Our anon key (brand/k2's control.account_db_anon_key). */
const OURS =
  'eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJzdXBhYmFzZSIsInJlZiI6InR0Z2NhbGZyenpna3huZmVwa2l1Iiwicm9sZSI6ImFub24iLCJpYXQiOjE3ODA1MDIyMzksImV4cCI6MjA5NjA3ODIzOX0.L28xgtYkPEj5eCNDGO5Zf5xxhdKQLxKD8c1CJRHNqI8'
const BASE = 'https://db.partner.example'

let fetchMock: ReturnType<typeof vi.fn>

beforeEach(() => {
  setConnectedAirgap(false)
  setAccountDbBaseLoader(async () => BASE)
  setAccountDbGuard(async () => ({ url: BASE, ok: true, error: null }))
  fetchMock = vi.fn(async (url: string) => {
    const body = url.includes('/auth/v1/token')
      ? { access_token: 'a', refresh_token: 'r', user: { email: 'zoe@example.invalid' } }
      : url.includes('/rpc/claim_subdomain')
        ? [{ claimed: true }]
        : []
    return new Response(JSON.stringify(body), { status: 200, headers: { 'Content-Type': 'application/json' } })
  })
  vi.stubGlobal('fetch', fetchMock)
})

afterEach(() => {
  vi.unstubAllGlobals()
  setAccountDbBaseLoader(null)
  setAccountDbGuard(null)
})

describe('a brand that names no anon key', () => {
  it('sends no apikey on any account call, and never ours', async () => {
    expect(DEFAULT_ACCOUNT_DB_URL).toBe(BASE)
    expect(anonKeyHeader()).toEqual({})
    await signIn('zoe@example.invalid', 'pw')
    await refreshSession('r')
    await listSubdomains('a')
    await claimSubdomain('a', 'zoe', 'dev-1')
    await signOut('a')
    expect(fetchMock).toHaveBeenCalledTimes(5)
    for (const [url, init] of fetchMock.mock.calls as [string, RequestInit][]) {
      expect(url.startsWith(`${BASE}/`)).toBe(true)
      const headers = (init.headers ?? {}) as Record<string, string>
      expect(Object.keys(headers).map((k) => k.toLowerCase())).not.toContain('apikey')
      expect(JSON.stringify(init)).not.toContain(OURS)
    }
  })
})
