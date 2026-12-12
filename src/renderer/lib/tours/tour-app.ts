// Guided tour `tour_app` (Tour the app): the Home | Server top bar's main
// pages, by opening them. Written for that bar only; with the old bar
// switched on (or where the bar doesn't apply: Focus and ticket windows, the
// hosted web) every step's `when` is false and the tour has nothing for the
// window.
//
// Six steps, in the bar's order: Agents, Projects, Tickets, Usage, Help,
// Settings. With two or more servers the bar is in two halves (NavLeft's
// `oneServer` input), so there are two more: the toggle first, and the flip
// to Server before Agents, which only Server has. Projects and Tickets come
// before that flip then: they open the same pages from both halves.
//
// Each `num` is the step's own for good (`TourStep.num`); this tour had
// more steps before 0.47.5, and the missing numbers were theirs.

import type { Tour, TourContext, TourStep } from './types'
import { TOUR_APP_COPY as C } from './copy'
import { navModeNow, navToggleChord } from './live'

const USAGE_MENU = '[data-testid="subscription-usage-menu"]'
const HELP_DIALOG = '[data-testid="help-explorer"]'

const admin = (ctx: TourContext): boolean => ctx.role === 'owner' || ctx.role === 'admin'

export function tourApp(): Tour {
  const chord = navToggleChord()
  const bar = (ctx: TourContext): boolean => ctx.homeServerNav
  const one = (ctx: TourContext): boolean => bar(ctx) && ctx.oneServer
  const multi = (ctx: TourContext): boolean => bar(ctx) && !ctx.oneServer
  /** Where the window was when the tour started (`when` runs then). */
  const startedIn = (mode: 'home' | 'server') => (ctx: TourContext): boolean => multi(ctx) && navModeNow() === mode

  const steps: TourStep[] = [
    // One server: one list.
    { id: 'one-agents', num: 2, target: 'nav-tab-agents', copy: C.agents, advance: 'click', opensPage: true, when: one },
    { id: 'one-projects', num: 3, target: 'nav-tab-projects', copy: C.projects, advance: 'click', opensPage: true, when: one },
    { id: 'one-tickets', num: 4, target: 'nav-tab-feedback', copy: C.tickets, advance: 'click', opensPage: true, when: one },

    // Two or more servers: the toggle, Home's side, then Server's.
    { id: 'toggle', num: 10, target: 'nav-toggle', copy: C.toggle(chord), advance: 'next', when: startedIn('home') },
    { id: 'toggle-to-home', num: 11, target: 'nav-toggle', copy: C.toggleToHome(chord), advance: { until: () => navModeNow() === 'home' }, opensPage: true, when: startedIn('server') },
    { id: 'home-projects', num: 13, target: 'nav-tab-projects', copy: C.projects, advance: 'click', opensPage: true, when: multi },
    { id: 'home-tickets', num: 14, target: 'nav-tab-feedback', copy: C.tickets, advance: 'click', opensPage: true, when: multi },
    { id: 'to-server', num: 18, target: 'nav-toggle', copy: C.toServer(chord), advance: { until: () => navModeNow() === 'server' }, opensPage: true, when: multi },
    { id: 'server-agents', num: 20, target: 'nav-tab-agents', copy: C.agents, advance: 'click', opensPage: true, when: multi },

    // The same on both shapes.
    { id: 'usage', num: 23, target: 'topbar-usage', copy: C.usage, advance: { appearsThenGone: USAGE_MENU }, opened: USAGE_MENU, when: bar },
    { id: 'help', num: 26, target: 'topbar-help', copy: C.help, advance: { appearsThenGone: HELP_DIALOG }, opened: HELP_DIALOG, when: bar },
    // Server's cog (Home's has no anchor), the last click: Done.
    { id: 'settings', num: 28, target: 'nav-tab-settings', copy: C.settings(true), advance: 'click', when: (c) => bar(c) && admin(c) },
    { id: 'settings-member', num: 29, target: 'nav-tab-settings', copy: C.settings(false), advance: 'click', when: (c) => bar(c) && !admin(c) },
  ]
  return { id: 'tour_app', steps }
}
