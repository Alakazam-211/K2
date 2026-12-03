// The internal tour: three steps on the Home | Server bar's tabs that
// exercise the engine in tests (left out on the old bar, as tour A is). Not offered to anyone (it isn't a daemon tour id the
// Getting started group lists); the real tours are their own files.

import type { Tour, TourContext } from './types'
import { INTERNAL_TOUR_COPY } from './copy'
import { pageShortcutLabel } from '@/lib/page-shortcuts'
import { isMacPlatform } from '@/lib/desktop-chrome'
import { useSettingsStore } from '@/stores/settings'

export const INTERNAL_TOUR_ID = 'internal_top_bar'

/** Built when it starts, so the shortcut is the person's current binding. */
export function internalTopBarTour(): Tour {
  const chord = pageShortcutLabel('settings', useSettingsStore.getState().keybindings ?? {}, isMacPlatform())
  const onBar = (ctx: TourContext): boolean => ctx.homeServerNav
  return {
    id: INTERNAL_TOUR_ID,
    steps: [
      { id: 'agents', target: 'nav-tab-agents', copy: INTERNAL_TOUR_COPY.agents, advance: 'click', when: onBar },
      { id: 'home', target: 'nav-tab-home', copy: INTERNAL_TOUR_COPY.home, advance: 'click', when: onBar },
      { id: 'settings', target: 'nav-tab-settings', copy: INTERNAL_TOUR_COPY.settings(chord), advance: 'next', when: onBar },
    ],
  }
}
