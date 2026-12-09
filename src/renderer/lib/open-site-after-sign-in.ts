// Sign in, then back to a private site (0.46.20). A private site's page has
// a "Sign in" button to this server's web client with `?open=<site>`. The
// query carries a site's NAME, never a URL. After the person signs in, the
// web client offers to open that site: one click asks this server for the
// site's one-time link (`publish/open` as this session; the daemon decides
// who may: the owner and Admins) and goes only to that link, on that site's
// own address. Nothing here takes a URL from the query.

import { daemonCliPost } from '@/lib/daemon-cli'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { APP_ZONE, ZONE } from '@/lib/hosts'
import { SIGN_IN_ZONES, type SignInZone } from '@/lib/login-url'
import type { ServerScope } from '@/kessel/server-scope'

/** A site's label as the daemon names one: 1 to 63 of `a-z 0-9 -`. */
const LABEL = /^[a-z0-9-]{1,63}$/

/** The first `open=` in `search` (`?a=b&open=docs`) when it is a label as
 *  it stands: not percent-decoded, so `%2F…` and `d%6Fcs` are dropped, as
 *  the daemon's redirect drops them. A later `open=` is never read. */
export function openParamOf(search: string): string | null {
  const q = search.startsWith('?') ? search.slice(1) : search
  for (const pair of q.split('&')) {
    if (pair.startsWith('open=')) {
      const value = pair.slice('open='.length)
      return LABEL.test(value) ? value : null
    }
  }
  return null
}

/** `search` without any `open` parameter (`''` when nothing is left). */
export function withoutOpenParam(search: string): string {
  const q = search.startsWith('?') ? search.slice(1) : search
  const kept = q.split('&').filter((p) => p !== '' && p !== 'open' && !p.startsWith('open='))
  return kept.length > 0 ? `?${kept.join('&')}` : ''
}

/** Read the site to open from the address bar, once, and take it out of the
 *  address (a reload or Back never asks again). */
export function takeOpenParam(loc: Pick<Location, 'search' | 'pathname' | 'hash'> = window.location, hist: Pick<History, 'replaceState' | 'state'> = window.history): string | null {
  const label = openParamOf(loc.search)
  const rest = withoutOpenParam(loc.search)
  if (rest !== loc.search) {
    hist.replaceState(hist.state, '', `${loc.pathname}${rest}${loc.hash}`)
  }
  return label
}

/** The sign-in edges a web client may be served from, with the zone of the
 *  box behind each: in our brands every zone of ours (a label is one
 *  identity across k2.dev and k5.dev, lib/login-url), else the brand's own. */
const EDGES: readonly SignInZone[] = SIGN_IN_ZONES.length ? SIGN_IN_ZONES : [{ zone: ZONE, app: APP_ZONE }]

/** The hosts a site's one-time link may be on, for a web client talking to
 *  `serverHost`: `<label>.<serverHost>`, and when that is a sign-in edge
 *  (`<sub>.<app zone>`), the box's own `<label>.<sub>.<zone>` in that
 *  edge's zone. */
export function siteHostsFor(label: string, serverHost: string): string[] {
  const host = serverHost.toLowerCase().replace(/\.$/, '')
  const hosts = [`${label}.${host}`]
  for (const e of EDGES) {
    const edge = `.${e.app}`
    if (!host.endsWith(edge)) continue
    const sub = host.slice(0, -edge.length)
    if (/^[a-z0-9-]+$/.test(sub)) hosts.push(`${label}.${sub}.${e.zone}`)
    break
  }
  return hosts
}

/** Is `url` this site's one-time link: https, on the site's own host, the
 *  gate's open path, no credentials, no other port. */
export function isSiteOpenLink(url: string, label: string, serverHost: string): boolean {
  let u: URL
  try {
    u = new URL(url)
  } catch {
    return false
  }
  return (
    u.protocol === 'https:' &&
    u.username === '' &&
    u.password === '' &&
    u.port === '' &&
    u.pathname === '/_k2/site/open' &&
    siteHostsFor(label, serverHost).includes(u.hostname.toLowerCase())
  )
}

export type OpenSiteResult = { ok: true; url: string } | { ok: false; message: string }

interface OpenAnswer {
  url?: string | null
  oneTime?: boolean
}

/** Ask this server for `label`'s one-time link as this session, and say
 *  plainly why not when it won't give one. */
export async function openPrivateSite(scope: ServerScope, label: string, post: typeof daemonCliPost = daemonCliPost): Promise<OpenSiteResult> {
  if (!LABEL.test(label)) return { ok: false, message: 'That isn’t a site name.' }
  let answer: OpenAnswer
  try {
    answer = await post<OpenAnswer>(scope, 'publish/open', { label })
  } catch (e) {
    if (e instanceof DaemonHttpError && e.status === 403) {
      return { ok: false, message: 'Only the owner and Admins can open this private site.' }
    }
    if (e instanceof DaemonHttpError && e.status === 404) {
      return { ok: false, message: `There’s no published site named ${label} on this server.` }
    }
    return { ok: false, message: `Couldn’t open ${label}: ${e instanceof Error ? e.message : String(e)}` }
  }
  const url = typeof answer.url === 'string' ? answer.url : ''
  const serverHost = new URL(await scope.httpBase()).hostname
  if (answer.oneTime === true && isSiteOpenLink(url, label, serverHost)) return { ok: true, url }
  // A public site (no one-time link) or an address that isn't the site's own
  // link: never followed from here.
  return { ok: false, message: `Couldn’t open ${label} from here. Open it from Published → Open.` }
}
