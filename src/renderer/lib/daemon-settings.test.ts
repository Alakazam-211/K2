// Raising a server-wide master through settings/update (0.46.20): the daemon
// asks for the person's confirm; the write goes once more with the token
// from the app's confirm sheet. A cancel sends nothing more.

import { beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({ presenceConfirm: vi.fn() }))

vi.mock('@/kessel/daemon-ws', () => ({
  getDaemonWs: async () => ({ port: 47800, token: 'local-tok', host: '127.0.0.1', secure: false }),
  invalidateDaemonWs: () => {},
  daemonHttpBase: () => 'http://127.0.0.1:47800',
}))
vi.mock('@/lib/daemon-cli', () => ({ presenceConfirm: (...a: unknown[]) => h.presenceConfirm(...a) }))

import { settingsUpdate } from '@/lib/daemon-settings'

const ask = { code: 'vault_confirm_required', hint: 'needs you present', action: 'agent-access-on', secretId: 'server:dnsManageEnabled' }

function res(status: number, body: unknown): Response {
  return { ok: status < 300, status, text: async () => JSON.stringify(body), json: async () => body } as unknown as Response
}

describe('settingsUpdate: a server-wide master takes the person present', () => {
  beforeEach(() => h.presenceConfirm.mockReset())

  it('sends the same write once more with the confirm', async () => {
    const fetchMock = vi.fn().mockResolvedValueOnce(res(403, { ok: false, error: ask })).mockResolvedValueOnce(res(200, { dnsManageEnabled: true }))
    vi.stubGlobal('fetch', fetchMock)
    h.presenceConfirm.mockResolvedValue('tok_7')
    expect(await settingsUpdate({ dnsManageEnabled: true })).toEqual({ dnsManageEnabled: true })
    expect(h.presenceConfirm.mock.calls[0][1]).toEqual({ action: 'agent-access-on', secretId: 'server:dnsManageEnabled' })
    expect(fetchMock).toHaveBeenCalledTimes(2)
    expect(JSON.parse((fetchMock.mock.calls[1][1] as RequestInit).body as string)).toEqual({ dnsManageEnabled: true, confirmToken: 'tok_7' })
  })

  it('cancelled: nothing more is sent and the refusal stands', async () => {
    const fetchMock = vi.fn(async () => res(403, { ok: false, error: ask }))
    vi.stubGlobal('fetch', fetchMock)
    h.presenceConfirm.mockResolvedValue(null)
    await expect(settingsUpdate({ dnsManageEnabled: true })).rejects.toThrow(/settings_update 403/)
    expect(fetchMock).toHaveBeenCalledTimes(1)
  })

  it('any other refusal is not retried', async () => {
    const fetchMock = vi.fn(async () => res(403, { ok: false, error: { code: 'forbidden', hint: 'Owner or Admin' } }))
    vi.stubGlobal('fetch', fetchMock)
    await expect(settingsUpdate({ dnsManageEnabled: true })).rejects.toThrow(/settings_update 403/)
    expect(h.presenceConfirm).not.toHaveBeenCalled()
  })
})
