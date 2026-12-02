// Title bar for ConnectionGate overlays (connecting / sign-in).
// During a host swap only the server picker stays visible so the
// user can go back to Local. Traffic-light spacer / window controls
// stay so the window remains movable and closable.
//
// The bar is laid out like the connected one (TopBar), so the switcher
// does not move when the app arrives: the same window inset around the
// bar (Layout's `p-[var(--inset-window)]`, 8px in Glass, 0 in Terminal)
// and the page tabs' room, held by a hidden footprint of the tabs the
// bar last showed.
//
// With the Home | Server bar on, a server swap (`swap`: the window was on
// another server first) draws the pending bar instead (PendingNavBar): the
// toggle, picker, dimmed tabs, title and right-side tools, where the
// connected bar will put them. The sign-in page for a server the window is
// moving to (`signInTo`) draws that bar too, for that server.

import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import { Surface } from '@/components/ui'
import ServerSwitcher from './ServerSwitcher'
import DesktopChromeLeft from './DesktopChromeLeft'
import DesktopChromeRight from './DesktopChromeRight'
import K2MarkButton from './K2MarkButton'
import { PageTabsFootprint } from './PageTabs'
import { lastPageTabsShape } from './page-tabs-shape'
import { topBarLeftClusterMinWidth, TRAFFIC_LIGHT_CLUSTER_GAP_PX } from '@/lib/desktop-chrome'
import { useHomeServerNav } from '@/stores/nav-mode'
import { useConnectHostStore, type ConnectHost } from '@/stores/connect-host'
import { openableHosts } from '@/lib/voice-chat-only'
import { NavModeToggleFootprint } from './NavModeToggle'
import { PendingNavLeft, PendingNavTitle, PendingNavTools } from './PendingNavBar'

export default function GateChrome({
  swap = false,
  signInTo,
}: {
  swap?: boolean
  /** The sign-in page for this server, which the window is moving to. */
  signInTo?: ConnectHost
} = {}): React.JSX.Element {
  // The Home | Server bar (switch off by default): the toggle's room, then
  // the picker, as Server mode lays them out.
  const homeServerNav = useHomeServerNav()
  const servers = useConnectHostStore((s) => openableHosts(s.hosts).length)
  const pending = homeServerNav && (swap || signInTo !== undefined)
  return (
    <Surface
      role2="surface" data-chrome="bar"
      bordered={false}
      className="flex items-center justify-between border-b border-[var(--color-border)] px-3 select-none flex-shrink-0"
      onMouseDown={titleBarDragOnMouseDown}
      onDoubleClick={titleBarOnDoubleClick}
      onContextMenu={titleBarOnContextMenu}
      style={{
        height: TOPBAR_HEIGHT_CSS,
        minHeight: TOPBAR_HEIGHT_CSS,
        // Longhands, so Glass's bar margin-bottom (the pane gap) still applies.
        marginTop: 'var(--inset-window)',
        marginLeft: 'var(--inset-window)',
        marginRight: 'var(--inset-window)',
      }}
    >
      <div
        // Pending, the cluster keeps its width as TopBar's does.
        className={`flex items-center [&>*]:shrink-0${pending ? ' shrink-0' : ''}`}
        style={{ minWidth: topBarLeftClusterMinWidth(), gap: TRAFFIC_LIGHT_CLUSTER_GAP_PX }}
      >
        <DesktopChromeLeft />
        <K2MarkButton />
        {pending ? (
          <PendingNavLeft host={signInTo} />
        ) : (
          <>
            {homeServerNav ? <NavModeToggleFootprint shown={servers > 0} /> : <PageTabsFootprint shape={lastPageTabsShape()} />}
            <ServerSwitcher standalone />
          </>
        )}
      </div>
      {pending && <PendingNavTitle host={signInTo} />}
      <DesktopChromeRight>{pending ? <PendingNavTools /> : null}</DesktopChromeRight>
    </Surface>
  )
}
