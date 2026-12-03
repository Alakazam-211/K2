// Projects added to Home sync between a person's devices
// (prd-home-cross-server-projects-tickets-v1 H2, T10): `project` items
// through Homes sync, against the fake home server with the daemon's rules.

import { describe, it, expect, beforeEach } from 'vitest'
import { createHomesStore, type KeyValueStorage } from '@/stores/homes'
import type { AddedProject } from '@/stores/home-projects'
import { HomesSyncRunner, type ProjectsSource } from './runner'
import { FakeHomeServer } from './fake-server'
import { parsePullAnswer, parseWireItem, type AddressMap } from './engine'

const SID = 'aaaaaaaaaaaaaaaa'
const B_SID = 'bbbbbbbbbbbbbbbb'

class Mem implements KeyValueStorage {
  map = new Map<string, string>()
  getItem(k: string): string | null {
    return this.map.has(k) ? (this.map.get(k) as string) : null
  }
  setItem(k: string, v: string): void {
    this.map.set(k, v)
  }
}

/** Device-local host keys ↔ server ids: this computer is `local` on the
 *  laptop and `rosita.k2.dev` on the phone; studio is `studio.k2.dev`. */
function map(self: string): AddressMap {
  return {
    toWire: (a) => a.replace(new RegExp(`::${self.replace(/\./g, '\\.')}$`), `::${SID}`).replace(/::studio\.k2\.dev$/, `::${B_SID}`),
    fromWire: (a) => a.replace(new RegExp(`::${SID}$`), `::${self}`).replace(new RegExp(`::${B_SID}$`), '::studio.k2.dev'),
  }
}

class Projects implements ProjectsSource {
  list: AddedProject[] = []
  private fns = new Set<() => void>()
  get(): AddedProject[] {
    return this.list
  }
  applySynced(list: AddedProject[]): void {
    this.list = list
  }
  subscribe(fn: () => void): () => void {
    this.fns.add(fn)
    return () => this.fns.delete(fn)
  }
  edit(list: AddedProject[]): void {
    this.list = list
    for (const f of this.fns) f()
  }
}

let clock = 1_760_000_000_000

function device(server: FakeHomeServer, name: string, self: string): { runner: HomesSyncRunner; projects: Projects } {
  const local = new Mem()
  let n = 0
  const store = createHomesStore({ local, session: new Mem(), newId: () => `${name}-h${++n}` })
  const projects = new Projects()
  const runner = new HomesSyncRunner({
    store,
    projects,
    transport: server.transport(),
    kv: local,
    addresses: map(self),
    noteServerId: () => {},
    now: () => ++clock,
    newDeviceId: () => `dev-${name}`,
    device: { name, platform: 'macos' },
    onStatus: () => {},
    debounceMs: 0,
  })
  return { runner, projects }
}

describe('added projects through Homes sync', () => {
  let server: FakeHomeServer
  beforeEach(() => {
    server = new FakeHomeServer(SID)
    server.kinds = ['home', 'row', 'person', 'channel', 'project']
  })

  it('T10: added on one device shows on the other; removed there, gone here; order follows', async () => {
    const lap = device(server, 'laptop', 'local')
    const phone = device(server, 'phone', 'rosita.k2.dev')
    lap.runner.start()
    phone.runner.start()
    await lap.runner.syncNow()
    await phone.runner.syncNow()

    lap.projects.edit([
      { address: 'g1::studio.k2.dev', label: 'Launch' },
      { address: 'g2::studio.k2.dev', label: 'Ops' },
    ])
    await lap.runner.syncNow()
    expect(server.projectView()).toEqual([`g1::${B_SID}`, `g2::${B_SID}`])
    await phone.runner.syncNow()
    expect(phone.projects.list).toEqual([
      { address: 'g1::studio.k2.dev', label: 'Launch' },
      { address: 'g2::studio.k2.dev', label: 'Ops' },
    ])

    // Reorder on the phone, then remove one there.
    phone.projects.edit([phone.projects.list[1], phone.projects.list[0]])
    await phone.runner.syncNow()
    await lap.runner.syncNow()
    expect(lap.projects.list.map((p) => p.address)).toEqual(['g2::studio.k2.dev', 'g1::studio.k2.dev'])

    phone.projects.edit(phone.projects.list.filter((p) => p.address !== 'g2::studio.k2.dev'))
    await phone.runner.syncNow()
    await lap.runner.syncNow()
    expect(lap.projects.list.map((p) => p.address)).toEqual(['g1::studio.k2.dev'])
    lap.runner.stop()
    phone.runner.stop()
  })

  it('an older home server refuses the kind: the item stays on this device and goes once it updates', async () => {
    server.kinds = ['home', 'row', 'person', 'channel']
    const lap = device(server, 'laptop', 'local')
    lap.runner.start()
    await lap.runner.syncNow()
    lap.projects.edit([{ address: 'g1::studio.k2.dev', label: 'Launch' }])
    await lap.runner.syncNow()
    expect(server.projectView()).toEqual([])
    expect(lap.projects.list.map((p) => p.address)).toEqual(['g1::studio.k2.dev'])

    server.kinds = ['home', 'row', 'person', 'channel', 'project']
    await lap.runner.syncNow()
    await lap.runner.syncNow()
    expect(server.projectView()).toEqual([`g1::${B_SID}`])
    expect(lap.projects.list.map((p) => p.address)).toEqual(['g1::studio.k2.dev'])
    lap.runner.stop()
  })

  it('a device that does not manage projects never tombstones them', async () => {
    const lap = device(server, 'laptop', 'local')
    lap.runner.start()
    await lap.runner.syncNow()
    lap.projects.edit([{ address: 'g1::studio.k2.dev', label: 'Launch' }])
    await lap.runner.syncNow()

    const local = new Mem()
    const store = createHomesStore({ local, session: new Mem(), newId: () => 'old-h1' })
    const older = new HomesSyncRunner({
      store,
      transport: server.transport(),
      kv: local,
      addresses: map('local'),
      noteServerId: () => {},
      now: () => ++clock,
      newDeviceId: () => 'dev-older',
      device: { name: 'older', platform: 'macos' },
      onStatus: () => {},
      debounceMs: 0,
    })
    older.start()
    await older.syncNow()
    store.getState().createHome('Second')
    await older.syncNow()
    expect(server.projectView()).toEqual([`g1::${B_SID}`])
    older.stop()
    lap.runner.stop()
  })

  it('the wire item carries an address and a label only', () => {
    const item = parseWireItem({ kind: 'project', address: 'g1::s', label: 'L', order: 'V', updatedAt: 1, token: 'x', homeId: 'h' })
    expect(item).toEqual({ kind: 'project', address: 'g1::s', label: 'L', order: 'V', updatedAt: 1, deviceId: undefined })
    expect(parsePullAnswer({ cursor: 1, changes: [{ kind: 'project', address: 'nope', order: 'V', updatedAt: 1 }] }).changes).toEqual([])
  })
})
