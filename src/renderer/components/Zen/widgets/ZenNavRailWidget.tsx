// Rosson 2026-10-04 — Garden 1's thin left rail (`nav-rail` widget): four
// icon buttons, top to bottom, with the top bar's page names as tooltips.
// Each switches the Garden's view in this window, inside Zen (Zen stays
// on; the page under Zen never changes):
//
//   My Home   the Garden's own page: the texting view of your Homes;
//   Agents    the same texting view of this server's agents (focus groups);
//   Projects  Zen's Projects view (coming soon);
//   Tickets   Zen's Tickets view, with the top bar's waiting badge.
//
// 0.46.1 (thread-read-v1): Agents carries this person's Thread badge
// (unread + cards waiting; needs-you colour when a card waits) and
// Projects the project chats with something unread (`app.badges`).
//
// The view shown is the current item (`aria-current`). ZenPage draws a rail
// kind at the left edge of its column, outside the column's box. About
// 44px wide, icons only.
//
// Rosson 2026-10-06: a Garden file may put the rail in the top band
// (`[[widget]] slot = "top"`), right of the Garden switcher. There it draws
// as a ROW (`orientation`, default `row` in a band, `column` in a column):
// the same four icons side by side, sized for the band, with the same pill
// sliding sideways, the same current view and badges. Everything goes through the bridge
// (`app:navigate`: `app.open`, `app.current`, `app.subscribeCurrent`,
// `app.badges`, `app.subscribe`).
//
// Rosson 2026-10-04, "Option A": the current item sits on one liquid glass
// pill that springs from icon to icon when the view changes. The slide is
// Motion's shared layout (`layoutId`, scoped per rail so two rails never
// trade pills); the glass is plain CSS that WebKit draws (no SVG filters in
// `backdrop-filter`): a low-alpha accent tint over the surface, backdrop
// blur + saturate, a light rim, a top highlight, a soft shadow; the inside
// is flat (no sheen gradient, Rosson 2026-10-04). The rail under it is a shared Zen glass tile, like every
// other Zen tile. Colours are Zen tokens only. Reduced motion: no slide,
// the pill just appears on the new item. Reduced transparency: a solid
// tint, no blur, no sheen.
//
// Rosson 2026-10-16: the icons are K2's one set, style A3
// (`components/icons/K2Icons.tsx`, the top bar's page tabs): My Home
// `HomeIcon`, Agents `AgentsIcon`, Projects `ProjectsIcon`, Tickets
// `TicketsIcon`; 16px, 1.75 stroke, squared Lucide (ISC, NOTICE.md).

import { useEffect, useId, useState } from 'react'
import { LayoutGroup, motion, type Transition } from 'motion/react'
import { AgentsIcon, HomeIcon, ProjectsIcon, TicketsIcon, type K2IconProps } from '@/components/icons/K2Icons'
import { badgeText, PAGE_TAB_LABELS } from '@/components/TopBar/PageTabs'
import type { ZenAppBadges, ZenAppCountBadge, ZenAppPage } from '@/lib/zen/zen-app-nav'
import { ZEN_GLASS_PROPS } from '@/lib/zen/zen-glass'
import { ZEN_GLASS_PILL_PROPS } from '@/lib/zen/zen-materials'
import { REDUCED_MOTION_QUERY, zenMediaMatches } from '@/lib/zen/zen-theme'
import { zenRailOrientation } from '@/lib/zen/zen-rail-views'
import type { ZenWidgetProps } from '../zen-registry'
import { useTip } from '@/lib/tip'

/** The rail's width (CSS px). */
export const ZEN_NAV_RAIL_WIDTH_PX = 44
/** A row rail's height (CSS px): fits the top band (52px) beside the
 *  30px Garden switcher. */
export const ZEN_NAV_RAIL_ROW_HEIGHT_PX = 36

/** The pill's spring: quick, settles with a hint of give, no wobble. */
export const ZEN_NAV_PILL_SPRING: Transition = { type: 'spring', stiffness: 500, damping: 35, mass: 1 }

