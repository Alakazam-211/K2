// Which server is your home: the one whose profile Server Profiles compares
// and copies from. Kept on this computer only (one localStorage key, the
// server's host key); choosing it changes nothing on any server.
//
// Default: this computer's own server on the desktop, the window's server
// on the hosted web client. A choice whose server is no longer listed falls
// back to the default.

import { create } from 'zustand'
import { LOCAL_HOME_HOST } from '@/lib/host-key'
import type { ProfileServer } from './server-profiles-model'

export const HOME_SERVER_KEY = 'k2.profile.homeServer'

function readStored(): string | null {
  try {
    const v = window.localStorage.getItem(HOME_SERVER_KEY)
    return v && v.trim() !== '' ? v : null
  } catch {
    return null
  }
}

interface HomeServerState {
  choice: string | null
  choose: (hostKey: string) => void
}

export const useHomeServerStore = create<HomeServerState>((set) => ({
  choice: readStored(),
  choose: (hostKey) => {
    try {
      window.localStorage.setItem(HOME_SERVER_KEY, hostKey)
    } catch {
      /* storage unavailable: kept for this session */
    }
    set({ choice: hostKey })
  },
}))

/** The home among `servers`: the stored choice when it is listed, else the
 *  default (this computer's own, or the window's server on the web). */
export function homeOf(servers: readonly ProfileServer[], choice: string | null, web: boolean): ProfileServer | null {
  const chosen = choice ? servers.find((s) => s.hostKey === choice) : undefined
  if (chosen) return chosen
  if (!web) {
    const local = servers.find((s) => s.hostKey === LOCAL_HOME_HOST)
    if (local) return local
  }
  return servers.find((s) => s.isWindow) ?? servers[0] ?? null
}

/** Tests: re-read the stored choice. */
export function resetHomeServerForTests(): void {
  useHomeServerStore.setState({ choice: readStored() })
}
