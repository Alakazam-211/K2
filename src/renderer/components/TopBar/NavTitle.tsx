// The Home | Server bar's centre title, the same on every bar: plain
// breadcrumb text that starts with the server, "[icon] Studio / atlas /
// living-room" (no chip, no pill). On a page bar it ends with the page:
// "[icon] Studio / Projects".
//
// It sits at the bar's centre (nav-home-server.css). Only the middle crumb
// shortens; when the bar is too tight for the whole title to clear both
// clusters, the title goes, as it does at 800 px.

import { useLayoutEffect, useRef, type ReactNode } from 'react'
import { MonitorIcon, ServerIcon } from '@/components/icons/K2Icons'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { navServerTint } from './NavModeToggle'
import { savedHostForKey } from '@/lib/host-key'

/** Room kept between the title and either cluster, in CSS px. */
const CLEAR_PX = 8

/** The window's server (or `host`: the one a sign-in is for): its icon in
 *  its colour, then its name. */
export function NavServerCrumb({ host }: { host?: ConnectHost } = {}): React.JSX.Element {
  const windowHost = useConnectHostStore((s) => s.activeHost)
  const active = host ?? windowHost
  const local = active === 'local'
  const label = local ? LOCAL_SCOPE_LABEL : active.label
  const tint = navServerTint(local ? 'local' : active.id)
  return (
    <span data-testid="top-bar-title-server" className="flex shrink-0 items-center gap-1.5 text-[var(--color-text-secondary)]">
      <span className="flex shrink-0" style={{ color: tint }} aria-hidden>
        {local ? <MonitorIcon size={13} /> : <ServerIcon size={13} />}
      </span>
      <span className="max-w-[160px] truncate" data-testid="top-bar-title-server-name">
        {label}
      </span>
    </span>
  )
}

/** Any server by its Home host key: this computer, a saved server (as
 *  `NavServerCrumb` draws it), or a name only for one not saved here. */
export function NavHostCrumb({ hostKey, label }: { hostKey: string; label: string }): React.JSX.Element {
  const saved = useConnectHostStore((s) => (hostKey === 'local' ? null : savedHostForKey(s.hosts, hostKey)))
  if (saved) return <NavServerCrumb host={saved} />
  const local = hostKey === 'local'
  return (
    <span data-testid="top-bar-title-server" className="flex shrink-0 items-center gap-1.5 text-[var(--color-text-secondary)]">
      <span className="flex shrink-0" style={{ color: local ? navServerTint('local') : undefined }} aria-hidden>
        {local ? <MonitorIcon size={13} /> : <ServerIcon size={13} />}
      </span>
      <span className="max-w-[160px] truncate" data-testid="top-bar-title-server-name">
        {local ? LOCAL_SCOPE_LABEL : label}
      </span>
    </span>
  )
}

export function NavSlash(): React.JSX.Element {
  return <span className="shrink-0 text-[var(--color-text-muted)]">/</span>
}

/** Hide the title while it would touch either cluster. */
function useClearOfClusters(ref: React.RefObject<HTMLDivElement | null>): void {
  useLayoutEffect(() => {
    const el = ref.current
    const bar = el?.closest<HTMLElement>('[data-chrome="bar"]')
    if (!el || !bar) return
    const run = (): void => {
      el.removeAttribute('data-nav-title-hidden')
      const t = el.getBoundingClientRect()
      if (t.width <= 0) return
      const left = bar.firstElementChild
      const right = bar.lastElementChild
      let leftEnd = -Infinity
      for (const c of Array.from(left?.children ?? [])) {
        // A swap's fading copy of the old group (nav-swap-motion.ts) isn't the bar.
        if (c === el || c.contains(el) || c.hasAttribute('data-nav-ghost')) continue
        const r = c.getBoundingClientRect()
        if (r.width > 0) leftEnd = Math.max(leftEnd, r.right)
      }
      const rightStart = right && right !== left && right !== el ? right.getBoundingClientRect().left : Infinity
      if (t.left < leftEnd + CLEAR_PX || t.right > rightStart - CLEAR_PX) el.setAttribute('data-nav-title-hidden', '')
    }
    run()
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(run)
    ro.observe(bar)
    // The left cluster itself too: a piece that mounts after this ran (the
    // people, when someone arrives) widens it, and nothing else here would
    // see the new piece. One more box in the same observer: it reports only
    // when the cluster's size changes, never every frame.
    if (bar.firstElementChild) ro.observe(bar.firstElementChild)
    for (const c of Array.from(bar.firstElementChild?.children ?? [])) ro.observe(c)
    return () => ro.disconnect()
  })
}

/**
 * `lead`: the server crumb (default: the window's server). `middle`: the crumb
 * that shortens (the agent). `leaf`: the last crumb (the workspace, or the
 * page's name).
 */
export default function NavTitle({
  lead,
  middle,
  leaf,
}: {
  lead?: ReactNode
  middle?: ReactNode
  leaf?: ReactNode
}): React.JSX.Element {
  const ref = useRef<HTMLDivElement>(null)
  useClearOfClusters(ref)
  return (
    <div ref={ref} data-nav-title="" data-testid="top-bar-title" className="flex min-w-0 items-center gap-1.5 px-2 text-xs">
      {lead ?? <NavServerCrumb />}
      {middle ? (
        <>
          <NavSlash />
          <span className="min-w-0 truncate text-[var(--color-text-secondary)]" data-testid="top-bar-title-agent">
            {middle}
          </span>
        </>
      ) : null}
      {leaf ? (
        <>
          <NavSlash />
          <span className="max-w-[200px] shrink-0 truncate font-medium text-[var(--color-text-primary)]" data-testid="top-bar-title-branch">
            {leaf}
          </span>
        </>
      ) : null}
    </div>
  )
}