/** How the pill moves: a shared-layout spring, or (reduced motion) no
 *  shared layout at all, so it is simply drawn on the new item. */
export function zenNavPillMotion(
  reducedMotion: boolean,
  layoutId: string,
): { mode: 'spring' | 'instant'; layoutId: string | undefined; transition: Transition } {
  return reducedMotion
    ? { mode: 'instant', layoutId: undefined, transition: { duration: 0 } }
    : { mode: 'spring', layoutId, transition: ZEN_NAV_PILL_SPRING }
}

// Glass recipe. Light: a white rim + bright top highlight; dark: both
// dimmer, and a deeper shadow. Every colour comes from a Zen token or plain
// white/black at low alpha, so each Zen theme tints it.
const PILL_TINT = 'color-mix(in srgb, var(--zen-accent) 16%, color-mix(in srgb, var(--zen-surface-raised) 52%, transparent))'

/** The rail's styles: the glass pill and the hover glow. The rail itself is
 *  a shared Zen glass tile (`data-zen-glass`, `lib/zen/zen-glass.ts`). */
export const ZEN_NAV_RAIL_CSS = `
[data-zen-root] [data-zen-widget="nav-rail"] {
  --zen-nav-pill-tint: ${PILL_TINT};
  --zen-nav-pill-rim: color-mix(in srgb, var(--zen-accent) 22%, rgb(255 255 255 / 0.62));
  --zen-nav-pill-highlight: rgb(255 255 255 / 0.75);
  --zen-nav-pill-shadow: 0 1px 2px rgb(0 0 0 / 0.06), 0 4px 12px color-mix(in srgb, var(--zen-accent) 18%, transparent);
}
[data-zen-root][data-zen-scheme="dark"] [data-zen-widget="nav-rail"] {
  --zen-nav-pill-tint: color-mix(in srgb, var(--zen-accent) 22%, color-mix(in srgb, var(--zen-surface-raised) 48%, transparent));
  --zen-nav-pill-rim: color-mix(in srgb, var(--zen-accent) 26%, rgb(255 255 255 / 0.16));
  --zen-nav-pill-highlight: rgb(255 255 255 / 0.22);
  --zen-nav-pill-shadow: 0 1px 2px rgb(0 0 0 / 0.35), 0 6px 16px rgb(0 0 0 / 0.30);
}
[data-zen-root] [data-zen-nav-pill] {
  background: var(--zen-nav-pill-tint); /* flat inside; no sheen gradient (Rosson 2026-10-04) */
  -webkit-backdrop-filter: none; /* no blur: stale WebKit layers after a theme switch */
  backdrop-filter: none;
  border: 1px solid var(--zen-nav-pill-rim);
}
[data-zen-root] [data-zen-nav] { transition: color 160ms ease, background-color 160ms ease, box-shadow 160ms ease; }
[data-zen-root] [data-zen-nav]:not([aria-current]):hover {
  color: var(--zen-text);
  background: color-mix(in srgb, var(--zen-accent) 9%, transparent);
  box-shadow: 0 0 10px color-mix(in srgb, var(--zen-accent) 16%, transparent);
}
[data-zen-root] [data-zen-nav]:focus-visible { outline: 2px solid color-mix(in srgb, var(--zen-accent) 60%, transparent); outline-offset: 1px; }
@media (prefers-reduced-motion: reduce) {
  [data-zen-root] [data-zen-nav] { transition: none; }
}
@media (prefers-reduced-transparency: reduce) {
  [data-zen-root] [data-zen-nav-pill] {
    background: color-mix(in srgb, var(--zen-accent) 14%, var(--zen-surface-raised));
    -webkit-backdrop-filter: none;
    backdrop-filter: none;
    border-color: color-mix(in srgb, var(--zen-accent) 30%, var(--zen-border));
  }
}
`

interface RailItem {
  page: ZenAppPage
  name: string
  title: string
  Icon: (props: K2IconProps) => React.JSX.Element
}

