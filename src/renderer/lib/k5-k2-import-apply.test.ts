import { describe, expect, it } from 'vitest'

import { applyK2Import, importedHosts, type ImportRecordReply } from './k5-k2-import-apply'
import type { ConnectHost } from '../stores/connect-host'

const lab = { hostId: 'a', label: 'Lab', origin: 'https://lab.k2.dev:443', serverId: 's1', signedIn: true, hasPassword: false }
const studio = { hostId: 'b', label: 'Studio', origin: 'http://10.0.0.5:7071', signedIn: false, hasPassword: true }

function book(initial: Pick<ConnectHost, 'id'>[] = []) {
  const hosts = [...initial] as ConnectHost[]
  return {
    hosts: () => hosts,
    add: (h: ConnectHost) => {
      hosts.push(h)
      return true
    },
    all: hosts,
  }
}

describe('K5 adds the servers that came over from K2', () => {
  it('adds a received or stored record once per server, at its bound origin', async () => {
    for (const result of ['received', 'stored']) {
      const b = book()
      const rec: ImportRecordReply = { result, servers: { list: [lab, studio] } }
      expect(await applyK2Import({ ...b, read: async () => rec, brand: 'k5' })).toBe(2)
      expect(b.all.map((h) => [h.id, h.hostname, h.port, h.secure])).toEqual([
        ['a', 'lab.k2.dev', 443, true],
        ['b', '10.0.0.5', 7071, false],
      ])
      expect(b.all.every((h) => h.token === '')).toBe(true)
      // At the next start nothing is added twice.
      expect(await applyK2Import({ ...b, read: async () => rec, brand: 'k5' })).toBe(0)
    }
  })

  it('says plainly when K2\'s old copies could not be removed (Rosson 12-05), once per start', async () => {
    const notes: string[] = []
    const notify = (m: string) => notes.push(m)
    const notice = 'K2’s old copies of your sign-ins and vault key are still on this Mac. K5 couldn’t confirm that everything arrived, so nothing was removed.'
    const b = book()
    await applyK2Import({ ...b, read: async () => ({ result: 'stored', servers: { list: [] }, copiesNotice: notice }), brand: 'k5', notify })
    expect(notes).toEqual([notice])
    await applyK2Import({ ...b, read: async () => ({ result: 'stored', servers: { list: [] } }), brand: 'k5', notify })
    expect(notes).toEqual([notice])
    await applyK2Import({ ...b, read: async () => ({ result: 'stored', copiesNotice: notice }), brand: 'k2', notify })
    expect(notes).toEqual([notice])
  })

  it('adds nothing for a failed record, no record, or another brand', async () => {
    expect(importedHosts({ result: 'failed', servers: { list: [lab] } }, [])).toEqual([])
    expect(importedHosts({ none: { k2Home: true, switchRan: false } }, [])).toEqual([])
    expect(importedHosts(null, [])).toEqual([])
    let read = 0
    const b = book()
    expect(
      await applyK2Import({
        ...b,
        read: async () => {
          read++
          return { result: 'stored', servers: { list: [lab] } }
        },
        brand: 'k2',
      }),
    ).toBe(0)
    expect(read).toBe(0)
  })

  it('leaves an entry already saved under the same id', () => {
    expect(importedHosts({ result: 'stored', servers: { list: [lab, studio] } }, [{ id: 'a' }]).map((h) => h.id)).toEqual(['b'])
  })
})
