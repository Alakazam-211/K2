// The person's list of projects added to Home (H2): what a stored copy
// reads as, and which addresses are ever kept.

import { describe, it, expect } from 'vitest'
import { parseAddedProjectAddress, projectServerFits, readHomeProjectsDoc } from './home-projects'

describe('added project addresses', () => {
  it('keep a server id or a host key; drop a URL, a login, a path or a query', () => {
    for (const host of ['local', 'studio.k2.dev', '10.0.0.2:38471', 'box.lan:80', '[fe80::1]:8080', '0123456789abcdef']) {
      expect(projectServerFits(host), host).toBe(true)
      expect(parseAddedProjectAddress(`g1::${host}`), host).toEqual({ groupId: 'g1', hostKey: host })
    }
    for (const host of ['https://user:tok@host/?t=x', 'a@b', 'host/path', 'host?t=x', 'host#x', 'host name', '']) {
      expect(projectServerFits(host), host).toBe(false)
      expect(parseAddedProjectAddress(`g1::${host}`), host).toBeNull()
    }
  })

  it('the group half is a group id (a UUID or letters, digits, - and _), never a path or a query', () => {
    expect(parseAddedProjectAddress('3f2a8c1e-0b7d-4c55-9a51-2f0d6c9e1a77::studio.k2.dev')?.groupId).toBe(
      '3f2a8c1e-0b7d-4c55-9a51-2f0d6c9e1a77',
    )
    for (const g of ['../x', 'g 1', 'g?x=1', 'g/1', 'g&b', 'x'.repeat(129)]) {
      expect(parseAddedProjectAddress(`${g}::studio.k2.dev`), g).toBeNull()
    }
  })
})

describe('the stored list', () => {
  it('no stored list is fine and empty', () => {
    expect(readHomeProjectsDoc(null)).toEqual({ ok: true, projects: [] })
  })

  it('a list it can read is ok; a bad address in it is dropped', () => {
    const raw = JSON.stringify({
      version: 1,
      projects: [
        { address: 'g1::studio.k2.dev', label: 'Launch' },
        { address: 'g2::https://user:tok@host/?t=x', label: 'Bad' },
      ],
    })
    expect(readHomeProjectsDoc(raw)).toEqual({ ok: true, projects: [{ address: 'g1::studio.k2.dev', label: 'Launch' }] })
  })

  it('a list that is there but unreadable (bad JSON, another version) is not ok', () => {
    expect(readHomeProjectsDoc('{nope')).toEqual({ ok: false, projects: [] })
    expect(readHomeProjectsDoc(JSON.stringify({ version: 2, projects: [] }))).toEqual({ ok: false, projects: [] })
    expect(readHomeProjectsDoc(JSON.stringify({ version: 1 }))).toEqual({ ok: false, projects: [] })
  })
})