export const ZEN_NAV_RAIL_ITEMS: readonly RailItem[] = [
  { page: 'home', name: PAGE_TAB_LABELS.home.name, title: `${PAGE_TAB_LABELS.home.name} — the texting view of your groups`, Icon: HomeIcon },
  { page: 'agents', name: PAGE_TAB_LABELS.agents.name, title: `${PAGE_TAB_LABELS.agents.name} — this server’s agents, in Zen`, Icon: AgentsIcon },
  { page: 'projects', name: PAGE_TAB_LABELS.projects.name, title: `${PAGE_TAB_LABELS.projects.name} — in Zen`, Icon: ProjectsIcon },
  { page: 'tickets', name: PAGE_TAB_LABELS.feedback.name, title: `${PAGE_TAB_LABELS.feedback.title}, in Zen`, Icon: TicketsIcon },
]

function useBadges(bridge: ZenWidgetProps['bridge']): ZenAppBadges {
  const [badges, setBadges] = useState<ZenAppBadges>(() => bridge.call('app.badges') as ZenAppBadges)
  useEffect(() => {
    setBadges(bridge.call('app.badges') as ZenAppBadges)
    const off = bridge.call('app.subscribe', (next: ZenAppBadges) => setBadges(next))
    if (typeof off !== 'function') throw new Error('zen: app.subscribe returned no unsubscribe')
    return off as () => void
  }, [bridge])
  return badges
}

/** The view this window's Garden shows, live (`app.current`). */
function useCurrentView(bridge: ZenWidgetProps['bridge']): ZenAppPage {
  const [view, setView] = useState<ZenAppPage>(() => bridge.call('app.current') as ZenAppPage)
  useEffect(() => {
    setView(bridge.call('app.current') as ZenAppPage)
    const off = bridge.call('app.subscribeCurrent', (next: ZenAppPage) => setView(next))
    if (typeof off !== 'function') throw new Error('zen: app.subscribeCurrent returned no unsubscribe')
    return off as () => void
  }, [bridge])
  return view
}

/** `prefers-reduced-motion`, live. */
function useReducedMotion(): boolean {
  const [on, setOn] = useState(() => zenMediaMatches(REDUCED_MOTION_QUERY))
  useEffect(() => {
    if (typeof window === 'undefined' || typeof window.matchMedia !== 'function') return
    const mq = window.matchMedia(REDUCED_MOTION_QUERY)
    const sync = (): void => setOn(mq.matches)
    sync()
    mq.addEventListener?.('change', sync)
    return () => mq.removeEventListener?.('change', sync)
  }, [])
  return on
}

/** The glass pill behind the current icon. One per rail. */
function SelectionPill({ scope, reducedMotion }: { scope: string; reducedMotion: boolean }): React.JSX.Element {
  const m = zenNavPillMotion(reducedMotion, 'zen-nav-pill')
  return (
    <motion.div
      aria-hidden
      data-zen-nav-pill=""
      data-zen-nav-pill-motion={m.mode}
      data-zen-nav-pill-scope={scope}
      layoutId={m.layoutId}
      transition={m.transition}
      initial={false}
      style={{
        position: 'absolute',
        inset: 0,
        zIndex: 0,
        borderRadius: 'calc(var(--zen-radius) - 4px)',
        boxShadow: 'inset 0 1px 0 var(--zen-nav-pill-highlight), inset 0 -1px 0 rgb(255 255 255 / 0.06), var(--zen-nav-pill-shadow)',
        pointerEvents: 'none',
      }}
    />
  )
}

/** 0.46.1: an unread count on Agents or Projects ("99+" past 99). */
function CountBadge({ badge, page }: { badge: ZenAppCountBadge | undefined; page: 'agents' | 'projects' }): React.JSX.Element | null {
  const tip = useTip()
  if (!badge || !(badge.badge > 0)) return null
  const text = badge.badge > 99 ? '99+' : String(badge.badge)
  const title =
    page === 'agents'
      ? `${badge.badge} unread or waiting in your Threads${badge.waiting ? ' (a card waits on you)' : ''}`
      : `${badge.badge} project chat${badge.badge === 1 ? '' : 's'} with something unread`
  return (
    <span
      data-zen-nav-count={page}
      data-waiting={badge.waiting ? 'true' : 'false'}
      title={tip(title)}
      className="absolute flex items-center justify-center"
      style={{
        zIndex: 2,
        top: -2,
        right: -2,
        minWidth: 14,
        height: 14,
        padding: '0 3px',
        borderRadius: 999,
        fontSize: 8,
        fontWeight: 700,
        background: badge.waiting ? 'var(--zen-needs-you)' : 'var(--zen-accent)',
        color: 'var(--zen-accent-text)',
      }}
    >
      {text}
    </span>
  )
}

