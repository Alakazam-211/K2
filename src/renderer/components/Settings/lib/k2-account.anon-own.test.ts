// A partner build whose brand file names its own account server and its own
// anon key: every account call carries that key as apikey, and never ours.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@/lib/brand', async (importOriginal) => ({
  ...(await importOriginal<typeof import('@/lib/brand')>()),
  ACCOUNT_DB: ['https://db.partner.example'],
  ACCOUNT_DB_ANON_KEY: 'eyJhbGciOiJIUzI1NiJ9.eyJyb2xlIjoiYW5vbiJ9.cGFydG5lci1rZXk',
}))

import { setConnectedAirgap } from '@/lib/airgap'
import { anonKeyHeader, refreshSession, setAccountDbBaseLoader, setAccountDbGuard, signIn, signOut } from './k2-account'

/** Our anon key (brand/k2's control.account_db_anon_key). */
const OURS =
  'eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJpc3MiOiJzdXBhYmFzZSIsInJlZiI6InR0Z2NhbGZyenpna3huZmVwa2l1Iiwicm9sZSI6ImFub24iLCJpYXQiOjE3ODA1MDIyMzksImV4cCI6MjA5NjA3ODIzOX0.L28xgtYkPEj5eCNDGO5Zf5xxhdKQLxKD8c1CJRHNqI8'
const OWN = 'eyJhbGciOiJIUzI1NiJ9.eyJyb2xlIjoiYW5vbiJ9.cGFydG5lci1rZXk'
const BASE = 'https://db.partner.example'

let fetchMock: ReturnType<typeof vi.fn>

beforeEach(() => {
  setConnectedAirgap(false)
  setAccountDbBaseLoader(async () => BASE)
  setAccountDbGuard(async () => ({ url: BASE, ok: true, error: null }))
  fetchMock = vi.fn(async () =>
    new Response(JSON.stringify({ access_token: 'a', refresh_token: 'r', user: { email: 'zoe@example.invalid' } }), {
      status: 200,
      headers: { 'Content-Type': 'application/json' },
    }),
  )
  vi.stubGlobal('fetch', fetchMock)
})

afterEach(() => {
  vi.unstubAllGlobals()
  setAccountDbBaseLoader(null)
  setAccountDbGuard(null)
})

describe('a brand that names its own anon key', () => {
  it('sends that key alone as apikey', async () => {
    expect(anonKeyHeader()).toEqual({ apikey: OWN })
    expect(anonKeyHeader(null)).toEqual({})
    await signIn('zoe@example.invalid', 'pw')
    await refreshSession('r')
    await signOut('a')
    expect(fetchMock).toHaveBeenCalledTimes(3)
    for (const [, init] of fetchMock.mock.calls as [string, RequestInit][]) {
      expect((init.headers as Record<string, string>).apikey).toBe(OWN)
      expect(JSON.stringify(init)).not.toContain(OURS)
    }
  })
})
