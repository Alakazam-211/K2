import { useCallback, useEffect, useRef, useState } from 'react'
import { useRoom, useRoomProjects } from '@/components/Room/RoomContext'
import { pinOf, sessionsOf, usePinnedSizeStore } from '@/stores/pinned-size'
import { useContextMenuStore } from '@/stores/context-menu'
import { resolveCopyableTerminalId } from '@/lib/copy-terminal-id'
import { applyPinSize, resolvePinSessionId } from './pinSizeMenu'
import PinDimensionsModal from './PinDimensionsModal'
import { Surface } from '@/components/ui'
import { SetiFileIcon } from '@/lib/seti-file-icons'
import { isAgentPtyTerminalItem } from '@/lib/chat-session-tab'
import { BrowserTabGlyph } from '@/components/TabBar/BrowserTabGlyph'
import { beginBrowserMotion } from '@/lib/browser-overlay'
import { FEATURE_ICONS } from '@/components/icons/feature-icons'
import { MonitorIcon } from '@/components/icons/K2Icons'
import { desktopTabTitle } from '@/components/Desktop/desktop-serialize'
import { perfCount } from '@/lib/perf/perf-count'
// Each terminal pane tab wears the same working / waiting / done marks as
// the room tab strip (`TabSlotRest`, TabStatus.tsx), folded over its one
// session.
import { TAB_SLOT_PX, TabSlotRest, type StatusTerminal } from '@/components/TabBar/TabStatus'
import { LiveTabStatus } from '@/components/TabBar/LiveTabStatus'
import { useTip } from '@/lib/tip'
import { showTitleIfCutOff } from '@/lib/cut-off-title'

// ── Types (from tabs store — will be available after store refactor) ──

interface TerminalItemData {
  terminalId: string
  cwd: string
  command?: string
  args?: string[]
  sessionId?: string
  attachAgentName?: string
}

interface FileViewerItemData {
  filePath: string
}

interface AgentItemData {
  agentName: string
  projectPath: string
  /** 'inbox' = work board (no PTY of its own); 'chat' = the pinned
   *  chat, whose AgentChatPane hosts a Kessel TerminalPane. */
  section?: string
}

interface BrowserItemData {
  url: string
  title?: string
  /** Same field as the store: `data:image/…` or `blob:`. */
  icon?: string
}

/** Mobile tab (prd-mobile-dev-v1 M-A7): the device profile it last picked. */
interface MobileItemData {
  deviceType?: string
}

/** Desktop tab (prd-linux-virtual-desktop-v1 §6): which desktop it shows. */
interface DesktopItemData {
  desktopId?: string
  name?: string
}

interface Item {
  id: string
  type: 'terminal' | 'file-viewer' | 'agent' | 'browser' | 'changes' | 'design' | 'mobile' | 'desktop'
  data: TerminalItemData | FileViewerItemData | AgentItemData | BrowserItemData | MobileItemData | DesktopItemData | { workspacePath: string }
  pinned?: boolean
}

// ── Helpers ──────────────────────────────────────────────────────────────

function getTabLabel(item: Item): string {
  if (item.type === 'terminal') {
    const data = item.data as TerminalItemData
    if (data.command) {
      const name = data.command.split('/').pop() || data.command
      return name
    }
    return 'Terminal'
  }
  if (item.type === 'file-viewer') {
    const data = item.data as FileViewerItemData
    return data.filePath.split('/').pop() || data.filePath
  }
  if (item.type === 'agent') {
    const data = item.data as AgentItemData
    return data.agentName === '__workspace__' ? 'Work Board' : `Agent: ${data.agentName}`
  }
  if (item.type === 'changes') {
    return 'Changes'
  }
  if (item.type === 'design') {
    return 'Design'
  }
  if (item.type === 'mobile') {
    return 'Mobile'
  }
  if (item.type === 'desktop') {
    return desktopTabTitle(item.data as DesktopItemData)
  }
  if (item.type === 'browser') {
    const data = item.data as BrowserItemData
    if (data.title) return data.title
    try {
      return new URL(data.url).hostname || 'Browser'
    } catch {
      return 'Browser'
    }
  }
  return 'Unknown'
}

/** Leading glyph for a split pane row. An agent PTY stays text — the top
 *  strip already has the model mark. A plain shell gets the window icon. */
