// loginUrlFor — the D1/D2/D4 login URL rule (PRD connect-login-edge-only).
// Only an APEX `https://<label>.<zone>` host under one of our zones (k2.dev,
// k5.dev) moves to that zone's `<label>.app.<zone>` edge, in either of our
// brands; everything else keeps its own origin, byte-for-byte.

import { describe, it, expect, vi, afterEach } from 'vitest'
import { k2DevApexLabel, loginUrlFor, LOGIN_404_K2DEV_MESSAGE, signInZonesFor } from './login-url'
import { BRAND_ID } from './brand'
import { APP_ZONE, BRAND_IS_OURS, ZONE } from './hosts'
import { brandHostsModule } from '@/test-utils/brand-hosts-module'

// The tables below are brand k2's (the committed modules); the per-brand
// rules, run as each brand's own module in every run, are at the end.
describe.runIf(BRAND_ID === 'k2')('loginUrlFor — mapping table', () => {
  const table: Array<[input: string, expected: string, why: string]> = [
    ['https://rosson.k2.dev', 'https://rosson.app.k2.dev/cli/auth/login', 'apex k2.dev → edge'],
    ['https://ROSSON.K2.DEV', 'https://rosson.app.k2.dev/cli/auth/login', 'uppercase host → lowercased edge'],
    ['https://Rosson.k2.dev/', 'https://rosson.app.k2.dev/cli/auth/login', 'trailing slash tolerated'],
    ['https://z3thon.k5.dev', 'https://z3thon.app.k5.dev/cli/auth/login', 'apex k5.dev → its own edge'],
    ['https://Z3THON.K5.DEV/', 'https://z3thon.app.k5.dev/cli/auth/login', 'uppercase k5.dev host → lowercased edge'],
    ['https://a.b.k2.dev', 'https://a.b.k2.dev/cli/auth/login', 'nested label is not a tunnel apex'],
    ['https://a.b.k5.dev', 'https://a.b.k5.dev/cli/auth/login', 'nested k5.dev label is not a tunnel apex'],
    ['https://rosson.app.k2.dev', 'https://rosson.app.k2.dev/cli/auth/login', 'already the edge (hosted web origin)'],
    ['https://rosson.app.k5.dev', 'https://rosson.app.k5.dev/cli/auth/login', 'already the k5.dev edge'],
    ['https://app.k2.dev', 'https://app.k2.dev/cli/auth/login', 'the edge apex itself is reserved'],
    ['https://app.k5.dev', 'https://app.k5.dev/cli/auth/login', 'the k5.dev edge apex itself is reserved'],
    ['https://www.k5.dev', 'https://www.k5.dev/cli/auth/login', 'www is reserved in k5.dev too'],
    ['https://k2.dev', 'https://k2.dev/cli/auth/login', 'bare apex has no label'],
    ['http://192.168.1.50:60710', 'http://192.168.1.50:60710/cli/auth/login', 'LAN ip:port unchanged'],
    ['http://localhost:47800', 'http://localhost:47800/cli/auth/login', 'loopback unchanged'],
    ['http://rosson.k2.dev', 'http://rosson.k2.dev/cli/auth/login', 'plain http never re-routed'],
    ['https://rosson.k2.dev:8443', 'https://rosson.k2.dev:8443/cli/auth/login', 'explicit non-443 port unchanged'],
    ['https://rosson.k5.dev:8443', 'https://rosson.k5.dev:8443/cli/auth/login', 'explicit port on k5.dev unchanged'],
    ['https://k2.example.com', 'https://k2.example.com/cli/auth/login', 'custom domain unchanged'],
    ['https://rosson.k2.dev.evil.com', 'https://rosson.k2.dev.evil.com/cli/auth/login', 'suffix look-alike unchanged'],
    ['https://rosson.k5.dev.evil.com', 'https://rosson.k5.dev.evil.com/cli/auth/login', 'k5.dev suffix look-alike unchanged'],
    ['https://rossonk2.dev', 'https://rossonk2.dev/cli/auth/login', 'missing dot is not k2.dev'],
    ['https://rosson.k2xdev', 'https://rosson.k2xdev/cli/auth/login', 'the zone dot is literal'],
  ]

  for (const [input, expected, why] of table) {
    it(`${why}: ${input}`, () => {
      expect(loginUrlFor(input)).toBe(expected)
    })
  }

  it('never touches the path of a non-edge host (exact suffix)', () => {
    expect(loginUrlFor('http://10.0.0.5:1234').endsWith('/cli/auth/login')).toBe(true)
    expect(loginUrlFor('http://10.0.0.5:1234').startsWith('http://10.0.0.5:1234')).toBe(true)
  })
})

