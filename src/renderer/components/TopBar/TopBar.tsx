import { Suspense, useEffect, useState } from 'react'
import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { daemonCliGet } from '@/lib/daemon-cli'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import { usePageViewStore } from '@/stores/page-view'
import { useHomeChatStore } from '@/stores/home-chat'
import ServerSwitcher from './ServerSwitcher'
import PageTabs from './PageTabs'
import DesktopChromeLeft from './DesktopChromeLeft'
import DesktopChromeRight from './DesktopChromeRight'
import K2MarkButton from './K2MarkButton'
import TopBarUtilities from './TopBarUtilities'
import { K5ReadyPillLazy } from '@/lib/k5-bridge/entry'
import TopBarTitle, { type TopBarRemoteServer } from './TopBarTitle'
import { RunIcon } from '@/components/icons/K2Icons'
import { Surface } from '@/components/ui'
import {
  topBarLeftClusterMinWidth,
  TRAFFIC_LIGHT_CLUSTER_GAP_PX,
} from '@/lib/desktop-chrome'
import { primaryScope } from '@/kessel/server-scope'
import { useTip } from '@/lib/tip'

interface TopBarProps {
  projectName?: string
  projectPath?: string
  workspaceName?: string
  /** Home: the other server the shown agent is on (centre breadcrumb). */
  remoteServer?: TopBarRemoteServer
  onRunCommand?: (command: string) => void
}

export default function TopBar({
  projectName,
  projectPath,
  workspaceName,
  remoteServer,
  onRunCommand
}: TopBarProps): React.JSX.Element {
  const tip = useTip()
  const [hasRun, setHasRun] = useState(false)

  useEffect(() => {
    if (!projectPath) {
      setHasRun(false)
      return
    }

    let cancelled = false
    daemonCliGet<{ hasRunCommand: boolean }>(primaryScope(), 'project-config/has-run-command', { project: projectPath })
      .then((r) => {
        if (!cancelled) setHasRun(r.hasRunCommand)
      })
      .catch(() => {
        if (!cancelled) setHasRun(false)
      })

    return () => {
      cancelled = true
    }
  }, [projectPath])

  const handleRun = async (): Promise<void> => {
    if (!projectPath || !onRunCommand) return
    try {
      const result = await daemonCliGet<{ command: string }>(primaryScope(), 'project-config/run-command', { project: projectPath })
      onRunCommand(result.command)
    } catch {
      // No run command configured
    }
  }
  const leftMinWidth = topBarLeftClusterMinWidth()
  const onHome = usePageViewStore((s) => s.page === 'home')
  const chatOpen = useHomeChatStore((s) => s.open !== null)

  return (
    <Surface
      role2="surface" data-chrome="bar"
      bordered={false}
      className="flex items-center justify-between border-b border-[var(--color-border)] px-3 select-none"
      onMouseDown={titleBarDragOnMouseDown}
      onDoubleClick={titleBarOnDoubleClick}
      onContextMenu={titleBarOnContextMenu}
      style={{
        height: TOPBAR_HEIGHT_CSS,
        minHeight: TOPBAR_HEIGHT_CSS
      }}
    >
      {/* Left: spacer or Linux squares, logo (not on macOS), page tabs, server. */}
      <div
        className="flex shrink-0 items-center [&>*]:shrink-0"
        style={{ minWidth: leftMinWidth, gap: TRAFFIC_LIGHT_CLUSTER_GAP_PX }}
      >
        <DesktopChromeLeft />
        <K2MarkButton />
        {/* §6.0 — Home | Agents | Projects | Tickets | Wiki | ⚙ (cog last, 0.46.3). */}
        <PageTabs />
        {/* K2 Connect server switcher (This Mac / saved servers / add). No
            trigger on Home, whose rooms can be on any server. */}
        <ServerSwitcher followRoom triggerHidden={onHome} />
      </div>

      {/* Center: [other server /] agent / branch */}
      <TopBarTitle agent={projectName} branch={workspaceName} remoteServer={remoteServer} homeChatOpen={onHome && chatOpen} />

      {/* Right: run button + utilities + window controls. The drawer
          toggles live in the room and drawer tab bars
          (`Layout/DrawerTabBarToggle.tsx`), not here. */}
      <DesktopChromeRight>
        {/* The K5 bridge's "K5 is ready" (brand k2 desktop only), just left
            of the utilities cluster. */}
        {K5ReadyPillLazy ? (
          <Suspense fallback={null}>
            <K5ReadyPillLazy />
          </Suspense>
        ) : null}
        {/* 0.43.2 Z14/Z36: only this bar (Agents and Home) follows a
            focused remote Home room. */}
        <TopBarUtilities
          followRoom
          leading={
            hasRun ? (
              <button
                onClick={handleRun}
                className="flex h-6 w-6 items-center justify-center text-[var(--color-text-secondary)] hover:bg-[var(--color-bg-elevated)] hover:text-[var(--color-status-ok-soft)] transition-colors no-drag"
                style={{
                  // @ts-expect-error -- Electron-specific CSS property
                  WebkitAppRegion: 'no-drag'
                }}
                aria-label="Run workspace command"
                title={tip('Run workspace command')}
              >
                <RunIcon />
              </button>
            ) : null
          }
        />
      </DesktopChromeRight>
    </Surface>
  )
}

// FeedbackTopBarButton (v0.40.26) was absorbed into the §6.0 page
// switcher — see PageTabs.tsx (the Feedback tab keeps its waiting-count
// badge and the event-wiring effect verbatim).
