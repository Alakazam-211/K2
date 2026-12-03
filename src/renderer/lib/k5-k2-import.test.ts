import { describe, expect, it } from 'vitest'

import { displayGroups, hostsFromImport, parseOrigin, unwrapBound, type ImportedServer } from './k5-k2-import'

const lab: ImportedServer = { hostId: 'a', label: 'lab', origin: 'https://lab.k2.dev:443', serverId: '00ff', signedIn: true, hasPassword: true, username: 'rosson' }
const labLan: ImportedServer = { hostId: 'b', label: 'lab (LAN)', origin: 'http://10.0.0.5:7300', serverId: '00ff', signedIn: true, hasPassword: false }
const studio: ImportedServer = { hostId: 'c', label: '', origin: 'http://[::1]:7300', signedIn: false, hasPassword: false }

describe('K5 imports the server list K2 handed over', () => {
  it('takes each origin exactly as it was bound', () => {
    expect(parseOrigin('https://lab.k2.dev:443')).toEqual({ hostname: 'lab.k2.dev', port: 443, secure: true })
    expect(parseOrigin('http://[::1]:7300')).toEqual({ hostname: '::1', port: 7300, secure: false })
    for (const bad of ['https://lab.k2.dev', 'https://lab.k2.dev:443/x', 'ftp://a:1', 'https://u@a:1', 'https://a:0', 'https://a:70000', '']) {
      expect(parseOrigin(bad), bad).toBeNull()
    }
  })

  it('adds one entry per server, under its own id, never a token in storage', () => {
    const hosts = hostsFromImport([lab, labLan, studio], [])
    expect(hosts.map((h) => [h.id, h.label, h.hostname, h.port, h.secure])).toEqual([
      ['a', 'lab', 'lab.k2.dev', 443, true],
      ['b', 'lab (LAN)', '10.0.0.5', 7300, false],
      ['c', '::1', '::1', 7300, false],
    ])
    expect(hosts.every((h) => h.token === '')).toBe(true)
    expect(hosts[0].username).toBe('rosson')
    expect(hosts[0].remember).toBe(true)
    expect('username' in hosts[1]).toBe(false)
  })

  it('never aliases a k2.dev entry to k5.dev, and keeps entries already saved', () => {
    const hosts = hostsFromImport([lab], [{ id: 'a' }])
    expect(hosts).toEqual([])
    const k5 = hostsFromImport([{ ...lab, hostId: 'z', origin: 'https://lab.k5.dev:443' }], [])
    expect(k5[0].hostname).toBe('lab.k5.dev')
    expect(hostsFromImport([{ ...lab, origin: 'https://evil.example:443/x' }], [])).toEqual([])
  })

  it('joins entries by serverId for display only', () => {
    expect(displayGroups([lab, labLan, studio])).toEqual([['a', 'b'], ['c']])
    // The join changes nothing about the entries themselves.
    const hosts = hostsFromImport([lab, labLan], [])
    expect(hosts.map((h) => h.hostname)).toEqual(['lab.k2.dev', '10.0.0.5'])
  })
})

describe('a sign-in K5 received from K2 is bound to its origin', () => {
  const lab = { hostname: 'lab.k2.dev', port: 443, secure: true }
  it('unwraps only at exactly that origin', () => {
    const bound = 'k5o1\nhttps://lab.k2.dev:443\ntoken-1'
    expect(unwrapBound(bound, lab)).toBe('token-1')
    // An entry edited to another address, scheme or port gets nothing.
    expect(unwrapBound(bound, { ...lab, hostname: 'evil.example' })).toBeNull()
    expect(unwrapBound(bound, { ...lab, port: 8443 })).toBeNull()
    expect(unwrapBound(bound, { ...lab, secure: false })).toBeNull()
    expect(unwrapBound(bound, undefined)).toBeNull()
    expect(unwrapBound('k5o1\nno-newline', lab)).toBeNull()
    // No alias: the k5.dev name of the same label is another origin.
    expect(unwrapBound(bound, { ...lab, hostname: 'lab.k5.dev' })).toBeNull()
    // IPv6 in brackets, as K2 bound it.
    expect(unwrapBound('k5o1\nhttp://[::1]:7300\np', { hostname: '::1', port: 7300, secure: false })).toBe('p')
  })
  it("leaves K5's own sign-ins as they are", () => {
    expect(unwrapBound('plain-token', lab)).toBe('plain-token')
  })
})
