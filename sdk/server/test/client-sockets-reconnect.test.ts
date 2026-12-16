// The server SDK socket reconnect backoff tests against a fake gateway:
// transient outages, network drops, and 429/5xx busy checks.

import { join } from 'node:path'
import { describe, expect, it } from 'vitest'

import { fromEnv, type K2Error } from '../src/index.ts'
import { MAX_REFUSED } from '../src/socket.ts'
import { GUEST, useClientFixture } from './client-fixture.ts'
import { until } from './fake-gateway.ts'

const fx = useClientFixture()

describe('sockets (reconnect backoff)', () => {
  it('a restart or a network drop keeps retrying with no failed, and comes back', async () => {
    let down = true
    const realFetch = globalThis.fetch
    const fetchImpl: typeof fetch = async (u, init) => {
      if (down) throw new TypeError('fetch failed')
      return realFetch(u, init)
    }
    const k2 = fromEnv(
      { K2_GATEWAY_URL: fx.gw.url, K2_PASS_FILE: join(fx.dir, 'pass'), K2_APP_ID: 'svc-jobs-1', K2_APP_NAME: 'jobs', K2_SECRETS_DIR: join(fx.dir, 'secrets') },
      { fetch: fetchImpl },
    )
    const errors: K2Error[] = []
    let dials = 0
    const off = k2.asGuest(GUEST).activity.events({ workspace: 'ops' }, () => {}, (e) => errors.push(e))
    await until('the socket', () => fx.gw.sockets.length === 1)
    fx.gw.onUpgrade = () => {
      dials += 1
      return down ? 503 : null
    }
    fx.gw.sockets[0]!.close(1012)
    await until('four failed dials', () => dials >= 4, 15000)
    expect(errors.map((e) => e.code)).toEqual(['resync'])
    down = false
    await until('the socket again', () => fx.gw.sockets.length === 2, 15000)
    expect(errors.map((e) => e.code)).toEqual(['resync'])
    off()
  }, 40000)

  it('K2 busy (429 or 5xx on the check) is no answer: it keeps retrying', async () => {
    const k2 = fx.client()
    const errors: K2Error[] = []
    let dials = 0
    const off = k2.asGuest(GUEST).activity.events({ workspace: 'ops' }, () => {}, (e) => errors.push(e))
    await until('the socket', () => fx.gw.sockets.length === 1)
    fx.gw.onUpgrade = () => {
      dials += 1
      return 503
    }
    fx.answer = () => ({ status: dials % 2 ? 429 : 503, body: 'busy' })
    fx.gw.sockets[0]!.close(1000)
    await until('more dials than the refusal limit', () => dials > MAX_REFUSED, 60000)
    expect(errors.map((e) => e.code)).toEqual(['resync'])
    off()
  }, 70000)
})
