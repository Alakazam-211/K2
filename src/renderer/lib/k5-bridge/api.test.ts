// T8c (handover v2 §6.6): the WebView never receives an app-set value. The
// Rust command's reply is narrowed to counts before anything in the page
// sees it, whatever the reply carries.
import { beforeEach, describe, expect, it, vi } from 'vitest'

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))

import { invoke } from '@tauri-apps/api/core'
import { countsOnly, sendAppSet } from './api'

const VALUE = 'k2c_live_session_token_0123456789'

beforeEach(() => {
  vi.mocked(invoke).mockReset()
})

describe('the app-set reply the page sees (T8c)', () => {
  it('is counts only, even when the reply carries more', async () => {
    vi.mocked(invoke).mockResolvedValue({
      items: 5,
      counts: { hostTokens: 3, hostPasswords: 1, connectAccount: 1, leaked: VALUE },
      token: VALUE,
      values: [VALUE],
    })
    const hosts = [{ hostId: 'h1', host: 'lab.example.net', port: 443, secure: true }]
    const got = await sendAppSet(hosts)
    expect(invoke).toHaveBeenCalledWith('k5_handover_send_app_set', { hosts })
    expect(got).toEqual({ items: 5, counts: { hostTokens: 3, hostPasswords: 1, connectAccount: 1 } })
    expect(Object.keys(got).sort()).toEqual(['counts', 'items'])
    expect(JSON.stringify(got)).not.toContain(VALUE)
  })

  it('anything that isn’t a number is dropped', () => {
    expect(countsOnly(null)).toEqual({ items: 0, counts: {} })
    expect(countsOnly('secret')).toEqual({ items: 0, counts: {} })
    expect(countsOnly({ items: '5', counts: [VALUE] })).toEqual({ items: 0, counts: {} })
    expect(countsOnly({ items: Infinity, counts: { a: NaN, b: 2, c: { v: VALUE } } })).toEqual({ items: 0, counts: { b: 2 } })
  })
})
