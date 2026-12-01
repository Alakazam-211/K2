// Sign in, then back to a private site (0.46.20): the query carries a site's
// name only, and the web client follows only that site's one-time link.
import { describe, expect, it, vi } from 'vitest'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { APP_ZONE, ZONE } from '@/lib/hosts'
import type { ServerScope } from '@/kessel/server-scope'
import { isSiteOpenLink, openParamOf, openPrivateSite, siteHostsFor, takeOpenParam, withoutOpenParam } from './open-site-after-sign-in'

vi.mock('@/lib/daemon-cli', () => ({ daemonCliPost: vi.fn() }))

const EDGE = `rosson.${APP_ZONE}`
const BOX = `rosson.${ZONE}`

function scopeAt(host: string): ServerScope {
  return { httpBase: async () => `https://${host}` } as unknown as ServerScope
}

describe('the open= parameter', () => {
  it('takes the first open= only when it is a label as it stands', () => {
    expect(openParamOf('?open=docs')).toBe('docs')
    expect(openParamOf('?x=1&open=my-site-2')).toBe('my-site-2')
    expect(openParamOf('?open=docs&open=evil')).toBe('docs')
    for (const junk of [
      '?open=//evil.example',
      '?open=%2F%2Fevil.example',
      '?open=%2F',
      '?open=https://evil.example/',
      '?open=d%6Fcs',
      '?open=Docs',
      '?open=a.b',
      '?open=',
      '?open',
      '?opener=docs',
      '?open=%2F%2Fevil&open=docs',
      `?open=${'a'.repeat(64)}`,
      '',
    ]) {
      expect(openParamOf(junk), junk).toBeNull()
    }
  })

  it('is taken out of the address once read, keeping the rest', () => {
    expect(withoutOpenParam('?open=docs')).toBe('')
    expect(withoutOpenParam('?a=1&open=docs&b=2&open=x')).toBe('?a=1&b=2')
    const replaceState = vi.fn()
    const label = takeOpenParam({ search: '?v=3&open=docs', pathname: '/app/1/index.html', hash: '#x' }, { replaceState, state: { s: 1 } })
    expect(label).toBe('docs')
    expect(replaceState).toHaveBeenCalledWith({ s: 1 }, '', '/app/1/index.html?v=3#x')
    const untouched = vi.fn()
    expect(takeOpenParam({ search: '?v=3', pathname: '/', hash: '' }, { replaceState: untouched, state: null })).toBeNull()
    expect(untouched).not.toHaveBeenCalled()
  })
})

describe("the site's one-time link", () => {
  it('is only https on the site’s own host at the gate’s open path', () => {
    expect(siteHostsFor('docs', EDGE)).toEqual([`docs.${EDGE}`, `docs.${BOX}`])
    expect(siteHostsFor('docs', BOX)).toEqual([`docs.${BOX}`])
    expect(isSiteOpenLink(`https://docs.${BOX}/_k2/site/open?code=abc`, 'docs', EDGE)).toBe(true)
    expect(isSiteOpenLink(`https://docs.${BOX}/_k2/site/open?code=abc`, 'docs', BOX)).toBe(true)
    for (const bad of [
      `http://docs.${BOX}/_k2/site/open?code=abc`,
      `https://other.${BOX}/_k2/site/open?code=abc`,
      `https://docs.${BOX}.evil.example/_k2/site/open?code=abc`,
      `https://evil.example/_k2/site/open?code=abc`,
      `https://docs.${BOX}:8443/_k2/site/open?code=abc`,
      `https://u:p@docs.${BOX}/_k2/site/open?code=abc`,
      `https://docs.${BOX}/elsewhere`,
      'javascript:alert(1)',
      '',
    ]) {
      expect(isSiteOpenLink(bad, 'docs', EDGE), bad).toBe(false)
    }
  })
})

describe('openPrivateSite', () => {
  it('asks publish/open by label and returns the site’s link', async () => {
    const post = vi.fn(async () => ({ url: `https://docs.${BOX}/_k2/site/open?code=abc`, oneTime: true }))
    const r = await openPrivateSite(scopeAt(EDGE), 'docs', post as never)
    expect(post).toHaveBeenCalledWith(expect.anything(), 'publish/open', { label: 'docs' })
    expect(r).toEqual({ ok: true, url: `https://docs.${BOX}/_k2/site/open?code=abc` })
  })

  it('never follows an address that isn’t the site’s one-time link', async () => {
    for (const answer of [
      { url: 'https://evil.example/_k2/site/open?code=abc', oneTime: true },
      { url: `https://docs.${BOX}/`, oneTime: false },
      { url: null, oneTime: true },
    ]) {
      const r = await openPrivateSite(scopeAt(EDGE), 'docs', (async () => answer) as never)
      expect(r.ok, JSON.stringify(answer)).toBe(false)
    }
  })

  it('says plainly why not: a Member, a deleted site, a bad name', async () => {
    const member = await openPrivateSite(scopeAt(EDGE), 'docs', (async () => {
      throw new DaemonHttpError('only the owner or an admin can open a private site', 403, 'owner_or_admin')
    }) as never)
    expect(member).toEqual({ ok: false, message: 'Only the owner and Admins can open this private site.' })
    const gone = await openPrivateSite(scopeAt(EDGE), 'docs', (async () => {
      throw new DaemonHttpError('no site', 404, 'label_not_found')
    }) as never)
    expect(gone).toEqual({ ok: false, message: 'There’s no published site named docs on this server.' })
    const post = vi.fn()
    const bad = await openPrivateSite(scopeAt(EDGE), '//evil', post as never)
    expect(bad.ok).toBe(false)
    expect(post).not.toHaveBeenCalled()
  })
})
