import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { describe, expect, it } from 'vitest'

function shippedCsp(): string {
  const path = resolve(__dirname, '../../../src-tauri/tauri.conf.json')
  const conf = JSON.parse(readFileSync(path, 'utf8')) as {
    app?: { security?: { csp?: string } }
  }
  const csp = conf.app?.security?.csp
  if (typeof csp !== 'string' || !csp.trim()) {
    throw new Error(`shipped CSP missing in ${path}`)
  }
  return csp
}

function connectSrc(csp: string): string[] {
  const dir = csp
    .split(';')
    .map((s) => s.trim())
    .find((s) => s.startsWith('connect-src '))
  if (!dir) throw new Error(`no connect-src in CSP: ${csp}`)
  return dir.slice('connect-src '.length).split(/\s+/).filter(Boolean)
}

/** WebView-shaped connect-src match for an http(s)/ws(s) URL. */
function connectSrcAllows(sources: string[], url: string): boolean {
  const u = new URL(url)
  const scheme = u.protocol.replace(/:$/, '')
  const host = u.hostname
  const port = u.port || (scheme === 'https' || scheme === 'wss' ? '443' : '80')
  for (const src of sources) {
    if (src === "'self'" || src === '*') return true
    if (src === scheme || src === `${scheme}:`) return true
    let rest = src
    const schemeSep = rest.indexOf('://')
    if (schemeSep === -1) continue
    const srcScheme = rest.slice(0, schemeSep)
    if (srcScheme !== scheme) continue
    rest = rest.slice(schemeSep + 3)
    let srcHost = rest
    let srcPort: string | null = null
    const portSep = rest.lastIndexOf(':')
    if (portSep !== -1 && !rest.slice(portSep + 1).includes(']')) {
      srcHost = rest.slice(0, portSep)
      srcPort = rest.slice(portSep + 1)
    }
    const hostOk =
      srcHost === '*' ||
      srcHost === host ||
      (srcHost.startsWith('*.') && (host === srcHost.slice(2) || host.endsWith(srcHost.slice(1))))
    const portOk = srcPort === null || srcPort === '*' || srcPort === port
    if (hostOk && portOk) return true
  }
  return false
}

describe('shipped Tauri connect-src', () => {
  it('is a valid CSP string that allows LAN HTTP/WS', () => {
    const csp = shippedCsp()
    expect(csp.includes(';')).toBe(true)
    const sources = connectSrc(csp)
    expect(sources.includes('http://*:*')).toBe(true)
    expect(sources.includes('ws://*:*')).toBe(true)
    expect(sources.some((s) => s.includes('127.0.0.1'))).toBe(true)
    expect(sources.some((s) => s.includes('github.com'))).toBe(true)
    expect(sources.some((s) => s.includes('supabase.co'))).toBe(true)
    expect(sources.includes('https://*.k2.dev')).toBe(true)
    expect(sources.includes('wss://*.k2.dev')).toBe(true)
    expect(connectSrcAllows(sources, 'http://192.168.1.50:60710')).toBe(true)
    expect(connectSrcAllows(sources, 'ws://192.168.1.50:60710')).toBe(true)
  })

  it('allows the k5 twins of the control endpoints beside the k2 hosts', () => {
    // 'self' allows everything in this matcher: leave it out here.
    const sources = connectSrc(shippedCsp()).filter((s) => s !== "'self'")
    expect(sources.includes('https://*.k5.dev')).toBe(true)
    expect(sources.includes('wss://*.k5.dev')).toBe(true)
    expect(sources.indexOf('https://*.k5.dev')).toBeGreaterThan(sources.indexOf('https://*.k2.dev'))
    for (const url of [
      'https://connect.k2.dev/compute/enroll-ticket',
      'https://connect.k5.dev/compute/enroll-ticket',
      'https://push.k5.dev/push/dispatch',
      'wss://acme.k5.dev/ws',
    ]) {
      expect(connectSrcAllows(sources, url)).toBe(true)
    }
    expect(connectSrcAllows(sources, 'https://notk5.dev/')).toBe(false)
    expect(connectSrcAllows(sources, 'https://k5.dev.example.com/')).toBe(false)
  })

  // 0.46.19 (connect-db-guard-v1): the account database's new hosts.
  it('allows the account database hosts the daemon may be served', () => {
    const sources = connectSrc(shippedCsp())
    expect(sources.includes('https://db.k2.dev')).toBe(true)
    expect(sources.includes('https://db.k5.dev')).toBe(true)
    expect(connectSrcAllows(sources, 'https://db.k2.dev/auth/v1/token?grant_type=password')).toBe(true)
    expect(connectSrcAllows(sources, 'https://db.k5.dev/auth/v1/token?grant_type=password')).toBe(true)
    expect(connectSrcAllows(sources, 'https://ttgcalfrzzgkxnfepkiu.supabase.co/auth/v1/health')).toBe(true)
  })
})

// 0.46.20 (Thread media): a video or a sound from a Thread streams from the
// daemon's transfer door (Range), so media-src names the same daemon
// origins connect-src does, and nothing that runs code.
describe('shipped Tauri media-src', () => {
  function mediaSrc(csp: string): string[] {
    const dir = csp
      .split(';')
      .map((s) => s.trim())
      .find((s) => s.startsWith('media-src '))
    if (!dir) throw new Error(`no media-src in CSP: ${csp}`)
    return dir.slice('media-src '.length).split(/\s+/).filter(Boolean)
  }

  it('lets a player stream the transfer door on the local daemon and over Connect, nowhere else', () => {
    const sources = mediaSrc(shippedCsp()).filter((s) => s !== "'self'")
    for (const url of [
      'http://127.0.0.1:47291/_k2/transfers/downloads/abc?token=k2dn_x',
      'http://localhost:47291/_k2/transfers/downloads/abc?token=k2dn_x',
      'https://rosson.k2.dev/_k2/transfers/downloads/abc?token=k2dn_x',
      'https://acme.k5.dev/_k2/transfers/downloads/abc?token=k2dn_x',
    ]) {
      expect(connectSrcAllows(sources, url), url).toBe(true)
    }
    // No wildcard host: a plain-HTTP LAN server's video opens in a tab.
    expect(sources).not.toContain('*')
    expect(sources).not.toContain('http://*:*')
    expect(connectSrcAllows(sources, 'http://192.168.1.20:47291/_k2/transfers/downloads/abc')).toBe(false)
    expect(connectSrcAllows(sources, 'https://evil.example.com/a.mp4')).toBe(false)
    // Blob and data URLs still play (the file tab's media viewer).
    expect(sources).toEqual(expect.arrayContaining(['blob:', 'data:', 'asset:']))
    // Every daemon origin a player may use is one the app already talks to.
    const connect = connectSrc(shippedCsp())
    for (const s of sources.filter((x) => x.includes('://'))) expect(connect, s).toContain(s)
  })
})