function paneItemIcon(item: Item): React.JSX.Element | null {
  if (item.type === 'file-viewer') {
    const filePath = (item.data as FileViewerItemData).filePath
    if (!filePath) return null
    const name = filePath.split(/[/\\]/).pop() || filePath
    return <SetiFileIcon name={name} size={16} />
  }
  if (item.type === 'terminal' && !isAgentPtyTerminalItem(item)) {
    return <FEATURE_ICONS.terminal />
  }
  if (item.type === 'browser') {
    const data = item.data as BrowserItemData
    return <BrowserTabGlyph icon={data.icon} />
  }
  if (item.type === 'changes') {
    return <FEATURE_ICONS.changes />
  }
  if (item.type === 'design') {
    return <FEATURE_ICONS.design size={14} />
  }
  if (item.type === 'mobile') {
    return <FEATURE_ICONS.mobile size={14} />
  }
  if (item.type === 'desktop') {
    return <MonitorIcon size={14} />
  }
  return null
}

const paneCloseGlyph = (
  <svg width="7" height="7" viewBox="0 0 8 8" fill="none" stroke="currentColor" strokeWidth="1.5">
    <line x1="1" y1="1" x2="7" y2="7" />
    <line x1="7" y1="1" x2="1" y2="7" />
  </svg>
)

// ── Props ────────────────────────────────────────────────────────────────

interface PaneTabBarProps {
  items: Item[]
  activeItemIndex: number
  onActivate: (index: number) => void
  onClose: (itemId: string) => void
  onClosePane?: () => void  // Close the entire pane/split
  tabId?: string
  paneGroupId?: string
}

// ── Component ────────────────────────────────────────────────────────────

