// The Home | Server bar while a server swap connects (GateChrome draws it in
// place of its footprints, only with the bar's switch on). It is the real
// bar, pending:
//
//   - the toggle, both cards, the Server card in the picked server's colour
//     and icon; it does nothing until the server is up;
//   - the server picker, live, so the person can go back;
//   - the tabs the window will land on, from NavLeft's own list, dimmed and
//     inert, the landing tab selected;
//   - the centre title, "[icon] <server> · Connecting…";
//   - on the right, Help, Feedback and the profile, inert (each opens
//     something on the new server), after the room the new server's own
//     tools (voice, usage, timer, Keep awake) took on the bar before.
//
// Everything sits where the connected bar puts it, so nothing moves when the
// app arrives; its tabs then fade up from this look (pending-bar.ts).
//
// The sign-in page for a server the window is moving to draws the same bar
// for that server (`host`), titled "[icon] <server> · Sign in", so the bar
// doesn't drop to its footprints between connecting and signing in.

import { useLayoutEffect, useRef } from 'react'
import { FeedbackIcon, HelpIcon, TOP_BAR_ICON_REST_CLASS } from '@/components/icons/K2Icons'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { usePageViewStore } from '@/stores/page-view'
import { useSettingsStore } from '@/stores/settings'
import { modeForSpot, useNavModeStore, type NavSpot } from '@/stores/nav-mode'
import { openableHosts } from '@/lib/voice-chat-only'
import { LOCAL_SCOPE_LABEL } from '@/kessel/server-scope'
import { SEND_FEEDBACK_LABEL } from '@/lib/product-feedback'
import { PageTab } from './PageTab'
import { PAGE_TAB_ICON_PX, PAGE_TABS_CAPSULE_CLASS } from './PageTabs'
import { lastPageTabsShape } from './page-tabs-shape'
import { NAV_TAB_ICONS, navTabWords, navTabsInOrder } from './NavLeft'
import NavModeToggle from './NavModeToggle'
import NavTitle, { NavServerCrumb } from './NavTitle'
import ServerSwitcher from './ServerSwitcher'
import TopBarPipe from './TopBarPipe'
import { ProfileAvatarFace } from './ProfileAvatar'
import { navNeckStyle } from './top-bar-merge'
import { PENDING_TOOL_ATTR, lastBarToolsRoom, notePendingBarGone, watchServerSwaps } from './pending-bar'

watchServerSwaps()

/** The gate's word, as the connecting screen writes it. */
const CONNECTING = 'Connecting…'
/** The sign-in page's word, as the recovery banner's button writes it. */
const SIGN_IN = 'Sign in'

const noop = (): void => {}

/** Where the window lands and which tabs it shows, as NavLeft works it out. */
function usePendingNav(): {
  spot: NavSpot
  mode: 'home' | 'server'
  oneServer: boolean
} {
  const page = usePageViewStore((s) => s.page)
  const settingsOpen = useSettingsStore((s) => s.settingsOpen)
  const pending = useNavModeStore((s) => s.pending)
  const storedMode = useNavModeStore((s) => s.mode)
  const oneServer = useConnectHostStore((s) => openableHosts(s.hosts).length === 0)
  const spot: NavSpot = pending ?? (settingsOpen ? 'settings' : page)
  return { spot, mode: modeForSpot(spot, storedMode), oneServer }
}

/** The left cluster after the logo: toggle, picker, tabs. `host`: the server
 *  a sign-in is for (default: the window's server). */
