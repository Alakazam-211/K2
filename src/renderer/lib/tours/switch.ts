// Guided tours are experimental and off until a person turns them on:
// Settings → Getting started → "Guided tours". Kept on this computer, in the
// app's own storage (`lib/editor/local-flag`), so every window of this
// computer follows it at once. No server keeps or hears it.
//
// This is the one place that says whether tours are on, and everything
// about them asks here: the tours group in Get started, the tours in
// Settings, `beginTour`, the guides on the Tunnel and Companion pages, the
// runner and its layer. Off, none of it draws, listens or calls the server.

import { readLocalFlag, subscribeLocalFlags, useLocalFlag } from '@/lib/editor/local-flag'

export const TOURS_SWITCH_KEY = 'k2.guidedTours'

/** Non-reactive read, for handlers and the runner. */
export function toursOn(): boolean {
  return readLocalFlag(TOURS_SWITCH_KEY, false)
}

/** The switch, live in every window of this computer. */
export function useToursSwitch(): [boolean, (on: boolean) => void] {
  return useLocalFlag(TOURS_SWITCH_KEY, false)
}

/** Whether tours are on, live. */
export function useToursOn(): boolean {
  return useToursSwitch()[0]
}

/** Calls `cb` whenever the switch may have moved, here or in another
 *  window; read `toursOn()` in it. */
export const subscribeToursSwitch = subscribeLocalFlags