describe.runIf(BRAND_ID === 'k2')('k2DevApexLabel', () => {
  it('returns the lowercase label for an apex hosted host in either zone', () => {
    expect(k2DevApexLabel('https://Rosson.k2.dev')).toBe('rosson')
    expect(k2DevApexLabel('https://my-box-01.k2.dev')).toBe('my-box-01')
    expect(k2DevApexLabel('https://Z3thon.k5.dev')).toBe('z3thon')
  })
  it('returns null for everything else', () => {
    for (const h of [
      'https://a.b.k2.dev',
      'https://app.k2.dev',
      'https://app.k5.dev',
      'http://rosson.k2.dev',
      'http://rosson.k5.dev',
      'https://rosson.k2.dev:8443',
      'https://k2.example.com',
      'http://192.168.1.50:60710',
      'https://rosson_k2.k2.dev',
      'https://rosson.k2.dev/path',
    ]) {
      expect(k2DevApexLabel(h), h).toBeNull()
    }
  })
})

describe.runIf(BRAND_ID === 'k2')('LOGIN_404_K2DEV_MESSAGE', () => {
  it('is the agreed D3 copy', () => {
    expect(LOGIN_404_K2DEV_MESSAGE).toBe(
      "Sign-in through this server's web address failed (404). Make sure both K2 and the server are up to date.",
    )
  })
})

describe('signInZonesFor', () => {
  it('ours: the own zone with the brand file edge first, then every other zone of ours as app.<zone>', () => {
    expect(signInZonesFor(true, 'k5.dev', 'app.k5.dev', ['k2.dev', 'k5.dev'])).toEqual([
      { zone: 'k5.dev', app: 'app.k5.dev' },
      { zone: 'k2.dev', app: 'app.k2.dev' },
    ])
    expect(signInZonesFor(true, 'K2.dev', 'APP.k2.dev', ['k2.dev', 'k5.dev'])).toEqual([
      { zone: 'k2.dev', app: 'app.k2.dev' },
      { zone: 'k5.dev', app: 'app.k5.dev' },
    ])
  })
  it('not ours: no zone signs in through an edge', () => {
    expect(signInZonesFor(false, 'box.desk.example.invalid', 'app.desk.example.invalid', ['k5.dev'])).toEqual([])
  })
})

// The rule as each brand's own build has it: lib/hosts.generated.ts as
// scripts/brand-values.mjs writes it for that brand (brand/<id>/brand.toml),
// in every run, so a brand-k5 regression fails in the default (k2) run too.
type LoginUrl = typeof import('./login-url')

async function asBrand(brandDir: string): Promise<{ m: LoginUrl; hosts: typeof import('./hosts') }> {
  const file = brandHostsModule(brandDir)
  vi.resetModules()
  vi.doMock('./hosts.generated', () => import(/* @vite-ignore */ file))
  const hosts = await import('./hosts')
  const m = await import('./login-url')
  return { m, hosts }
}

afterEach(() => {
  vi.doUnmock('./hosts.generated')
  vi.resetModules()
})

/** Refused in every brand: nested labels, ports, plain http, reserved
 *  labels, look-alikes, paths. */
const ALWAYS_REFUSED = [
  'https://a.b.k2.dev',
  'https://a.b.k5.dev',
  'https://rosson.app.k2.dev',
  'https://rosson.app.k5.dev',
  'https://app.k2.dev',
  'https://app.k5.dev',
  'https://www.k2.dev',
  'https://www.k5.dev',
  'https://k5.dev',
  'http://rosson.k2.dev',
  'http://z3thon.k5.dev',
  'https://rosson.k2.dev:8443',
  'https://z3thon.k5.dev:443',
  'https://z3thon.k5.dev/x',
  'https://rosson.k2.dev.evil.com',
  'https://z3thonk5.dev',
  'https://rosson_x.k5.dev',
  'http://192.168.1.50:60710',
  'https://desk.example.com',
]

