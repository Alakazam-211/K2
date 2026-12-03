// Cross-brand sign-in (0.46.20): the client's checks on a server's
// advertised sign-in edge. Example zones only (partner.example).

import { describe, it, expect, vi } from 'vitest'
import {
  CROSS_BRAND_BAD_EDGE_MESSAGE,
  CROSS_BRAND_NOT_ENABLED_MESSAGE,
  SERVED_ZONES,
  PRODUCT_NAME_MAX,
  cleanProductName,
  fetchSignInAdvert,
  parseServedZones,
  planCrossBrandLogin,
  readSignInAdvert,
  resolveCrossBrandLogin,
  servedHostParts,
  servedZonesFor,
  signingInLine,
  type SignInAdvert,
} from './cross-brand-signin'

import { BRAND_IS_OURS, OUR_ZONES, ZONE } from '@/lib/hosts'

const ZONES = ['partner.example', 'box.other.example'] as const
const advert = (edge: string): SignInAdvert => ({ edge, brand: 'xy', productName: 'Globex Desk' })

function res(status: number, body: unknown): Response {
  return { ok: status >= 200 && status < 300, status, json: async () => body } as unknown as Response
}

describe('the built-in zone list', () => {
  it('reads zones joined by commas or spaces, lowercased, once each', () => {
    expect(parseServedZones(' Partner.Example, box.other.example  partner.example.\n')).toEqual([
      'partner.example',
      'box.other.example',
    ])
    expect(parseServedZones(undefined)).toEqual([])
    expect(parseServedZones('')).toEqual([])
  })

  it('refuses anything that is not a plain zone, loudly', () => {
    for (const bad of ['example', '*.partner.example', 'https://partner.example', 'a..example', 'part_ner.example', '-a.example']) {
      expect(() => parseServedZones(bad), bad).toThrow(/is not a zone/)
    }
  })

  it('in our build it is the private list only: empty without it (our servers keep today\u2019s path)', () => {
    // A release build sets VITE_K2_SERVED_ZONES (release.sh refuses without it),
    // so the list is that private list, minus our own zones; a build without it
    // (CI, dev) gets none.
    const privateList = import.meta.env.VITE_K2_SERVED_ZONES
    const want = [...new Set(parseServedZones(privateList))].filter((z) => z !== ZONE.toLowerCase() && !OUR_ZONES.includes(z))
    if (BRAND_IS_OURS) expect(SERVED_ZONES).toEqual(want)
    if (BRAND_IS_OURS && !privateList) expect(SERVED_ZONES).toEqual([])
  })

  it('is our zones in another brand\u2019s build, plus the private list, never the build\u2019s own zone', () => {
    const ours = ['k2.dev', 'k5.dev']
    expect(servedZonesFor(true, 'k2.dev', ours, 'partner.example, k5.dev, k2.dev')).toEqual(['partner.example'])
    expect(servedZonesFor(false, 'partner.example', ours, 'partner.example other.example')).toEqual(['k2.dev', 'k5.dev', 'other.example'])
    expect(servedZonesFor(false, 'partner.example', ours, undefined)).toEqual(['k2.dev', 'k5.dev'])
    expect(() => servedZonesFor(true, 'k2.dev', ours, 'not a zone')).toThrow(/is not a zone/)
  })
})

describe('servedHostParts — whole labels only', () => {
  it('takes exactly one label under a listed zone', () => {
    expect(servedHostParts('https://acme.partner.example', ZONES)).toEqual({ label: 'acme', zone: 'partner.example' })
    expect(servedHostParts('https://ACME.Partner.Example/', ZONES)).toEqual({ label: 'acme', zone: 'partner.example' })
    expect(servedHostParts('https://acme.box.other.example', ZONES)).toEqual({ label: 'acme', zone: 'box.other.example' })
  })

  it('never matches a look-alike, a nested name, another scheme, a port or a path', () => {
    for (const bad of [
      'https://acme.xpartner.example',
      'https://acme.partner.example.evil.example',
      'https://a.b.partner.example',
      'https://partner.example',
      'https://app.partner.example',
      'https://www.partner.example',
      'http://acme.partner.example',
      'https://acme.partner.example:8443',
      'https://acme.partner.example/x',
      'https://user@acme.partner.example',
      'https://acme.other.example',
      'https://ac_me.partner.example',
    ]) {
      expect(servedHostParts(bad, ZONES), bad).toBeNull()
    }
  })
})

