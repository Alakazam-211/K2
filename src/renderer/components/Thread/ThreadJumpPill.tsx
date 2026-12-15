// The Thread's "Jump to bottom" pill (matching K2
// Companion's phone pill).
//
// One element, centred over the bottom of the message list, a little above
// the message box:
//   - scrolled up, nothing new: "Jump to bottom ↓" (the quiet surface);
//   - messages from others arrived while scrolled up: "New message ↓", then
//     "N new messages ↓" (the accent treatment);
//   - the person sent while scrolled up (a send doesn't move the list):
//     "Sent ↓" (quiet).
// Where it floats ("match mobile"): THREAD_JUMP_PILL_GAP
// above whatever is topmost on the message box, the activity bar while it
// stands there, else the box itself. The Thread column measures both and
// writes them on the pill itself (ThreadDockContext), as its own `bottom`
// (the box's top: a growing draft moves the pill at once, as the box grows)
// and `translate` (up by what stands on the box: the bar, chips). The lift
// moves with the bar's own slide, its length and curve (ZenActivityDrawer),
// so the two travel as one; THREAD_DOCK_EASE_VAR is the curve of the move
// under way. Outside a column it sits the gap above `bottom`.
//
// WebKit (18 and 26) can keep an element's old style when one of its
// transitions ends and nothing else restyles it: the pill fell back under the
// bar after rising with it. The pill restyles itself (THREAD_JUMP_SETTLE_VAR)
// as each of its own transitions ends; it is the only element that changes,
// so the Thread still doesn't restyle when the bar moves. Its fade in and out
// are animations that fill both ways (`k2-jump-in`, `k2-jump-out`): the first
// time after the page opened, a fade-in transition blinked out at its end, and
// WebKit starts no transition on what an animation held. The fade-out runs
// only once the pill has been shown (`data-was-shown`), so nothing flashes as
// the page opens.
//
// A click goes to the bottom (smoothly; a jump under reduced motion). At
// the bottom the pill fades out and the count resets (the list decides,
// `shown` and the words come in as props).
//
// The width animates between the two measured widths of its words (220ms,
// the phone's ease) while `k2-jump-pill--animating` is on; reduced motion:
// the words swap and the width jumps. A polite live region says "N new
// messages" once per count change.
//
// Colours come from the `--zen-*` variables, so the desktop Thread (which
// maps them to the app's Style, THREAD_ZEN_DESKTOP_TOKENS) and any Garden
// that draws it each keep their own look. They ride variables (`--jump-*`),
// never inline paint, so the Style's own rules can take over.
//
// Glass ("the same glass theme that mobile has"): K2
// Companion's JumpPill. The shared Frost material (data-material="frost":
// the phone's .zen-glass, 10% white over a 28px blur at 180%, a 0.5px rim,
// a 1px light catch), a full pill, 13px words 32px tall with 14px sides, a
// "↓" glyph, and the same quiet pill for every state (the phone has no
// accent one). It rises 6px from 96% over 220ms and fades out in 140ms, as
// the phone's does. Two changes keep it readable over the messages, where
// the phone's frost alone drops white words to 3:1 over your blue bubble
// and 1:1 over a white picture: its fill sits over a dark scrim (invisible
// on the dark canvas, so it looks the same there), and its rim is a little
// brighter (3:1 on the canvas). Light Glass, which the phone hasn't got,
// takes Veil's light frost with dark words. The tokens are `--k2-jump-*`
// (globals.css). Terminal: a chamfered small control.

import { createContext, useCallback, useContext, useEffect, useLayoutEffect, useRef, useState, type CSSProperties, type JSX } from 'react'
import { ArrowDownIcon } from '@/components/icons/K2Icons'
import { ZEN_DRAWER_EASE_IN, ZEN_DRAWER_MS } from '@/components/Zen/widgets/ZenActivityDrawer'
import { CHAMFER_SCOPE, CHAMFER_CUT, chamferVars } from './chamfer'

/** The pill's own attribute (the CSS hook). */
export const THREAD_JUMP_PILL_ATTR = 'data-thread-jump-pill'
/** On while the width animates between two words. */
export const THREAD_JUMP_PILL_ANIMATING = 'k2-jump-pill--animating'
/** The width animation (K2 Companion's): 220ms. The ease is the Style's
 *  standard ease, which in Glass is the phone's cubic-bezier(0.22, 1, 0.36, 1). */
