// Text on a solid accent fill (--color-accent-fill): the accent Button, the
// picked row in the command palette.
//
// The fill is only deep enough for --color-on-accent itself to read, so a
// second line on it (a hint, a path, a count) takes that same ink. The page's
// greys are made for the page, and a faded ink drops under 4.5:1. The line is
// quiet by its size and weight.

/** Put it on what holds the words: the quiet text tiers inside take the
 *  fill's ink. Not on a box with its own ground (an icon tile). */
export const ON_ACCENT_QUIET =
  '[--color-text-secondary:var(--color-on-accent)] [--color-text-muted:var(--color-on-accent)]'

/** A row picked with a solid accent: the fill, its ink, and an edge that
 *  stands out from the panel at 3:1. The fill alone doesn't in dark Glass
 *  (2.7:1), so the edge is the accent itself; a custom accent too close to the
 *  panel brings its own (--color-accent-edge), as on the accent Button. */
export const ACCENT_ROW =
  'bg-[var(--color-accent-fill)] text-[var(--color-on-accent)] [box-shadow:inset_0_0_0_1px_var(--color-accent-edge,var(--color-accent))]'
