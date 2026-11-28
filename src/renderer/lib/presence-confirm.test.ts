import { afterEach, describe, expect, it } from 'vitest'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { hasConfirmToken, presenceAskOf, presenceToken, setPresencePasswordPrompt } from '@/lib/presence-confirm'

const ASK = { action: 'agent-access-on', secretId: 'ws1:agents_hire' }

function refusal(details: Record<string, unknown>): DaemonHttpError {
  return new DaemonHttpError('needs a confirm', 403, 'vault_confirm_required', details)
}

describe('presence confirm for loosening a switch', () => {
  afterEach(() => setPresencePasswordPrompt(null))

  it('reads only the agent-access-on ask', () => {
    expect(presenceAskOf(refusal({ code: 'vault_confirm_required', ...ASK }))).toEqual(ASK)
    expect(presenceAskOf(refusal({ action: 'app-handover', secretId: 'a' }))).toBeNull()
    expect(presenceAskOf(refusal({ action: 'agent-access-on' }))).toBeNull()
    expect(presenceAskOf(new DaemonHttpError('x', 403, 'owner_only', ASK))).toBeNull()
    expect(presenceAskOf(new Error('x'))).toBeNull()
  })

  it('confirms with Touch ID when the server offers it, and sends the binding back', async () => {
    const calls: Array<[string, unknown]> = []
    const post = async <T,>(route: string, body: unknown): Promise<T> => {
      calls.push([route, body])
      return (route === 'vault/confirm/start' ? { methods: ['vault-password', 'local-auth'] } : { token: 'tok-1' }) as T
    }
    expect(await presenceToken(post, ASK)).toBe('tok-1')
    expect(calls).toEqual([
      ['vault/confirm/start', ASK],
      ['vault/confirm/finish', { ...ASK, method: 'local-auth' }],
    ])
  })

  it('asks the registered prompt otherwise, and makes no token when cancelled or with no prompt', async () => {
    const post = async <T,>(route: string, body: unknown): Promise<T> =>
      (route === 'vault/confirm/start' ? { methods: ['connect-password'] } : { token: `tok:${JSON.stringify(body)}` }) as T
    expect(await presenceToken(post, ASK)).toBeNull()
    setPresencePasswordPrompt(async () => null)
    expect(await presenceToken(post, ASK)).toBeNull()
    setPresencePasswordPrompt(async ({ methods }) => ({ method: methods[0], password: 'pw' }))
    expect(await presenceToken(post, ASK)).toBe(`tok:${JSON.stringify({ ...ASK, method: 'connect-password', password: 'pw' })}`)
  })

  it('never asks twice for the same write', () => {
    expect(hasConfirmToken({ confirmToken: 't' })).toBe(true)
    expect(hasConfirmToken({ toggle: 'x' })).toBe(false)
    expect(hasConfirmToken(undefined)).toBe(false)
  })
})