export const THREAD_JUMP_PILL_WIDTH_MS = 220
/** Space (px) between the pill and what is topmost on the message box (the
 *  activity bar, else the box), or the list's foot. K2 Companion's 8px
 *  (ThreadPane: the pill row's `bottom: 8 + drawerCover`), which is also the
 *  message bar's own top padding. */
export const THREAD_JUMP_PILL_GAP = 8
/** The curve of the move under way: the bar's slide in or out. */
export const THREAD_DOCK_EASE_VAR = '--thread-dock-ease'
/** Changed on the pill as one of its own transitions ends: read by nothing,
 *  it only makes the engine work out the pill's style once more. */
export const THREAD_JUMP_SETTLE_VAR = '--thread-jump-settle'

/** Restyles the pill once (THREAD_JUMP_SETTLE_VAR): see the note above. */
export function settleJumpPill(pill: HTMLElement): void {
  pill.style.setProperty(THREAD_JUMP_SETTLE_VAR, pill.style.getPropertyValue(THREAD_JUMP_SETTLE_VAR) === '1' ? '0' : '1')
}
/** The Thread column's line to its pill: the pill hands itself over as it
 *  mounts, and gets the dock's variables on its own element, then and with
 *  every measure (SessionView/threadDock). On the pill and not on the
 *  column: a variable set there is inherited by every message, so each move
 *  would work out the whole Thread's styles again. Null outside a column. */
export interface ThreadDockRider {
  /** Returns what lets go of it. */
  attach: (pill: HTMLElement) => () => void
}
export const ThreadDockContext = createContext<ThreadDockRider | null>(null)
/** The pill's own fallback for the box's top (its `bottom` prop). */
const BASE_VAR = '--thread-jump-base'
/** Within this many px of the bottom the list counts as at the bottom. */
export const THREAD_JUMP_BOTTOM_PX = 32

/** What the pill says, and its accessible name (the same words). */
export function threadJumpPillWords(unseen: number, sent: boolean): { text: string; label: string; accent: boolean } {
  if (unseen === 1) return { text: 'New message', label: 'New message, jump to bottom', accent: true }
  if (unseen > 1) return { text: `${unseen} new messages`, label: `${unseen} new messages, jump to bottom`, accent: true }
  if (sent) return { text: 'Sent', label: 'Sent, jump to bottom', accent: false }
  return { text: 'Jump to bottom', label: 'Jump to bottom', accent: false }
}

/** What the live region says for a count (nothing at 0). */
export function threadJumpAnnouncement(unseen: number): string {
  if (unseen <= 0) return ''
  return unseen === 1 ? '1 new message' : `${unseen} new messages`
}

const P = `[${THREAD_JUMP_PILL_ATTR}]`
const FADE = 'var(--motion-duration-fast, 140ms) var(--motion-ease-standard, ease-out)'
const WIDTH = `${THREAD_JUMP_PILL_WIDTH_MS}ms var(--motion-ease-standard, cubic-bezier(0.22, 1, 0.36, 1))`
const RING = 'var(--zen-focus-ring, var(--zen-accent))'
/** Rides the activity bar: its slide's length and curve. */
const RIDE = `translate ${ZEN_DRAWER_MS}ms var(${THREAD_DOCK_EASE_VAR}, ${ZEN_DRAWER_EASE_IN})`
/** The desktop Thread under Glass (a Garden draws its own pill). */
const GLASS = 'html[data-style="glass"] [data-k2-thread-zen]'
/** …with its Frost on (not the tile fallback for reduced transparency). The
 *  `[data-material]` outranks the shared Frost rules (the 1x rim too). */
const FROST = `html[data-style="glass"]:not([data-frost="tile"]) [data-k2-thread-zen] ${P}[data-material="frost"]`
/** The phone's entrance (`zen-pill-in`) and its tap fade-out. */
const ENTER = `${THREAD_JUMP_PILL_WIDTH_MS}ms var(--motion-ease-standard, cubic-bezier(0.22, 1, 0.36, 1))`
const LEAVE_MS = 140
const LEAVE = `${LEAVE_MS}ms ease-out`

/** The pill's rules (in ThreadZenStyles). Terminal paints from the
 *  `--jump-*` variables through its chamfer layers; Glass takes the shared
 *  Frost (styles/glass/overrides.css) and the `--k2-jump-*` tokens. */
