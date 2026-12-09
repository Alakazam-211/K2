// K5 on a Mac, after the switch: K2.app to the Trash (0.47.3 field
// finding: `k5_takeover_trash` had no caller, so K2.app stayed after a
// finished switch with k2Copies=removed).
import { readFileSync, readdirSync, statSync } from 'node:fs'
import { dirname, join, relative } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it, vi } from 'vitest'

// The defaults as a K5 Mac build has them (the brand, the platform, the
// app's invoke).
vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn() }))
vi.mock('./brand', async (orig) => ({ ...(await orig<typeof import('./brand')>()), BRAND_ID: 'k5' }))
vi.mock('./desktop-chrome', async (orig) => ({ ...(await orig<typeof import('./desktop-chrome')>()), isMacPlatform: () => true }))

import { invoke } from '@tauri-apps/api/core'
import { TRASH_RETRIES, TRASH_RETRY_MS, trashK2WhenRetired } from './k5-k2-trash'

type Answer = (cmd: string) => unknown

function rig(answer: Answer, on = true) {
  const calls: string[] = []
  const slept: number[] = []
  const logs: string[] = []
  const warns: string[] = []
  const deps = {
    invoke: async <T,>(cmd: string): Promise<T> => {
      calls.push(cmd)
      return answer(cmd) as T
    },
    sleep: async (ms: number) => {
      slept.push(ms)
    },
    log: (l: string) => logs.push(l),
    warn: (l: string) => warns.push(l),
    on,
  }
  return { deps, calls, slept, logs, warns }
}

describe('K2.app to the Trash at a K5 Mac start', () => {
  it('due: asks k5_takeover_trash once and logs the outcome in one line', async () => {
    const r = rig((cmd) => {
      if (cmd === 'k5_takeover_trash') return 'moved /Applications/K2.app to the Trash'
      throw new Error(`unexpected invoke ${cmd}`)
    })
    expect(await trashK2WhenRetired(r.deps)).toBe('moved /Applications/K2.app to the Trash')
    expect(r.calls).toEqual(['k5_takeover_trash'])
    expect(r.logs).toEqual(['[k5] the old app to the Trash: moved /Applications/K2.app to the Trash'])
    expect(r.warns).toEqual([])
  })

  it('nothing due: one call, no retry, no log', async () => {
    const r = rig((cmd) => {
      if (cmd === 'k5_takeover_trash') return null
      throw new Error(`unexpected invoke ${cmd}`)
    })
    expect(await trashK2WhenRetired(r.deps)).toBe(null)
    expect(r.calls).toEqual(['k5_takeover_trash'])
    expect(r.slept).toEqual([])
    expect(r.logs).toEqual([])
    expect(r.warns).toEqual([])
  })

  it('the first start: K2\'s copies still pending, then removed: asks again once, after they are removed', async () => {
    let reads = 0
    let trashCalls = 0
    const r = rig((cmd) => {
      if (cmd === 'k5_takeover_trash') {
        trashCalls++
        if (trashCalls === 1) throw 'K2\'s copies are Some("pending"), not removed; K2.app stays until both retire modes ran'
        return 'moved /Applications/K2.app to the Trash'
      }
      if (cmd === 'k5_import_record') {
        reads++
        return { result: 'stored', k2Copies: reads < 3 ? 'pending' : 'removed' }
      }
      throw new Error(`unexpected invoke ${cmd}`)
    })
    expect(await trashK2WhenRetired(r.deps)).toBe('moved /Applications/K2.app to the Trash')
    expect(r.calls.filter((c) => c === 'k5_takeover_trash')).toHaveLength(2)
    // Never asked again while the copies were pending.
    expect(r.calls.indexOf('k5_takeover_trash', 1)).toBeGreaterThan(r.calls.lastIndexOf('k5_import_record'))
    expect(r.slept).toEqual([TRASH_RETRY_MS, TRASH_RETRY_MS])
    expect(r.logs).toEqual(['[k5] the old app to the Trash: moved /Applications/K2.app to the Trash'])
    expect(r.warns).toEqual([])
  })

  it('copies kept or left: never asks again; one warning line', async () => {
    for (const k2Copies of ['kept', 'left']) {
      const r = rig((cmd) => {
        if (cmd === 'k5_takeover_trash') throw `K2's copies are Some("${k2Copies}"), not removed`
        if (cmd === 'k5_import_record') return { result: 'stored', k2Copies }
        throw new Error(`unexpected invoke ${cmd}`)
      })
      expect(await trashK2WhenRetired(r.deps)).toBe(`K2's copies are Some("${k2Copies}"), not removed`)
      expect(r.calls.filter((c) => c === 'k5_takeover_trash')).toHaveLength(1)
      expect(r.slept).toEqual([])
      expect(r.warns).toEqual([`[k5] the old app to the Trash: not now: K2's copies are Some("${k2Copies}"), not removed`])
    }
  })

  it('still pending after every retry: gives up for this start without asking again', async () => {
    const r = rig((cmd) => {
      if (cmd === 'k5_takeover_trash') throw 'pending'
      if (cmd === 'k5_import_record') return { result: 'stored', k2Copies: 'pending' }
      throw new Error(`unexpected invoke ${cmd}`)
    })
    expect(await trashK2WhenRetired(r.deps)).toBe('pending')
    expect(r.calls.filter((c) => c === 'k5_takeover_trash')).toHaveLength(1)
    expect(r.slept).toHaveLength(TRASH_RETRIES)
    expect(r.warns).toHaveLength(1)
  })

  it('another brand, or not a Mac: no call at all', async () => {
    const r = rig((cmd) => {
      throw new Error(`unexpected invoke ${cmd}`)
    }, false)
    expect(await trashK2WhenRetired(r.deps)).toBe(null)
    expect(r.calls).toEqual([])
  })
})

describe('a K5 Mac build, with no overrides', () => {
  it('calls the app\'s k5_takeover_trash', async () => {
    vi.mocked(invoke).mockReset()
    vi.mocked(invoke).mockImplementation(async (cmd: string) => {
      if (cmd === 'k5_takeover_trash') return null
      throw new Error(`unexpected invoke ${cmd}`)
    })
    expect(await trashK2WhenRetired()).toBe(null)
    expect(vi.mocked(invoke).mock.calls).toEqual([['k5_takeover_trash', undefined]])
  })
})

describe('static guard: k5_takeover_trash has a caller', () => {
  const renderer = join(dirname(fileURLToPath(import.meta.url)), '..')

  function sources(dir: string): string[] {
    const out: string[] = []
    for (const name of readdirSync(dir)) {
      const p = join(dir, name)
      if (statSync(p).isDirectory()) out.push(...sources(p))
      else if (/\.(ts|tsx)$/.test(name) && !/\.test\.tsx?$/.test(name)) out.push(p)
    }
    return out
  }

  it('the renderer invokes it (outside tests), and App mounts the call', () => {
    const callers = sources(renderer)
      .filter((p) => readFileSync(p, 'utf8').includes("'k5_takeover_trash'"))
      .map((p) => relative(renderer, p))
    expect(callers).toEqual(['lib/k5-k2-trash.ts'])
    const app = readFileSync(join(renderer, 'App.tsx'), 'utf8')
    expect(app).toContain("import { trashK2WhenRetired } from '@/lib/k5-k2-trash'")
    expect(app).toMatch(/useEffect\(\(\) => \{[^}]*getCurrentTauriWindow\(\)\.label === 'main'[\s\S]{0,120}void trashK2WhenRetired\(\)/)
  })
})
