// Every target a tour circles is anchored on a component (`data-tour`), so
// a renamed or removed anchor fails here instead of silently dropping the
// step for everyone.

import { describe, expect, it, vi } from 'vitest'

// The internal tour reads the person's bindings; the store itself isn't needed.
vi.mock('@/stores/settings', () => ({ useSettingsStore: { getState: () => ({ keybindings: {} }) } }))
vi.mock('@/lib/page-shortcuts', () => ({ pageShortcutLabel: () => null }))
import { EXTERNAL_TOUR_ANCHORS, missingTourTargets, tourAnchorPresent } from './target-walk'
import { internalTopBarTour } from './internal-tour'
import type { Tour } from './types'

describe('tour target walk', () => {
  it('the internal tour’s targets are all on components', () => {
    expect(missingTourTargets(internalTopBarTour())).toEqual([])
  })

  it('finds an anchor picked from a table in a file that sets data-tour', () => {
    expect(tourAnchorPresent('nav-tab-agents')).toBe(true)
  })

  it('names a target that no component carries', () => {
    const tour: Tour = {
      id: 'x',
      steps: [
        { id: 'a', target: 'nav-tab-agents', copy: 'A.', advance: 'next' },
        { id: 'b', target: 'no-such-anchor-anywhere', copy: 'B.', advance: 'next' },
      ],
    }
    expect(missingTourTargets(tour)).toEqual(['no-such-anchor-anywhere'])
  })

  it('counts the drawer branch’s anchors as present until it lands', () => {
    expect(EXTERNAL_TOUR_ANCHORS).toEqual([
      'drawer-tab-files',
      'drawer-tab-workspace',
      'drawer-tab-history',
      'drawer-tab-agent',
      'agent-panel',
      'agent-panel-permissions',
      'chats-list',
    ])
    const tour: Tour = { id: 'x', steps: EXTERNAL_TOUR_ANCHORS.map((t) => ({ id: t, target: t, copy: 'A.', advance: 'next' as const })) }
    expect(missingTourTargets(tour)).toEqual([])
    expect(missingTourTargets(tour, { external: [] })).toEqual([...EXTERNAL_TOUR_ANCHORS])
  })
})
