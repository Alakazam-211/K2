import { beforeEach, describe, expect, it, vi } from 'vitest'

// Brand k5 (the takeover's brand; K5's first screen and App's import run
// only there) and an address book that hasn't loaded, as on the first
// screen, which runs without ConnectionGate (0.47.3).
const book0 = vi.hoisted(() => {
  const s = {
    resolve: (): void => {},
    loaded: Promise.resolve(),
    hosts: [] as { id: string }[],
    reset(): void {
      s.loaded = new Promise<void>((r) => {
        s.resolve = r
      })
      s.hosts = []
    },
  }
  return s
})
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('./brand', async (orig) => ({ ...(await orig<typeof import('./brand')>()), BRAND_ID: 'k5' }))
vi.mock('../stores/connect-host', () => ({
  connectHostsLoaded: vi.fn(() => book0.loaded),
  useConnectHostStore: {
    getState: () => ({
      hosts: book0.hosts,
      addHost: (h: { id: string }) => {
        book0.hosts.push(h)
        return true
      },
    }),
  },
}))

import { invoke } from '@tauri-apps/api/core'
import { BRAND_ID } from './brand'
import { connectHostsLoaded } from '../stores/connect-host'
import { applyK2Import, importedHosts, startK2Takeover, takeoverStatus, type ImportRecordReply } from './k5-k2-import-apply'
import type { ConnectHost } from '../stores/connect-host'

function invoked(cmd: string): unknown[] {
  return vi.mocked(invoke).mock.calls.filter((c) => c[0] === cmd).map((c) => c[1])
}

/** `p`'s value, or `'still waiting'` when it hasn't settled within `ms`. */
function within<T>(p: Promise<T>, ms = 200): Promise<T | 'still waiting'> {
  return Promise.race([p, new Promise<'still waiting'>((r) => setTimeout(() => r('still waiting'), ms))])
}

beforeEach(() => {
  book0.reset()
  vi.mocked(connectHostsLoaded).mockClear()
  vi.mocked(invoke).mockReset()
})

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

describe('the takeover on the first screen (brand k5, 0.47.3)', () => {
  it('runs as brand k5 here', () => {
    expect(BRAND_ID).toBe('k5')
  })

  it('answers as soon as the takeover answered, with the address book never loaded', async () => {
    for (const outcome of ['done', 'already', 'rolled-back']) {
      vi.mocked(invoke).mockReset()
      vi.mocked(invoke).mockImplementation(async (cmd: string) => {
        if (cmd === 'k5_takeover_start') return { outcome, detail: '' }
        throw new Error(`unexpected invoke ${cmd}`)
      })
      // The first screen never runs ConnectionGate's hydrateFromDisk, so
      // connectHostsLoaded never resolves: nothing may wait on it.
      expect(await within(startK2Takeover())).toEqual({ outcome, detail: '' })
      expect(invoked('k5_takeover_start')).toEqual([{ password: null }])
      expect(invoked('k5_import_record')).toEqual([])
    }
    expect(connectHostsLoaded).not.toHaveBeenCalled()
  })

  it('passes the Linux password once and nothing else', async () => {
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'k5_takeover_start') return { outcome: 'done', detail: '' }
      throw new Error(`unexpected invoke ${cmd}`)
    })
    expect(await within(startK2Takeover('right horse'))).toEqual({ outcome: 'done', detail: '' })
    expect(vi.mocked(invoke).mock.calls).toEqual([['k5_takeover_start', { password: 'right horse' }]])
  })

  it('the next start adds the servers that came over, once the address book loaded (App)', async () => {
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'k5_import_record') return { result: 'stored', servers: { list: [lab, studio] } }
      throw new Error(`unexpected invoke ${cmd}`)
    })
    const pending = applyK2Import()
    // ConnectionGate hasn't loaded the address book yet: nothing read.
    expect(await within(pending, 50)).toBe('still waiting')
    expect(invoked('k5_import_record')).toEqual([])
    book0.resolve()
    expect(await pending).toBe(2)
    expect(book0.hosts.map((h) => h.id)).toEqual(['a', 'b'])
  })

  it('takeoverStatus asks k5_takeover_status and answers its record', async () => {
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'k5_takeover_status') return { finished: true, started: true }
      throw new Error(`unexpected invoke ${cmd}`)
    })
    expect(await takeoverStatus()).toEqual({ finished: true, started: true })
    expect(invoked('k5_takeover_status')).toEqual([undefined])
  })
})
