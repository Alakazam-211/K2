// loginUrlFor — the D1/D2/D4 login URL rule (PRD connect-login-edge-only).
// Only an APEX `https://<label>.k2.dev` host moves to its `.app.k2.dev`
// edge; everything else keeps its own origin, byte-for-byte.

import { describe, it, expect } from 'vitest'
import { k2DevApexLabel, loginUrlFor, LOGIN_404_K2DEV_MESSAGE } from './login-url'
import { BRAND_ID } from './brand'
import { APP_ZONE, BRAND_IS_OURS, ZONE } from './hosts'

// The tables below are brand k2's (the committed modules); the per-brand
// rules are at the end.
describe.runIf(BRAND_ID === 'k2')('loginUrlFor — mapping table', () => {
  const table: Array<[input: string, expected: string, why: string]> = [
    ['https://rosson.k2.dev', 'https://rosson.app.k2.dev/cli/auth/login', 'apex k2.dev → edge'],
    ['https://ROSSON.K2.DEV', 'https://rosson.app.k2.dev/cli/auth/login', 'uppercase host → lowercased edge'],
    ['https://Rosson.k2.dev/', 'https://rosson.app.k2.dev/cli/auth/login', 'trailing slash tolerated'],
    ['https://a.b.k2.dev', 'https://a.b.k2.dev/cli/auth/login', 'nested label is not a tunnel apex'],
    ['https://rosson.app.k2.dev', 'https://rosson.app.k2.dev/cli/auth/login', 'already the edge (hosted web origin)'],
    ['https://app.k2.dev', 'https://app.k2.dev/cli/auth/login', 'the edge apex itself is reserved'],
    ['https://k2.dev', 'https://k2.dev/cli/auth/login', 'bare apex has no label'],
    ['http://192.168.1.50:60710', 'http://192.168.1.50:60710/cli/auth/login', 'LAN ip:port unchanged'],
    ['http://localhost:47800', 'http://localhost:47800/cli/auth/login', 'loopback unchanged'],
    ['http://rosson.k2.dev', 'http://rosson.k2.dev/cli/auth/login', 'plain http never re-routed'],
    ['https://rosson.k2.dev:8443', 'https://rosson.k2.dev:8443/cli/auth/login', 'explicit non-443 port unchanged'],
    ['https://k2.example.com', 'https://k2.example.com/cli/auth/login', 'custom domain unchanged'],
    ['https://rosson.k2.dev.evil.com', 'https://rosson.k2.dev.evil.com/cli/auth/login', 'suffix look-alike unchanged'],
    ['https://rossonk2.dev', 'https://rossonk2.dev/cli/auth/login', 'missing dot is not k2.dev'],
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
  it('returns the lowercase label for an apex hosted host', () => {
    expect(k2DevApexLabel('https://Rosson.k2.dev')).toBe('rosson')
    expect(k2DevApexLabel('https://my-box-01.k2.dev')).toBe('my-box-01')
  })
  it('returns null for everything else', () => {
    for (const h of [
      'https://a.b.k2.dev',
      'https://app.k2.dev',
      'http://rosson.k2.dev',
      'https://rosson.k2.dev:8443',
      'https://k2.example.com',
      'http://192.168.1.50:60710',
      'https://rosson_k2.k2.dev',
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

// The rule per brand: the zone and the edge are the brand file's
// (lib/hosts.generated.ts).
describe('loginUrlFor per brand', () => {
  it('brand k2: only <label>.k2.dev goes to the edge; k5.dev hosts sign in where they are', () => {
    if (BRAND_ID !== 'k2') return
    expect(loginUrlFor('https://acme.k2.dev')).toBe('https://acme.app.k2.dev/cli/auth/login')
    expect(loginUrlFor('https://acme.k5.dev')).toBe('https://acme.k5.dev/cli/auth/login')
  })

  it('brand k5: a <label>.k5.dev box signs in through its own edge at <label>.app.k5.dev', () => {
    if (BRAND_ID !== 'k5') return
    expect(ZONE).toBe('k5.dev')
    expect(APP_ZONE).toBe('app.k5.dev')
    expect(k2DevApexLabel('https://Acme.K5.dev')).toBe('acme')
    expect(loginUrlFor('https://acme.k5.dev')).toBe('https://acme.app.k5.dev/cli/auth/login')
    expect(loginUrlFor('https://ACME.K5.DEV/')).toBe('https://acme.app.k5.dev/cli/auth/login')
    // A K2 box from a K5 client is not this brand's edge apex.
    expect(loginUrlFor('https://acme.k2.dev')).toBe('https://acme.k2.dev/cli/auth/login')
    for (const h of ['https://a.b.k5.dev', 'https://app.k5.dev', 'http://acme.k5.dev', 'https://acme.k5.dev:8443', 'https://acmek5.dev']) {
      expect(k2DevApexLabel(h), h).toBeNull()
      expect(loginUrlFor(h), h).toBe(`${h}/cli/auth/login`)
    }
  })

  it('a brand that is not ours: no host is an edge apex; sign-in stays on the box own host', () => {
    if (BRAND_IS_OURS) return
    for (const h of ['https://acme.k2.dev', `https://acme.${ZONE}`, 'https://acme.k5.dev']) {
      expect(k2DevApexLabel(h), h).toBeNull()
      expect(loginUrlFor(h), h).toBe(`${h}/cli/auth/login`)
    }
  })
})
