// Sessions in the Thread: this computer's view choices, per workspace.
//
//   - viewing: which session the Chat tab shows (its agent name; null =
//     Primary). A view choice only: it never asks the server anything, and it
//     never changes which session is the workspace's primary.
//   - minimized: the person folded the Sessions pane into its icon.
//
// Stored under `<hostKey>|k2:sessions-viewing:<projectId>` and
// `<hostKey>|k2:sessions-pane-min:<projectId>`, like the session view
// choices: two servers with the same project id never share an entry.

import { create } from 'zustand'
import { hostScopedKey } from '@/lib/host-scoped-storage'
import type { ServerScope } from '@/kessel/server-scope'

const VIEWING = 'k2:sessions-viewing:'
const MINIMIZED = 'k2:sessions-pane-min:'

interface PrefsState {
  viewing: Record<string, string | null>
  minimized: Record<string, boolean>
}

export const useSessionsPrefsStore = create<PrefsState>(() => ({ viewing: {}, minimized: {} }))

function storageKey(scope: Pick<ServerScope, 'hostKey'>, base: string, projectId: string): string {
  return hostScopedKey(scope.hostKey, `${base}${projectId}`)
}

function read(key: string): string | null {
  if (typeof localStorage === 'undefined') return null
  try {
    return localStorage.getItem(key)
  } catch {
    return null
  }
}

function write(key: string, value: string | null): void {
  if (typeof localStorage === 'undefined') return
  try {
    if (value === null) localStorage.removeItem(key)
    else localStorage.setItem(key, value)
  } catch {
    // Storage full or blocked: the choice lasts for this window only.
  }
}

// ── Viewing ──────────────────────────────────────────────────────────────

/** The session the Chat tab shows (null = Primary). */
export function sessionsViewing(scope: Pick<ServerScope, 'hostKey'>, projectId: string): string | null {
  const key = storageKey(scope, VIEWING, projectId)
  const s = useSessionsPrefsStore.getState().viewing
  if (key in s) return s[key]
  const v = read(key)
  return v && v.length > 0 ? v : null
}

/** Show `agentName` in the Chat tab (null: back to Primary). */
export function setSessionsViewing(scope: Pick<ServerScope, 'hostKey'>, projectId: string, agentName: string | null): void {
  const key = storageKey(scope, VIEWING, projectId)
  const v = agentName && agentName !== projectId ? agentName : null
  write(key, v)
  useSessionsPrefsStore.setState((s) => (s.viewing[key] === v ? s : { viewing: { ...s.viewing, [key]: v } }))
}

/** React: the session the Chat tab shows (null = Primary). */
export function useSessionsViewing(scope: Pick<ServerScope, 'hostKey'>, projectId: string | null): string | null {
  const key = projectId ? storageKey(scope, VIEWING, projectId) : ''
  const fromStore = useSessionsPrefsStore((s) => (key && key in s.viewing ? s.viewing[key] : undefined))
  if (!projectId) return null
  if (fromStore !== undefined) return fromStore
  return sessionsViewing(scope, projectId)
}

// ── Minimized ────────────────────────────────────────────────────────────

export function sessionsPaneMinimized(scope: Pick<ServerScope, 'hostKey'>, projectId: string): boolean {
  const key = storageKey(scope, MINIMIZED, projectId)
  const s = useSessionsPrefsStore.getState().minimized
  if (key in s) return s[key]
  return read(key) === '1'
}

export function setSessionsPaneMinimized(scope: Pick<ServerScope, 'hostKey'>, projectId: string, on: boolean): void {
  const key = storageKey(scope, MINIMIZED, projectId)
  write(key, on ? '1' : null)
  useSessionsPrefsStore.setState((s) => (s.minimized[key] === on ? s : { minimized: { ...s.minimized, [key]: on } }))
}

export function useSessionsPaneMinimized(scope: Pick<ServerScope, 'hostKey'>, projectId: string | null): boolean {
  const key = projectId ? storageKey(scope, MINIMIZED, projectId) : ''
  const fromStore = useSessionsPrefsStore((s) => (key && key in s.minimized ? s.minimized[key] : undefined))
  if (!projectId) return false
  if (fromStore !== undefined) return fromStore
  return sessionsPaneMinimized(scope, projectId)
}

/** Test seam. */
export function __resetSessionsPrefsForTests(): void {
  useSessionsPrefsStore.setState({ viewing: {}, minimized: {} })
}