export function PendingNavLeft({ host }: { host?: ConnectHost } = {}): React.JSX.Element {
  const { spot, mode, oneServer } = usePendingNav()
  const windowHost = useConnectHostStore((s) => s.activeHost)
  const activeHost = host ?? windowHost
  const local = activeHost === 'local'
  // Mail and Org aren't known until the server answers: the last bar's.
  const tabs = navTabsInOrder(mode, oneServer, lastPageTabsShape())
  const homeNow = !oneServer && mode === 'home'
  useLayoutEffect(() => notePendingBarGone, [])
  return (
    <>
      {!oneServer && (
        <NavModeToggle
          pending
          mode={mode}
          hostKey={local ? 'local' : activeHost.id}
          serverLabel={local ? LOCAL_SCOPE_LABEL : activeHost.label}
          local={local}
        />
      )}
      <ServerSwitcher standalone triggerHidden={homeNow} />
      <div
        data-material="frost"
        data-frost-shape="pill"
        data-page-tabs=""
        data-nav-group={oneServer ? 'one' : mode}
        data-nav-pending=""
        className={PAGE_TABS_CAPSULE_CLASS}
        style={navNeckStyle(!homeNow)}
      >
        {tabs.map((tab) => {
          const Icon = NAV_TAB_ICONS[tab]
          const name = navTabWords(tab).name
          return (
            <PageTab
              key={tab}
              data-nav-tab={tab}
              selected={tab !== 'gardens' && spot === tab}
              onSelect={noop}
              disabled
              aria-disabled
              tabIndex={-1}
              title={name}
              ariaLabel={name}
            >
              <Icon size={PAGE_TAB_ICON_PX} />
            </PageTab>
          )
        })}
      </div>
    </>
  )
}

/** The centre title: the picked server, then "Connecting…" (or, for a
 *  sign-in to `host`, "Sign in"). */
export function PendingNavTitle({ host }: { host?: ConnectHost } = {}): React.JSX.Element {
  return (
    <NavTitle
      lead={
        <>
          <NavServerCrumb host={host} />
          <span aria-hidden className="shrink-0 text-[var(--color-text-muted)]">·</span>
          <span data-nav-connecting="" className="shrink-0 text-[var(--color-text-muted)]">
            {host ? SIGN_IN : CONNECTING}
          </span>
        </>
      }
    />
  )
}

function InertTool({ tool, label, children }: { tool: string; label: string; children: React.ReactNode }): React.JSX.Element {
  return (
    <button
      type="button"
      {...{ [PENDING_TOOL_ATTR]: tool }}
      aria-disabled
      aria-label={label}
      className={`flex h-6 w-6 cursor-default items-center justify-center ${TOP_BAR_ICON_REST_CLASS} no-drag`}
      style={{ WebkitAppRegion: 'no-drag' } as React.CSSProperties}
    >
      {children}
    </button>
  )
}

/** The right cluster: the new server's tools' room, then Help, Feedback and
 *  the profile (TopBarUtilities' order, with the bar's switch on). */
export function PendingNavTools(): React.JSX.Element {
  const cluster = useRef<HTMLDivElement>(null)
  const room = useRef<HTMLSpanElement>(null)
  // Hold the room the last bar gave those tools, so Help sits where it was.
  useLayoutEffect(() => {
    const want = lastBarToolsRoom()
    const c = cluster.current
    const r = room.current
    const help = c?.querySelector(`[${PENDING_TOOL_ATTR}="help"]`)
    if (want === null || !c || !r || !help) return
    const now = help.getBoundingClientRect().left - c.getBoundingClientRect().left
    const width = r.getBoundingClientRect().width + want - now
    r.style.width = `${Math.max(0, width)}px`
    r.style.marginRight = width < 0 ? `${width}px` : ''
  }, [])
  return (
    <div ref={cluster} data-material="frost" data-frost-shape="pill" data-top-bar-cluster="" data-nav-pending="" className="flex items-center gap-1 no-drag">
      <span ref={room} data-nav-pending-room="" aria-hidden inert className="flex shrink-0 items-center gap-1 overflow-hidden" style={{ visibility: 'hidden' }}>
        <span data-pending-footprint="usage" className="block h-6 w-10" />
        <TopBarPipe />
        <span data-pending-footprint="timer" className="block h-6 w-0" />
        <span data-pending-footprint="keepAwake" className="ml-0.5 block h-6 w-5" />
      </span>
      <InertTool tool="help" label="Help">
        <HelpIcon />
      </InertTool>
      <InertTool tool="feedback" label={SEND_FEEDBACK_LABEL}>
        <FeedbackIcon />
      </InertTool>
      <TopBarPipe />
      <InertTool tool="profile" label="Admin profile">
        {/* Your avatar if it's already in memory, else the person icon. */}
        <ProfileAvatarFace live={false} />
      </InertTool>
    </div>
  )
}
