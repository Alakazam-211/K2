// Guided tour `tour_app` (Tour the app): the Home | Server top bar, by
// using it. Written for that bar only; with the old bar switched on (or
// where the bar doesn't apply: Focus and ticket windows, the hosted web)
// every step's `when` is false and the tour has nothing for the window.
//
// Two shapes, by the bar's own `oneServer` input (NavLeft):
//  - One server saved (most first runs): one list, no toggle. The picker,
//    then Chats, Agents, Projects, Tickets, Mail if shown, Library, Org if
//    on, Gardens; then the right cluster.
//  - Two or more: the toggle (its chord from the person's bindings), Home's
//    tabs, a step to flip to Server, Server's picker and its own tabs; then
//    the right cluster. Projects and Tickets open the same pages from both
//    modes, so Server's are not toured twice.
// The right cluster: Usage, Keep awake (once it has loaded), Help and the
// profile, each opened and closed again; then Server's Settings cog, the
// last click step.
//
// Rules: Gardens enters Zen over the whole window, so it is Next-only (the
// tour pauses in Zen). Home's cog flips the bar and may switch server, so
// it has no anchor and is never rung. Home's Projects, Tickets and Mail
// still open this server's pages: the copy promises nothing across servers.
//
// The step list is the same for every window (the daemon keeps a step's
// index in it); `when` leaves out what this window doesn't show.

import type { Tour, TourContext, TourStep } from './types'
import { TOUR_APP_COPY as C } from './copy'
import { closeTourServerSwitcher } from './closers'
import { navModeNow, navToggleChord } from './live'

const USAGE_MENU = '[data-testid="subscription-usage-menu"]'
const HELP_DIALOG = '[data-testid="help-explorer"]'
/** The profile panel (the default), or the admin profile dialog when the
 *  panel's switch is off. */
const PROFILE_SURFACE = '[data-testid="profile-panel"], [data-testid="admin-profile-dialog"]'
const PICKER_MENU = '[data-tour="nav-picker-menu"]'

const admin = (ctx: TourContext): boolean => ctx.role === 'owner' || ctx.role === 'admin'

export function tourApp(): Tour {
  const chord = navToggleChord()
  const bar = (ctx: TourContext): boolean => ctx.homeServerNav
  const one = (ctx: TourContext): boolean => bar(ctx) && ctx.oneServer
  const multi = (ctx: TourContext): boolean => bar(ctx) && !ctx.oneServer
  const picker = (ctx: TourContext): boolean => ctx.multiHost
  /** Where the window was when the tour started (`when` runs then). */
  const startedIn = (mode: 'home' | 'server') => (ctx: TourContext): boolean => multi(ctx) && navModeNow() === mode

  const steps: TourStep[] = [
    // One server: one list.
    { id: 'one-picker', target: 'nav-picker', copy: C.picker, compact: C.pickerCompact, advance: 'next', opened: PICKER_MENU, close: closeTourServerSwitcher, when: (c) => one(c) && picker(c) },
    { id: 'one-chats', target: 'nav-tab-home', copy: C.chats, advance: 'click', when: one },
    { id: 'one-agents', target: 'nav-tab-agents', copy: C.agents, advance: 'click', when: one },
    { id: 'one-projects', target: 'nav-tab-projects', copy: C.projects, advance: 'click', when: one },
    { id: 'one-tickets', target: 'nav-tab-feedback', copy: C.tickets, advance: 'click', when: one },
    { id: 'one-mail', target: 'nav-tab-mail', copy: C.mail(false), advance: 'next', when: (c) => one(c) && c.mail && admin(c) },
    { id: 'one-mail-own', target: 'nav-tab-mail', copy: C.mail(true), advance: 'next', when: (c) => one(c) && c.mail && !admin(c) },
    { id: 'one-library', target: 'nav-tab-wiki', copy: C.library, advance: 'click', when: one },
    { id: 'one-org', target: 'nav-tab-orgChart', copy: C.org, advance: 'next', when: (c) => one(c) && c.orgChart },
    { id: 'one-gardens', target: 'nav-tab-gardens', copy: C.gardens, advance: 'next', when: one },

    // Two or more servers: Home's tabs, then Server's.
    { id: 'toggle', target: 'nav-toggle', copy: C.toggle(chord), advance: 'next', when: startedIn('home') },
    { id: 'toggle-to-home', target: 'nav-toggle', copy: C.toggleToHome(chord), advance: { until: () => navModeNow() === 'home' }, when: startedIn('server') },
    { id: 'home-chats', target: 'nav-tab-home', copy: C.chats, advance: 'click', when: multi },
    { id: 'home-projects', target: 'nav-tab-projects', copy: C.projects, advance: 'click', when: multi },
    { id: 'home-tickets', target: 'nav-tab-feedback', copy: C.tickets, advance: 'click', when: multi },
    { id: 'home-mail', target: 'nav-tab-mail', copy: C.mail(false), advance: 'next', when: (c) => multi(c) && c.mail && admin(c) },
    { id: 'home-mail-own', target: 'nav-tab-mail', copy: C.mail(true), advance: 'next', when: (c) => multi(c) && c.mail && !admin(c) },
    { id: 'home-gardens', target: 'nav-tab-gardens', copy: C.gardens, advance: 'next', when: multi },
    { id: 'to-server', target: 'nav-toggle', copy: C.toServer(chord), advance: { until: () => navModeNow() === 'server' }, when: multi },
    { id: 'server-picker', target: 'nav-picker', copy: C.picker, compact: C.pickerCompact, advance: 'next', opened: PICKER_MENU, close: closeTourServerSwitcher, when: (c) => multi(c) && picker(c) },
    { id: 'server-agents', target: 'nav-tab-agents', copy: C.agents, advance: 'click', when: multi },
    { id: 'server-library', target: 'nav-tab-wiki', copy: C.library, advance: 'click', when: multi },
    { id: 'server-org', target: 'nav-tab-orgChart', copy: C.org, advance: 'next', when: (c) => multi(c) && c.orgChart },

    // The right cluster, the same on both shapes.
    { id: 'usage', target: 'topbar-usage', copy: C.usage, advance: { appearsThenGone: USAGE_MENU }, opened: USAGE_MENU, when: bar },
    { id: 'keep-awake', target: 'topbar-keep-awake', copy: C.keepAwake(true), advance: 'next', when: (c) => bar(c) && admin(c) },
    { id: 'keep-awake-read', target: 'topbar-keep-awake', copy: C.keepAwake(false), advance: 'next', when: (c) => bar(c) && !admin(c) },
    { id: 'help', target: 'topbar-help', copy: C.help, advance: { appearsThenGone: HELP_DIALOG }, opened: HELP_DIALOG, when: bar },
    { id: 'profile', target: 'topbar-profile', copy: C.profile, advance: { appearsThenGone: PROFILE_SURFACE }, opened: PROFILE_SURFACE, when: bar },
    // Server's cog (Home's has no anchor), the last click: Done.
    { id: 'settings', target: 'nav-tab-settings', copy: C.settings(true), advance: 'click', when: (c) => bar(c) && admin(c) },
    { id: 'settings-member', target: 'nav-tab-settings', copy: C.settings(false), advance: 'click', when: (c) => bar(c) && !admin(c) },
  ]
  return { id: 'tour_app', steps }
}