export const THREAD_JUMP_PILL_CSS = `
${P} { left: 50%; bottom: calc(var(${BASE_VAR}, 0px) + ${THREAD_JUMP_PILL_GAP}px); translate: 0 0; z-index: 3; display: inline-flex; max-width: calc(100% - 2 * var(--zen-gap, 12px)); align-items: center; margin: 0; padding: 0; border-radius: var(--zen-pill-radius, 999px); background: var(--jump-fill); border: 1px solid var(--jump-edge); color: var(--jump-ink); font: inherit; font-size: var(--zen-type-sm, 0.8em); line-height: 16px; white-space: nowrap; cursor: pointer; opacity: 0; visibility: hidden; pointer-events: none; transform: translate(-50%, 6px); transition: opacity ${FADE}, transform ${FADE}, ${RIDE}, visibility 0s linear var(--motion-duration-fast, 140ms); }
${P}[data-shown] { opacity: 1; visibility: visible; pointer-events: auto; transform: translate(-50%, 0); transition: ${RIDE}, visibility 0s; animation: k2-jump-in ${FADE} both; }
${P}[data-was-shown]:not([data-shown]) { animation: k2-jump-out ${FADE} both; }
@keyframes k2-jump-in { from { opacity: 0; transform: translate(-50%, 6px); } to { opacity: 1; transform: translate(-50%, 0); } }
@keyframes k2-jump-out { from { opacity: 1; transform: translate(-50%, 0); } to { opacity: 0; transform: translate(-50%, 6px); } }
@keyframes k2-jump-in-glass { from { opacity: 0; transform: translate(-50%, 6px) scale(0.96); } to { opacity: 1; transform: translate(-50%, 0) scale(1); } }
@keyframes k2-jump-out-glass { from { opacity: 1; transform: translate(-50%, 0) scale(1); } to { opacity: 0; transform: translate(-50%, 0) scale(1); } }
${P} [data-jump-clip] { display: block; overflow: hidden; max-width: 100%; }
${P} [data-jump-inner] { display: inline-flex; align-items: center; gap: 6px; width: max-content; padding: 4px 10px 4px 12px; }
${P} [data-jump-glyph] { display: none; }
${P}.${THREAD_JUMP_PILL_ANIMATING} [data-jump-clip] { transition: width ${WIDTH}; }
${GLASS} ${P} { min-height: var(--k2-jump-h); color: var(--k2-jump-ink); font-size: var(--k2-jump-type); font-weight: 400; transform: translate(-50%, 6px) scale(0.96); transition: opacity ${LEAVE}, ${RIDE}, transform 0s linear ${LEAVE_MS}ms, visibility 0s linear ${LEAVE_MS}ms; }
${GLASS} ${P}[data-shown] { transform: translate(-50%, 0) scale(1); transition: ${RIDE}, visibility 0s; animation: k2-jump-in-glass ${ENTER} both; }
${GLASS} ${P}[data-was-shown]:not([data-shown]) { animation: k2-jump-out-glass ${LEAVE} both; }
${GLASS} ${P} [data-jump-inner] { gap: 0.25em; padding: 0 var(--k2-jump-pad); }
${GLASS} ${P} [data-jump-glyph] { display: inline; }
${GLASS} ${P} [data-k2-icon] { display: none; }
${FROST} { background: linear-gradient(var(--k2-jump-tint) 0 0), var(--k2-jump-scrim); border-color: var(--k2-jump-edge); }
${P}:focus-visible { outline: 2px solid ${RING}; outline-offset: 2px; }
${CHAMFER_SCOPE} ${P}[data-chamfer]:focus-visible { outline: none; --ch-edge: ${RING} !important; --ch-bw: 2px !important; }
@media (prefers-reduced-motion: reduce) {
  ${P}, ${P}[data-shown], ${P}.${THREAD_JUMP_PILL_ANIMATING} [data-jump-clip] { transition: none !important; }
  ${P}[data-shown], ${P}[data-was-shown] { animation: none !important; }
}
`

export interface ThreadJumpPillProps {
  /** Scrolled up from the bottom (and something to jump to). */
  shown: boolean
  /** Messages from others that arrived while scrolled up. */
  unseen: number
  /** The person sent while scrolled up. */
  sent: boolean
  reducedMotion: boolean
  /** Go to the bottom. */
  onJump: () => void
  /** px from the list frame's bottom to the message bar's top, when no
   *  Thread column says where the box is (the column's own `bottom` wins). */
  bottom: number
}

/** The fallback for a `transitionend` that never comes (hidden mid-way). */
const ANIMATION_SLACK_MS = 80