describe('loginUrlFor per brand (each brand file’s module)', () => {
  it('brand k5: <label>.k2.dev and <label>.k5.dev each sign in through their own zone’s edge', async () => {
    const { m, hosts } = await asBrand('brand/k5')
    // The module under test is brand k5's, whatever this run's brand is.
    expect(hosts.ZONE).toBe('k5.dev')
    expect(hosts.APP_ZONE).toBe('app.k5.dev')
    expect(hosts.BRAND_IS_OURS).toBe(true)
    // The 12-09 bug: a K5 app signing in to a K2 0.46.20 box at rosson.k2.dev.
    expect(m.loginUrlFor('https://rosson.k2.dev')).toBe('https://rosson.app.k2.dev/cli/auth/login')
    expect(m.k2DevApexLabel('https://rosson.k2.dev')).toBe('rosson')
    expect(m.loginUrlFor('https://z3thon.k5.dev')).toBe('https://z3thon.app.k5.dev/cli/auth/login')
    expect(m.loginUrlFor('https://ROSSON.K2.DEV/')).toBe('https://rosson.app.k2.dev/cli/auth/login')
    expect(m.loginUrlFor('https://Z3thon.K5.dev')).toBe('https://z3thon.app.k5.dev/cli/auth/login')
    for (const h of ALWAYS_REFUSED) {
      expect(m.k2DevApexLabel(h), h).toBeNull()
      expect(m.loginUrlFor(h), h).toBe(`${h.replace(/\/+$/, '')}/cli/auth/login`)
    }
  })

  it('brand k2: both zones map the same way', async () => {
    const { m, hosts } = await asBrand('brand/k2')
    expect(hosts.ZONE).toBe('k2.dev')
    expect(m.loginUrlFor('https://rosson.k2.dev')).toBe('https://rosson.app.k2.dev/cli/auth/login')
    expect(m.loginUrlFor('https://z3thon.k5.dev')).toBe('https://z3thon.app.k5.dev/cli/auth/login')
    expect(m.loginUrlFor('https://Z3THON.k5.DEV')).toBe('https://z3thon.app.k5.dev/cli/auth/login')
    for (const h of ALWAYS_REFUSED) {
      expect(m.k2DevApexLabel(h), h).toBeNull()
      expect(m.loginUrlFor(h), h).toBe(`${h.replace(/\/+$/, '')}/cli/auth/login`)
    }
  })

  it('a brand that is not ours (brand/xy): unchanged, no host is an edge apex', async () => {
    const { m, hosts } = await asBrand('brand/xy')
    expect(hosts.BRAND_IS_OURS).toBe(false)
    expect(m.SIGN_IN_ZONES).toEqual([])
    for (const h of ['https://acme.k2.dev', 'https://acme.k5.dev', `https://acme.${hosts.ZONE}`, ...ALWAYS_REFUSED]) {
      expect(m.k2DevApexLabel(h), h).toBeNull()
      expect(m.loginUrlFor(h), h).toBe(`${h.replace(/\/+$/, '')}/cli/auth/login`)
    }
  })

  it('this run’s own brand module agrees with its brand file', () => {
    // A run under brand k5 (`node scripts/brand-values.mjs renderer --brand
    // brand/k5`) checks the compiled-in module here too.
    if (!BRAND_IS_OURS) {
      expect(loginUrlFor('https://acme.k2.dev')).toBe('https://acme.k2.dev/cli/auth/login')
      return
    }
    expect(loginUrlFor(`https://acme.${ZONE}`)).toBe(`https://acme.${APP_ZONE}/cli/auth/login`)
    expect(loginUrlFor('https://rosson.k2.dev')).toBe('https://rosson.app.k2.dev/cli/auth/login')
    expect(loginUrlFor('https://z3thon.k5.dev')).toBe('https://z3thon.app.k5.dev/cli/auth/login')
  })
})
