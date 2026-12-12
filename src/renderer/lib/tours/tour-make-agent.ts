// Guided tour `tour_make_agent` (Make an agent), for everyone at Member and
// up (the hire route is Member's; the Add menu has no role rule; the daemon
// says whether the tour is offered).
//
//  1. Getting to Agents, as the workspace tour does (left out when there).
//  2. The Agents sidebar's Add: moves on when its menu opens.
//  3. "Create an agent" in that menu. Its sheet is the person's: nothing of
//     the tour is drawn over it. The tour is finished when an agent has been
//     made there; the sheet closed without one leaves it partway, here.
//
// Number 0 was a step on Home, until 0.47.5 (`TourStep.num`).

import type { Tour, TourStep } from './types'
import { TOUR_MAKE_AGENT_COPY as C } from './copy'
import { createAgentSheetOpen, onAgentMadeInSheet, shown } from './live'
import { toAgentsSteps } from './tour-workspace'

const ADD_MENU = '[data-overflow-menu]'

export function tourMakeAgent(): Tour {
  let made = false
  const steps: TourStep[] = [
    ...toAgentsSteps(C, { toServer: 1, toAgents: 2 }),
    { id: 'add', num: 3, target: 'sidebar-add', copy: C.add, advance: { until: () => shown(ADD_MENU) } },
    { id: 'create', num: 4, target: 'sidebar-add-create', copy: C.create, advance: { until: createAgentSheetOpen }, primary: () => false },
  ]
  return {
    id: 'tour_make_agent',
    steps,
    run: () => {
      made = false
      return onAgentMadeInSheet(() => {
        made = true
      })
    },
    away: createAgentSheetOpen,
    stopAfterAway: true,
    done: () => made,
  }
}
