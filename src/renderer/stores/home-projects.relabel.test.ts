// @vitest-environment jsdom
// A project renamed on its server (H5): the saved label is rewritten on
// this device at once (it survives a quit before the next Homes push), and
// a pull of the older label from the home server doesn't undo it.

import { describe, it, expect, beforeEach } from 'vitest'
import { HOME_PROJECTS_STORAGE_KEY, readHomeProjectsDoc, useHomeProjectsStore } from './home-projects'
import { buildLocalProjects } from '@/lib/homes-sync/engine'
import type { SyncState } from '@/lib/homes-sync/engine'

const ADDR = 'g1::studio.example'

beforeEach(() => {
  window.localStorage.clear()
  useHomeProjectsStore.setState({ projects: [] })
  useHomeProjectsStore.getState().add([{ address: ADDR, label: 'Launch film' }])
})

describe('relabel', () => {
  it('is written to this device’s storage at once (a restart reads the new label)', () => {
    expect(useHomeProjectsStore.getState().relabel(ADDR, 'Launch')).toBe(true)
    // What a fresh start reads, before any push.
    const raw = window.localStorage.getItem(HOME_PROJECTS_STORAGE_KEY)
    expect(readHomeProjectsDoc(raw)).toEqual({ ok: true, projects: [{ address: ADDR, label: 'Launch' }] })
  })

  it('a pull that still has the old label keeps this device’s new one', () => {
    useHomeProjectsStore.getState().relabel(ADDR, 'Launch')
    const st = {
      known: {
        [`project|${ADDR}`]: { kind: 'project', address: ADDR, label: 'Launch film', order: 'a0', updatedAt: 1 },
      },
    } as unknown as SyncState
    const out = buildLocalProjects(st, useHomeProjectsStore.getState().projects, { fromWire: (a: string) => a } as never)
    expect(out).toEqual([{ address: ADDR, label: 'Launch' }])
  })
})
