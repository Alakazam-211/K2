// Shared fake-gateway fixture for sdk/server client test files.

import { mkdtempSync, rmSync, writeFileSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join } from 'node:path'
import { afterEach, beforeEach } from 'vitest'

import { fromEnv, type K2App } from '../src/index.ts'
import { startFake, type Answer, type FakeGateway, type Seen } from './fake-gateway.ts'

export const GUEST = 'k2skn_guestAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA'
export const APP1 = 'k2skn_appPass1111111111111111111111111111111111'
export const APP2 = 'k2skn_appPass2222222222222222222222222222222222'

export const bearer = (s: Seen): string | undefined => s.headers.authorization?.replace(/^Bearer /, '')

export interface ClientFixture {
  dir: string
  gw: FakeGateway
  answer: (s: Seen) => Answer
  client: (env?: Record<string, string>) => K2App
}

export function useClientFixture(): ClientFixture {
  const fx: ClientFixture = {
    dir: '',
    gw: undefined as unknown as FakeGateway,
    answer: () => ({ status: 200, body: { ok: true } }),
    client(env: Record<string, string> = {}): K2App {
      return fromEnv({
        K2_GATEWAY_URL: fx.gw.url,
        K2_PASS_FILE: join(fx.dir, 'pass'),
        K2_APP_ID: 'svc-jobs-1',
        K2_APP_NAME: 'jobs',
        K2_SECRETS_DIR: join(fx.dir, 'secrets'),
        ...env,
      })
    },
  }

  beforeEach(async () => {
    fx.dir = mkdtempSync(join(tmpdir(), 'k2-sdk-'))
    writeFileSync(join(fx.dir, 'pass'), `${APP1}\n`)
    fx.answer = () => ({ status: 200, body: { ok: true } })
    fx.gw = await startFake((s) => fx.answer(s))
  })

  afterEach(async () => {
    await fx.gw.stop()
    rmSync(fx.dir, { recursive: true, force: true })
  })

  return fx
}