export function ZenNavRailWidget({ bridge, decl }: ZenWidgetProps): React.JSX.Element {
  const tip = useTip()
  const badges = useBadges(bridge)
  const view = useCurrentView(bridge)
  const reducedMotion = useReducedMotion()
  const tickets = badgeText(badges.tickets.badge)
  // Scope the shared layout to this rail: two rails (or a remount next to
  // the old one) never animate each other's pill.
  const scope = `zen-nav-rail-${decl.id}-${useId()}`
  const orientation = zenRailOrientation(decl)
  const row = orientation === 'row'
  const button = row ? 30 : 32
  return (
    <LayoutGroup id={scope}>
      <nav
        aria-label="Pages"
        aria-orientation={row ? 'horizontal' : 'vertical'}
        data-zen-widget="nav-rail"
        data-zen-widget-id={decl.id}
        data-zen-nav-orientation={orientation}
        {...ZEN_GLASS_PROPS}
        {...ZEN_GLASS_PILL_PROPS}
        className={`flex flex-shrink-0 items-center ${row ? 'flex-row' : 'flex-col'}`}
        style={
          row
            ? { height: ZEN_NAV_RAIL_ROW_HEIGHT_PX, padding: '0 3px', gap: 4, borderRadius: 'var(--zen-radius)' }
            : { width: ZEN_NAV_RAIL_WIDTH_PX, padding: '6px 0', gap: 4, borderRadius: 'var(--zen-radius)' }
        }
      >
        <style data-zen-nav-rail-glass="">{ZEN_NAV_RAIL_CSS}</style>
        {ZEN_NAV_RAIL_ITEMS.map(({ page, name, title, Icon }) => {
          const current = page === view
          return (
            <button
              key={page}
              type="button"
              aria-label={name}
              aria-current={current ? 'page' : undefined}
              title={tip(title)}
              data-zen-nav={page}
              onClick={() => {
                if (current) return
                try {
                  bridge.call('app.open', page)
                } catch (err) {
                  console.warn(`[zen] open ${page} failed:`, err)
                }
              }}
              className={`no-drag relative flex items-center justify-center ${current ? 'cursor-default' : 'cursor-pointer'}`}
              style={{
                width: button,
                height: button,
                flexShrink: 0,
                borderRadius: 'calc(var(--zen-radius) - 4px)',
                color: current ? 'var(--zen-accent)' : 'var(--zen-text-muted)',
              }}
            >
              {current && <SelectionPill scope={scope} reducedMotion={reducedMotion} />}
              <span className="relative flex items-center justify-center" style={{ zIndex: 1 }}>
                <Icon />
              </span>
              {(page === 'agents' || page === 'projects') && <CountBadge badge={badges[page]} page={page} />}
              {page === 'tickets' && tickets !== null && (
                <span
                  data-zen-nav-badge=""
                  data-stale={badges.tickets.stale ? 'true' : 'false'}
                  title={tip(badges.tickets.title)}
                  className="absolute flex items-center justify-center"
                  style={{
                    zIndex: 2,
                    top: -2,
                    right: -2,
                    minWidth: 14,
                    height: 14,
                    padding: '0 3px',
                    borderRadius: 999,
                    fontSize: 8,
                    fontWeight: 700,
                    background: 'var(--zen-working)',
                    color: 'var(--zen-accent-text)',
                    opacity: badges.tickets.stale ? 0.5 : 1,
                  }}
                >
                  {tickets}
                </span>
              )}
            </button>
          )
        })}
      </nav>
    </LayoutGroup>
  )
}
