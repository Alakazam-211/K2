// @vitest-environment jsdom
// The Chat tab's "viewing" choice and the pane's minimized state: this
// computer's, per server and workspace, and never a request to the server.

import { beforeEach, describe, expect, it, vi } from 'vitest'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'

const post = vi.fn()
const get = vi.fn()
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliPost: (...a: unknown[]) => post(...a),
  daemonCliGet: (...a: unknown[]) => get(...a),
}))

import {
  __resetSessionsPrefsForTests,
  sessionsPaneMinimized,
  sessionsViewing,
  setSessionsPaneMinimized,
  setSessionsViewing,
} from './sessions-in-thread-prefs'
import { fakeScope } from '@/test-utils/fake-scope'

const A = fakeScope('a.example.k2.dev')
const B = fakeScope('b.example.k2.dev')

beforeEach(() => {
  localStorage.clear()
  __resetSessionsPrefsForTests()
  post.mockReset()
  get.mockReset()
})

describe('viewing', () => {
  it('guard: swapping never calls sessions/main/set', () => {
    setSessionsViewing(A, 'p-website', 'tab-pg1')
    setSessionsViewing(A, 'p-website', null)
    expect(post).not.toHaveBeenCalled()
    expect(get).not.toHaveBeenCalled()
    // Nothing on the swap's path names the route that changes Primary.
    const root = join(__dirname, '..')
    for (const f of [
      'stores/sessions-in-thread-prefs.ts',
      'lib/sessions-in-thread.ts',
      'components/SessionsPane/useSessionsBody.ts',
      'components/SessionsPane/sessionsSwap.tsx',
      'components/Terminal/TabBodies.tsx',
    ]) {
      const src = readFileSync(join(root, f), 'utf8')
      expect(src, f).not.toMatch(/sessions\/main/)
      expect(src, f).not.toMatch(/daemon-cli/)
    }
  })

  it('guard: the choice is per workspace and per server, and survives a reload', () => {
    setSessionsViewing(A, 'p-website', 'tab-pg1')
    expect(sessionsViewing(A, 'p-website')).toBe('tab-pg1')
    expect(sessionsViewing(A, 'p-docs')).toBeNull()
    expect(sessionsViewing(B, 'p-website')).toBeNull()
    __resetSessionsPrefsForTests()
    expect(sessionsViewing(A, 'p-website')).toBe('tab-pg1')
  })

  it('choosing Primary (null, or its own agent name) clears the choice', () => {
    setSessionsViewing(A, 'p-website', 'tab-pg1')
    setSessionsViewing(A, 'p-website', 'p-website')
    expect(sessionsViewing(A, 'p-website')).toBeNull()
  })
})

describe('minimized', () => {
  it('guard: minimize is remembered per workspace on this computer', () => {
    expect(sessionsPaneMinimized(A, 'p-website')).toBe(false)
    setSessionsPaneMinimized(A, 'p-website', true)
    expect(sessionsPaneMinimized(A, 'p-website')).toBe(true)
    expect(sessionsPaneMinimized(A, 'p-docs')).toBe(false)
    expect(sessionsPaneMinimized(B, 'p-website')).toBe(false)
    __resetSessionsPrefsForTests()
    expect(sessionsPaneMinimized(A, 'p-website')).toBe(true)
    setSessionsPaneMinimized(A, 'p-website', false)
    __resetSessionsPrefsForTests()
    expect(sessionsPaneMinimized(A, 'p-website')).toBe(false)
    expect(post).not.toHaveBeenCalled()
  })
})