export function ThreadJumpPill({ shown, unseen, sent, reducedMotion, onJump, bottom }: ThreadJumpPillProps): JSX.Element {
  const { text, label, accent } = threadJumpPillWords(unseen, sent)
  const pillRef = useRef<HTMLButtonElement | null>(null)
  const innerRef = useRef<HTMLSpanElement | null>(null)
  const [width, setWidth] = useState<number | null>(null)
  const [animating, setAnimating] = useState(false)
  const lastText = useRef(text)
  const shownRef = useRef(shown)
  shownRef.current = shown
  /** Shown at least once: only then does hiding fade it out. */
  const wasShown = useRef(false)
  if (shown) wasShown.current = true

  const measure = useCallback((): number | null => {
    const el = innerRef.current
    if (!el) return null
    return Math.ceil(el.getBoundingClientRect().width)
  }, [])

  // Before the first measure below, so the pill starts where the dock is.
  const dock = useContext(ThreadDockContext)
  useLayoutEffect(() => (pillRef.current ? dock?.attach(pillRef.current) : undefined), [dock])

  // New words: measure them before paint; animate from the old width while
  // the pill is on screen (never under reduced motion).
  useLayoutEffect(() => {
    const next = measure()
    if (lastText.current !== text) {
      lastText.current = text
      if (!reducedMotion && shownRef.current && width !== null) setAnimating(true)
    }
    if (next !== null) setWidth(next)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [text, measure, reducedMotion])

  // The font changed size (the Thread's text size): the new width, at once.
  useEffect(() => {
    const el = innerRef.current
    if (!el || typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(() => {
      const next = measure()
      if (next !== null) setWidth((w) => (w === next ? w : next))
    })
    ro.observe(el)
    return () => ro.disconnect()
  }, [measure])

  useEffect(() => {
    if (!animating) return
    const id = setTimeout(() => setAnimating(false), THREAD_JUMP_PILL_WIDTH_MS + ANIMATION_SLACK_MS)
    return () => clearTimeout(id)
  }, [animating, width])

  useEffect(() => {
    if (reducedMotion) setAnimating(false)
  }, [reducedMotion])

  const fill = accent ? 'var(--zen-accent-fill, var(--zen-accent))' : 'var(--zen-surface-raised)'
  const edge = accent ? fill : 'var(--zen-control-edge, var(--zen-border))'
  const style: CSSProperties = {
    // Inline: Terminal's chamfer rule makes a cut element `relative`.
    position: 'absolute',
    // Paint as variables, never inline paint, so Glass's Frost can take over.
    ...({
      [BASE_VAR]: `${bottom}px`,
      '--jump-fill': fill,
      '--jump-edge': edge,
      '--jump-ink': accent ? 'var(--zen-accent-text)' : 'var(--zen-text)',
    } as CSSProperties),
    // Terminal Style: a small control's cut, its edge drawn by the layers.
    ...chamferVars({ cut: CHAMFER_CUT.button, fill, edge, border: 1 }),
  }
  const announce = threadJumpAnnouncement(unseen)

  return (
    <>
      <button
        ref={pillRef}
        type="button"
        {...{ [THREAD_JUMP_PILL_ATTR]: '' }}
        data-testid="thread-jump-pill"
        data-shown={shown ? '' : undefined}
        data-was-shown={wasShown.current ? '' : undefined}
        data-accent={accent ? '' : undefined}
        data-material="frost"
        data-frost-shape="pill"
        data-chamfer=""
        className={animating ? THREAD_JUMP_PILL_ANIMATING : undefined}
        aria-label={label}
        aria-hidden={shown ? undefined : true}
        tabIndex={shown ? 0 : -1}
        style={style}
        onClick={onJump}
        onTransitionEnd={(e) => {
          if (e.target === e.currentTarget) settleJumpPill(e.currentTarget)
        }}
      >
        <span
          data-jump-clip=""
          style={width !== null ? { width } : undefined}
          onTransitionEnd={(e) => {
            if (e.propertyName === 'width') setAnimating(false)
          }}
        >
          <span ref={innerRef} data-jump-inner="">
            <span data-jump-text="">{text}</span>
            {/* Glass: the phone's glyph, in the words' own font. Terminal: the icon. */}
            <span data-jump-glyph="" aria-hidden="true">
              ↓
            </span>
            <ArrowDownIcon size={14} />
          </span>
        </span>
      </button>
      <span className="sr-only" aria-live="polite" aria-atomic="true" data-testid="thread-jump-live">
        {announce}
      </span>
    </>
  )
}
