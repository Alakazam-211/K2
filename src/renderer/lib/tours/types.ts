// Guided tours: the shape of a tour (plain data) and what a step may ask of
// the window it runs in.
//
// A tour circles real parts of the app, one step at a time, and moves on
// when the person does the real thing. Its content lives here in the app;
// the daemon keeps only how far each person got (`tour-client.ts`).
//
// A step points at an element by its `data-tour` id, never by a test id or
// a class: `data-tour` is the anchor contract (`target-walk.ts` checks
// every id a tour uses is on some component).

/** What the runner knows about the window when a tour starts, for `when`. */
export interface TourContext {
  /** Your role on the window's server, from `auth/whoami`. Null when the
   *  server didn't say (a Voice & Chat login, an older daemon, no answer). */
  role: 'owner' | 'admin' | 'member' | null
  /** The hosted web client (no native Browser, no server switcher). */
  web: boolean
  /** This window can switch servers (the desktop app's switcher). */
  multiHost: boolean
  /** The top bar shows the Mail tab (your role and the server's mail). */
  mail: boolean
  /** The Org Chart switch is on. */
  orgChart: boolean
  /** The top bar is the Home | Server bar (tours are written for it). */
  homeServerNav: boolean
  /** One server saved (no other server to switch to): the bar is one list,
   *  with no Home | Server toggle. The bar's own `oneServer` input
   *  (NavLeft, `navTabsInOrder`). */
  oneServer: boolean
  /** The window's server's lead agent is an admin agent (the switch row in
   *  its agent panel is on), read only for an Owner (`live.ts`
   *  `leadIsAdminAgent`); false for everyone else. */
  leadAdminAgent: boolean
}

/** How a step moves on.
 *  - `click`: the person clicks the circled element (the real click still
 *    happens; the tour only watches it).
 *  - `next`: nothing to click; the callout's Next moves on.
 *  - `until`: a condition the app can read (a store, an element) turns true.
 *  - `appearsThenGone`: an element matching the selector appears, then goes
 *    (a dialog the person opens, reads, and closes). */
export type StepAdvance =
  | 'click'
  | 'next'
  | { until: () => boolean }
  | { appearsThenGone: string }

export interface TourStep {
  /** Stable within its tour (tests, logs). */
  id: string
  /** The `data-tour` id of the element to circle. */
  target: string
  /** One or two sentences on what the part is for. The first sentence
   *  labels the callout. On a `click` step it ends by saying what to click. */
  copy: string
  advance: StepAdvance
  /** Leave the step out for this window when false. */
  when?: (ctx: TourContext) => boolean
  /** Restores context when a tour resumes at this step (a known opener).
   *  A first run never calls it: the person clicks. */
  before?: () => void
  /** A surface the step opens (a menu, a dialog), by selector: while it is
   *  up, its box joins the hole so it can be used. */
  opened?: string
  /** Closes what the step opened, for surfaces the tour can close (a
   *  ContextMenu, the server switcher). Called when the tour moves on. */
  close?: () => void
  /** The one-line bar's sentence while the step's own surface is open
   *  ("Choose Thread to go on."). Default: `TOUR_UI_COPY.closeToGoOn`. */
  compact?: string
}

export interface Tour {
  /** The daemon's tour id (`POST /cli/first-run/tour {tour}`). */
  id: string
  steps: TourStep[]
}

/** The runner's state. */
export type TourStatus = 'running' | 'paused' | 'stopped'