describe('planCrossBrandLogin', () => {
  it('a host outside the list keeps today’s path, advert or not', () => {
    expect(planCrossBrandLogin('http://192.168.1.50:60710', advert('x.app.partner.example'), ZONES)).toEqual({ kind: 'not-served' })
    expect(planCrossBrandLogin('https://k.custom.example', null, ZONES)).toEqual({ kind: 'not-served' })
  })

  it('no advert: nothing is sent, and the message says the owner can turn it on', () => {
    expect(planCrossBrandLogin('https://acme.partner.example', null, ZONES)).toEqual({
      kind: 'refused',
      reason: CROSS_BRAND_NOT_ENABLED_MESSAGE,
    })
  })

  it('the advertised edge is used only when it is <label>.app.<zone> of the very server reached', () => {
    expect(planCrossBrandLogin('https://acme.partner.example', advert('Acme.App.Partner.Example'), ZONES)).toEqual({
      kind: 'edge',
      url: 'https://acme.app.partner.example/cli/auth/login',
      brand: 'xy',
      productName: 'Globex Desk',
    })
    for (const edge of [
      'other.app.partner.example', // another server's sign-in
      'acme.app.box.other.example', // another zone
      'acme.app.partner.example.evil.example',
      'acme.appx.partner.example',
      'acme.partner.example', // the box itself
      'https://acme.app.partner.example', // a URL, not a host
      'acme.app.partner.example:444',
      'acme.app.partner.example/cli/auth/login',
      'evil.example',
      '',
    ]) {
      expect(planCrossBrandLogin('https://acme.partner.example', advert(edge), ZONES), edge).toEqual({
        kind: 'refused',
        reason: CROSS_BRAND_BAD_EDGE_MESSAGE,
      })
    }
  })
})

describe('reading /boot-status', () => {
  it('reads signIn only when every field is a string', () => {
    expect(readSignInAdvert({ signIn: { edge: 'a.app.partner.example', brand: 'xy', productName: 'Globex Desk' } })).toEqual(
      advert('a.app.partner.example'),
    )
    for (const body of [null, 'x', {}, { signIn: null }, { signIn: { edge: 1, brand: 'xy', productName: 'P' } }, { signIn: { edge: 'e', brand: 'xy' } }]) {
      expect(readSignInAdvert(body)).toBeNull()
    }
  })

  it('carries no token, cookie or account to the other brand’s server', async () => {
    const fetchImpl = vi.fn(async () => res(200, { phase: 'ready' }))
    await expect(fetchSignInAdvert('https://acme.partner.example/', 1000, fetchImpl as unknown as typeof fetch)).resolves.toBeNull()
    expect(fetchImpl).toHaveBeenCalledTimes(1)
    const [url, init] = fetchImpl.mock.calls[0] as unknown as [string, RequestInit]
    expect(url).toBe('https://acme.partner.example/boot-status')
    expect(url).not.toMatch(/token=/)
    expect(init.credentials).toBe('omit')
    expect(init.redirect).toBe('error')
    expect(init.headers).toBeUndefined()
    expect(init.method).toBe('GET')
  })

  it('reads nothing at all for a host outside the list', async () => {
    const fetchImpl = vi.fn()
    await expect(resolveCrossBrandLogin('https://rpm.custom.example', { fetchImpl: fetchImpl as unknown as typeof fetch, zones: ZONES })).resolves.toEqual({
      kind: 'not-served',
    })
    expect(fetchImpl).not.toHaveBeenCalled()
  })

  it('a server that can’t be read is unreachable, not a sign-in through anything', async () => {
    const down = vi.fn(async () => {
      throw new TypeError('offline')
    })
    await expect(resolveCrossBrandLogin('https://acme.partner.example', { fetchImpl: down as unknown as typeof fetch, zones: ZONES })).resolves.toEqual({
      kind: 'unreachable',
    })
    const err = vi.fn(async () => res(503, {}))
    await expect(resolveCrossBrandLogin('https://acme.partner.example', { fetchImpl: err as unknown as typeof fetch, zones: ZONES })).resolves.toEqual({
      kind: 'unreachable',
    })
  })
})

describe('the sign-in screen line', () => {
  it('names the server and its brand', () => {
    expect(signingInLine('acme.partner.example', 'Globex Desk')).toBe('Signing in to acme.partner.example (Globex Desk)')
  })

  it('shows a server-supplied name with no direction tricks or control characters, and not too long', () => {
    // RLO would show the rest of the name reversed, as another name.
    expect(cleanProductName('Glo\u202Ebex\u202C Desk')).toBe('Globex Desk')
    expect(cleanProductName('\u2066K\u20692\u200F \u061CApp\u200E')).toBe('K2 App')
    expect(cleanProductName('Glo\u0000bex\u0007\n\tDesk\u009b')).toBe('Globex Desk')
    const long = cleanProductName('A'.repeat(200))
    expect(Array.from(long).length).toBe(PRODUCT_NAME_MAX)
    expect(long.endsWith('\u2026')).toBe(true)
    expect(signingInLine('a.partner.example', 'X\u202EY')).toBe('Signing in to a.partner.example (XY)')
    // Read from /boot-status: cleaned there too; empty falls back to the brand id.
    expect(readSignInAdvert({ signIn: { edge: 'a.app.partner.example', brand: 'xy', productName: '\u202E\u202C' } })?.productName).toBe('xy')
    expect(readSignInAdvert({ signIn: { edge: 'a.app.partner.example', brand: 'xy', productName: 'Good\u202Eevil' } })?.productName).toBe('Goodevil')
  })
})
