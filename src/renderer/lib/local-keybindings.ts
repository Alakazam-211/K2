// Key bindings kept on this device (the Settings split, behind the profile
// panel's switch `k2.settings.profilePanel`): the same shortcuts on every
// server, in this computer's storage under `k2.keybindings.v1` (a JSON map of
// hotkey id -> combo, like the server's `keybindings`).
//
// - Switch on: the settings store's `keybindings` is this map. The first time
//   it is missing, it is seeded once from the server the window is on, so the
//   person keeps what they had; after that the server's value is never read
//   for shortcuts. Edits and resets write here only, never to the server.
// - Switch off: the server's `keybindings`, written to the server, as before.
//
// Reversible: nothing here changes or clears any server's `keybindings`. Turn
// the switch off (or revert the change) and each server's own shortcuts come
// back as they were.
//
// Every reader goes through the store (stores/settings.ts calls
// `keybindingsFrom` wherever a server body lands, and `saveKeybindings` for
// every edit), so the switch moves them all at once.

import { subscribeLocalFlags } from '@/lib/editor/local-flag'
import { profilePanelOn } from '@/components/Settings/ProfilePanel/profile-panel-flag'

export const LS_KEYBINDINGS = 'k2.keybindings.v1'

type Bindings = Record<string, string>

/** Blocked storage keeps the map for this window only. */
let memory: Bindings | null = null
/** The window's server's own `keybindings`, as last read. */
let server: Bindings = {}
let serverSeen = false

/** True when shortcuts are kept on this device (the profile panel's switch). */
export function keybindingsOnDevice(): boolean {
  return profilePanelOn()
}

function clean(raw: unknown): Bindings {
  const out: Bindings = {}
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return out
  for (const [id, combo] of Object.entries(raw as Record<string, unknown>)) if (typeof combo === 'string') out[id] = combo
  return out
}

/** This device's map, or null when it has none yet. Unreadable JSON is an
 *  empty map (the defaults), never a reason to read the server again. A map
 *  storage couldn't take (full) is still this window's copy: storage with
 *  no map never undoes an edit made here. */
export function readLocalKeybindings(): Bindings | null {
  let raw: string | null
  try {
    raw = localStorage.getItem(LS_KEYBINDINGS)
  } catch {
    return memory
  }
  if (raw === null) return memory
  try {
    return clean(JSON.parse(raw))
  } catch {
    return {}
  }
}

export function writeLocalKeybindings(bindings: Bindings): void {
  memory = { ...bindings }
  try {
    localStorage.setItem(LS_KEYBINDINGS, JSON.stringify(bindings))
  } catch {
    /* blocked or full: `memory` keeps it for this window */
  }
}

/** The bindings in force now. On, with no map yet: seeded from the server's
 *  value once one has been read; until then the defaults (`{}`). */
export function effectiveKeybindings(): Bindings {
  if (!keybindingsOnDevice()) return server
  const local = readLocalKeybindings()
  if (local) return local
  if (!serverSeen) return {}
  writeLocalKeybindings(server)
  return { ...server }
}

/** A server body's `keybindings` (already cleaned) has landed: the bindings
 *  the store should hold. */
export function keybindingsFrom(serverBindings: Bindings): Bindings {
  server = serverBindings
  serverSeen = true
  return effectiveKeybindings()
}

/** Save an edit: on, to this device only (it can't fail); off, through
 *  `toServer` as before. */
export async function saveKeybindings(bindings: Bindings, toServer: () => Promise<void>): Promise<void> {
  if (keybindingsOnDevice()) writeLocalKeybindings(bindings)
  else await toServer()
}

function same(a: Bindings, b: Bindings): boolean {
  const keys = Object.keys(a)
  return keys.length === Object.keys(b).length && keys.every((k) => a[k] === b[k])
}

/** Keeps the store in step when another window edits this device's map or
 *  the switch flips. With the switch off and staying off it does nothing. */
export function followKeybindings(current: () => Bindings, apply: (next: Bindings) => void): () => void {
  if (typeof window === 'undefined') return () => {}
  let wasOn = keybindingsOnDevice()
  return subscribeLocalFlags(() => {
    const on = keybindingsOnDevice()
    if (!on && !wasOn) return
    wasOn = on
    const next = effectiveKeybindings()
    if (!same(next, current())) apply(next)
  })
}

/** Tests only: forget the server's value and the in-window copy. */
export function __resetLocalKeybindingsForTests(): void {
  memory = null
  server = {}
  serverSeen = false
}
