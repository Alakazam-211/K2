// Guided tour `tour_make_agent` (Make an agent), for everyone at Member and
// up (the hire route is Member's; the Add menu has no role rule; the daemon
// says whether the tour is offered).
//
//  1. On Home (Chats) only: Home's +, which adds agents the person already
//     has and makes none (Next).
//  2. Getting to Agents, as the workspace tour does (left out when there).
//  3. The Agents sidebar's Add: moves on when its menu opens.
//  4. "Create an agent" in that menu: the tour ends when the sheet opens.
//     It never rings inside the sheet; the sheet leads the rest.

import type { Tour, TourStep } from './types'
import { TOUR_MAKE_AGENT_COPY as C } from './copy'
import { createAgentSheetOpen, onPage, shown } from './live'
import { toAgentsSteps } from './tour-workspace'

const ADD_MENU = '[data-overflow-menu]'

export function tourMakeAgent(): Tour {
  const steps: TourStep[] = [
    { id: 'home-add', target: 'home-add', copy: C.homeAdd, advance: 'next', when: () => onPage('home') },
    ...toAgentsSteps(C),
    { id: 'add', target: 'sidebar-add', copy: C.add, advance: { until: () => shown(ADD_MENU) } },
    { id: 'create', target: 'sidebar-add-create', copy: C.create, advance: { until: createAgentSheetOpen } },
  ]
  return { id: 'tour_make_agent', steps }
}