export function PaneTabBar({
  items,
  activeItemIndex,
  onActivate,
  onClose,
  onClosePane,
  tabId,
  paneGroupId
}: PaneTabBarProps): React.JSX.Element {
  const tip = useTip()
  perfCount('panetabbar.render')
  const room = useRoom()
  const handleClose = useCallback(
    (e: React.MouseEvent, itemId: string) => {
      e.stopPropagation()
      onClose(itemId)
    },
    [onClose]
  )

  // ── Pin-to-size, right-click entry (shared with the workspace TabBar
  // via pinSizeMenu.ts) ──────────────────────────────────────────────────
  //
  // The per-item pushpin button (v0.40.27) is gone: right-clicking a
  // pane tab opens a context menu with "Pin Dimensions…" (opens
  // PinDimensionsModal) or "Unpin Dimensions" (instant). Pin state
  // arrives via the pane's grid-WS pin frames, mirrored into
  // `usePinnedSizeStore` by TerminalPane — no polling here. The same
  // store carries the terminalId→daemon-sessionId mapping (registered
  // at spawn-resolve), which is also the "is there a live session?"
  // gate for offering the menu at all.
  const pinSessions = sessionsOf(usePinnedSizeStore((s) => s.sessions), room.scope)
  // MS3 — this room's own project list.
  const projects = useRoomProjects((p) => p)
  const [pinModalSessionId, setPinModalSessionId] = useState<string | null>(null)

  // Transient inline hint for pin-size failures (cleared after 4s).
  const [pinHint, setPinHint] = useState<string | null>(null)
  const pinHintTimerRef = useRef<ReturnType<typeof setTimeout> | null>(null)
  const flashPinHint = useCallback((msg: string) => {
    setPinHint(msg)
    if (pinHintTimerRef.current) clearTimeout(pinHintTimerRef.current)
    pinHintTimerRef.current = setTimeout(() => setPinHint(null), 4000)
  }, [])
  useEffect(
    () => () => {
      if (pinHintTimerRef.current) clearTimeout(pinHintTimerRef.current)
    },
    []
  )

  // Unpin is an instant action from the context menu — no modal.
  // Failures surface through the same transient hint.
  const handleUnpin = useCallback(
    (sessionId: string) => {
      applyPinSize(room.scope, sessionId, null).catch((err) => {
        flashPinHint(
          `Unpin failed: ${err instanceof Error ? err.message : String(err)}`
        )
      })
    },
    [flashPinHint]
  )

  // Right-click: Copy Terminal ID (GA — agents target the PTY) + pin
  // dimensions when a live Kessel session is registered.
  const handleItemContextMenu = useCallback(
    async (e: React.MouseEvent, item: Item, pinSessionId: string | null) => {
      e.preventDefault()
      e.stopPropagation()
      const x = e.clientX
      const y = e.clientY
      const sessions = sessionsOf(usePinnedSizeStore.getState().sessions, room.scope)
      const copyId = resolveCopyableTerminalId([item], sessions)
      const menuItems = [
        ...(copyId ? [{ id: 'copy-terminal-id', label: 'Copy Terminal ID' }] : []),
        ...(pinSessionId
          ? [
              ...(copyId ? [{ id: 'pin-separator', label: '', type: 'separator' as const }] : []),
              pinOf(usePinnedSizeStore.getState(), room.scope, pinSessionId)
                ? { id: 'unpin-dimensions', label: 'Unpin Dimensions' }
                : { id: 'pin-dimensions', label: 'Pin Dimensions…' },
            ]
          : []),
      ]
      if (menuItems.length === 0) return
      const clickedId = await useContextMenuStore.getState().show(x, y, menuItems)
      if (clickedId === 'copy-terminal-id' && copyId) {
        navigator.clipboard.writeText(copyId).catch((err) =>
          console.warn('[pane-tab-bar] copy-terminal-id', err),
        )
      } else if (clickedId === 'pin-dimensions' && pinSessionId) {
        setPinModalSessionId(pinSessionId)
      } else if (clickedId === 'unpin-dimensions' && pinSessionId) {
        handleUnpin(pinSessionId)
      }
    },
    [handleUnpin]
  )

  // Cross-pane drag detection: track mousedown on an item for potential drag-to-move
  const handleItemMouseDown = useCallback(
    (e: React.MouseEvent, itemId: string) => {
      if (e.button !== 0 || !tabId || !paneGroupId) return
      // Only trigger if target is not the close button
      if ((e.target as HTMLElement).closest('button')) return

      const startX = e.clientX
      const startY = e.clientY
      let dragging = false
      let endBrowserFreeze: (() => void) | null = null

      const onMouseMove = (ev: MouseEvent): void => {
        if (!dragging && (Math.abs(ev.clientX - startX) > 5 || Math.abs(ev.clientY - startY) > 5)) {
          dragging = true
          // Drop targets include Browser panes: freeze their native pages
          // so the drag reaches the DOM under them.
          endBrowserFreeze = beginBrowserMotion('drag')
          document.body.style.cursor = 'grabbing'
          document.body.style.userSelect = 'none'
        }
        if (!dragging) return

        // Find the pane group under the cursor
        const el = document.elementFromPoint(ev.clientX, ev.clientY)
        const paneEl = el?.closest('[data-pane-group-id]') as HTMLElement | null
        if (paneEl) {
          paneEl.style.outline = '1px solid var(--color-accent)'
        }
      }

      const onMouseUp = (ev: MouseEvent): void => {
        document.removeEventListener('mousemove', onMouseMove)
        document.removeEventListener('mouseup', onMouseUp)
        endBrowserFreeze?.()
        endBrowserFreeze = null
        document.body.style.cursor = ''
        document.body.style.userSelect = ''

        // Clear any outlines
        document.querySelectorAll('[data-pane-group-id]').forEach((el) => {
          (el as HTMLElement).style.outline = ''
        })

        if (!dragging) return

        // Find drop target
        const el = document.elementFromPoint(ev.clientX, ev.clientY)
        const paneEl = el?.closest('[data-pane-group-id]') as HTMLElement | null
        if (!paneEl) return

        const toTabId = paneEl.dataset.tabId
        const toPaneGroupId = paneEl.dataset.paneGroupId
        if (!toTabId || !toPaneGroupId) return
        if (toTabId === tabId && toPaneGroupId === paneGroupId) return // same pane

        room.tabs.getState().moveItemBetweenPanes(tabId, paneGroupId, itemId, toTabId, toPaneGroupId)
      }

      document.addEventListener('mousemove', onMouseMove)
      document.addEventListener('mouseup', onMouseUp)
    },
    [tabId, paneGroupId]
  )

  return (
    <Surface
      role2="stripe"
      bordered={false}
      className="flex items-center border-b border-[var(--color-border)] overflow-x-auto"
      data-pane-tab-bar=""
      style={{
        // The --k2-pane-* vars are set by Glass only (styles/glass/overrides.css).
        height: 'var(--k2-pane-strip-h, 24px)',
        minHeight: 'var(--k2-pane-strip-h, 24px)',
        fontFamily: 'var(--font-ui)',
        fontSize: '11px'
      }}
    >
      <div className="flex flex-1 items-center overflow-x-auto" data-pane-tab-scroller="">
        {items.map((item, index) => {
          const isActive = index === activeItemIndex
          // Pin-to-size context menu, only on items with a LIVE
          // Kessel session (the store mapping doubles as the gate).
          const pinSessionId = resolvePinSessionId(item, pinSessions, projects)
          const glyph = paneItemIcon(item)
          // Each pane tab reads its own status (LiveTabStatus.tsx), so an
          // update redraws only that tab, never the strip.
          return (
            <LiveTabStatus key={item.id} store={room.activityView} terminals={item.type === 'terminal' ? [item.data as StatusTerminal] : null}>{(statusView) => {
            const rest = statusView ? <TabSlotRest view={statusView} /> : null
            return (
            <div
              data-pane-tab-id={item.id}
              data-pane-tab-status={statusView ? statusView.status : undefined}
              data-selected={isActive ? '' : undefined}
              className={`group/panetab flex items-center cursor-pointer select-none shrink-0 ${
                isActive
                  ? 'text-[var(--color-text-primary)]'
                  : 'text-[var(--color-text-muted)] hover:text-[var(--color-text-secondary)]'
              }`}
              style={{
                height: 'var(--k2-pane-tab-h, 24px)',
                paddingLeft: '8px',
                paddingRight: '4px',
                background: isActive ? 'var(--k2-pane-tab-lit, var(--color-bg-inset))' : 'var(--k2-pane-tab-rest, transparent)',
                borderBottom: isActive ? 'var(--k2-pane-tab-rule, 1px solid var(--color-accent))' : 'var(--k2-pane-tab-rule, 1px solid transparent)',
                maxWidth: '160px',
                // The working badge's mask (TabSlotRest) sits on this tab's
                // resting background.
                '--tab-bg': isActive ? 'var(--color-bg-inset)' : 'var(--color-bg-stripe)',
              } as React.CSSProperties}
              onClick={() => onActivate(index)}
              onMouseDown={(e) => handleItemMouseDown(e, item.id)}
              onContextMenu={(e) => void handleItemContextMenu(e, item, pinSessionId)}
            >
              {glyph && (
                <span className="mr-1.5 flex h-full flex-shrink-0 items-center self-stretch">{glyph}</span>
              )}
              {/* The full name on hover when it is cut off, tips on or off. */}
              <span className="truncate self-center" style={{ lineHeight: '1' }} onMouseEnter={showTitleIfCutOff}>
                {getTabLabel(item)}
              </span>

              {/* One 14px slot, like the room tab strip: the status at rest
                  (working = the 3×3 grid, its status a corner badge), ×
                  on hover. No status = the × alone. */}
              <button
                className="ml-1.5 flex items-center justify-center shrink-0 hover:bg-[var(--color-wash-2)]"
                style={{ width: TAB_SLOT_PX, height: TAB_SLOT_PX }}
                data-pane-tab-close-slot=""
                onClick={(e) => handleClose(e, item.id)}
                aria-label="Close tab"
                title={tip('Close tab')}
              >
                {rest ? (
                  <>
                    <span data-tab-slot-rest="" className="flex group-hover/panetab:hidden">
                      {rest}
                    </span>
                    <span data-tab-slot-hover="" className="hidden group-hover/panetab:flex">
                      {paneCloseGlyph}
                    </span>
                  </>
                ) : (
                  paneCloseGlyph
                )}
              </button>
            </div>
            )
            }}</LiveTabStatus>
          )
        })}
      </div>

      {/* Transient unpin-failure hint (auto-clears). */}
      {pinHint && (
        <span
          className="shrink-0 px-2 truncate"
          style={{ color: 'var(--color-status-error-text)', fontSize: '10px', maxWidth: '260px' }}
          data-pane-tab-pin-hint=""
        >
          {pinHint}
        </span>
      )}

      {/* Close pane button — removes this split */}
      {onClosePane && (
        <button
          className="flex items-center justify-center shrink-0 text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] hover:bg-[var(--color-wash-2)]"
          style={{ width: 'var(--k2-pane-tab-h, 24px)', height: 'var(--k2-pane-tab-h, 24px)' }}
          onClick={(e) => {
            e.stopPropagation()
            onClosePane()
          }}
          aria-label="Close pane"
          title={tip('Close pane')}
        >
          <svg
            width="10"
            height="10"
            viewBox="0 0 10 10"
            fill="none"
            stroke="currentColor"
            strokeWidth="1.5"
          >
            <line x1="1" y1="1" x2="9" y2="9" />
            <line x1="9" y1="1" x2="1" y2="9" />
          </svg>
        </button>
      )}

      {/* Pin Dimensions modal — opened from an item's context menu */}
      {pinModalSessionId && (
        <PinDimensionsModal
          sessionId={pinModalSessionId}
          onClose={() => setPinModalSessionId(null)}
        />
      )}
    </Surface>
  )
}
