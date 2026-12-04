// prd-zen-mode-v1 Z38, Z39, Z32 (answers 4, 5, 9) and prd-zen-gardens-v1
// G27, G38 (Rosson's 2026-10-04 answer 5) — the Agents widget: a Home's
// agents like a list of chats.
//
// It shows ONE Home: its own pick from the Home picker in its header
// ("Home: [Work ▾]", with the `home-picker` prop), else its `home` prop,
// else the Garden's seed Home, else the window's selected Home when it
// first showed. Picking a Home here never moves the Home page. Two modes,
// by props: the whole Home (default), or one agent filtered from it
// (`agent`: a row address, handle or name).
//
// Display props (the daemon sends every prop, defaults filled):
// `server-tag`, `preview`, `status` (which live statuses show) and
// `unread` (0.46.1: unread and waiting counts on rows and pins).
//
// One row per Home row, in Home order (⌘1–9 selects row N of the page's
// first Agents widget). Each row: avatar (the agent's picture when it has
// one — `row.avatarUrl` from the bridge — else its initials),
// name, the server when it isn't this computer, the agent's live status
// (working, monitoring, needs you, no update, idle — the daemon's display,
// prd-daemon-activity-and-thread-working-v1 Q13; no status when its server
// can't say), and the
// start of its last message. 0.46.1 (thread-read-v1, supersedes answer 9):
// this person's unread count and the cards waiting on them, on list rows
// and on the pin grid's pictures (`unread`, on by default). A row that can't be
// messaged says why ("Offline", "Sign in", "No access", "Update <server>").
// Selecting a row opens its conversation in place (`conversation.open`):
// never a window server switch. ⌘↑ / ⌘↓ move between conversations.
//
// The list ends with an "Add agent" row in its bottom-left corner (Rosson
// 2026-10-04: part of the list, not a floating page control). It opens K2's
// Add agent picker for THIS widget's Home through the bridge (`agents.add`,
// cap `agents:add`) above the row. It shows in whole-Home mode when the
// widget holds the cap; a one-agent widget has nothing to add to.
//
// The Agents view (Rosson 2026-10-04, the nav rail's Agents in Garden 1):
// the same widget with `source: "workspaces"` lists THIS server's
// workspaces the way the app's Agents page does. In place of the Home
// picker it shows the app's focus-group dropdown (`FocusGroupDropdown`)
// when focus groups are on; picking a group lists that group's agents
// (`focusGroups.set`, never a workspace switch). No Add agent row there:
// it adds to a Home.
//
// Everything comes through the bridge (`agents:read`, `agents:add`).
//
// 0.45.6 Garden 1 (Rosson 2026-10-15, ported from K2 Companion):
//   - `pins`: pinned agents (their workspace pin on their own server) as a
//     grid of pictures at the top, three across, more rows as you pin more
//     (no paging); the list below leaves them out (`zen-pin-grid.ts`).
//   - `settings`: a cog in the header opens the Garden's own settings
//     (`ZenGardenSettings`), not the app's Settings window.
//   - "Recent agents first" (that settings view, this computer only, off by
//     default): pinned agents stay first, then the agents you last messaged
//     from a Garden, newest first (`zen-recent-first.ts`). ⌘↑ / ⌘↓ follow
//     what's drawn; ⌘1–9 keep the Home's own order.
// 0.46.0 (Garden 1's template sets both; an older daemon sends neither):
//   - `pin-limit`: the grid holds the first N pinned agents (Garden 1: 9,
//     3 × 3); pinned agents past it head the list.
//   - `recent-first`: the Garden's default for "Recent agents first" until
//     the person picks on this computer (Garden 1: on).
//   The cog's settings also pick this Garden's theme.
// Only Gardens read any of this; the app's Agents page doesn't change.
//
// 0.46.3 r10 list mode (prd-garden-column-collapse-and-agent-list-v1 A2,
// Bixby's Board): with `list-from = "<custom widget id>"` the widget shows
// just the agents that custom widget lists with `k2.agents.show([...])`, in
// its order: rows from the Garden's reach (this computer and the person's
// Homes on up to 8 servers, remote agents included, each with its own
// "Sign in" / "Offline" state). Before the first `show` (and after
// `show(null)`) it says "Nothing listed yet", never the whole reach. The pin
// grid shows pinned agents on the list; ⌘1–9 and ⌘↑ / ⌘↓ follow the list
// order; Recent agents first is off; no Home picker and no Add agent. A
// footer counts the agents off the list that need you ("2 others need
// you"), so a list can never hide one. The Agents rail view ignores it.
//
// 0.46.4 (Bixby via Appa 2026-10-22; the PRD's §3 and Q3): the person's own
// order and pins, per Garden, on this computer (`zen-agents-order.ts`; the
// daemon keeps them, agents can read them and never set them).
//   - Drag a row (or a pin) to move it, or focus it and press Alt+Up /
//     Alt+Down (Alt+Left / Alt+Right in the grid too). Their order sits on
//     top of the widget's own (the Home's, the Agents view's or the list's),
//     and ⌘1–9 / ⌘↑ / ⌘↓ follow it. With Recent agents first on, the list
//     is ordered by recency, so only the pin grid moves.
//   - The row's menu (right-click, Shift+F10 or the context-menu key):
//     Pin / Unpin in this Garden, Move up / down, Reset order, Use workspace
//     pins. Before the person pins or unpins in a Garden its grid shows the
//     agents' workspace pins; after, that Garden's own pins only.
//   - Neither adds a row; one-agent mode has neither. An older daemon (no
//     route) shows no drag and no menu.

import { Fragment, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { useAnchoredMenu } from '@/hooks/useAnchoredMenu'
import type { ZenAgentRow } from '@/lib/zen/zen-data'
import { zenCountsText } from '@/lib/zen/zen-counts'
import type { ZenHomeSummary, ZenWidgetBridge } from '@/lib/zen/zen-bridge'
import type { ZenWidgetProps } from '../zen-registry'
import { ZenAgentAvatar, ZenWidgetStyles, shortAge, useNowSec, useZenRows } from './zen-widget-kit'
import { ZEN_GLASS_PILL_PROPS, ZEN_TILE_RAISED_PROPS } from '@/lib/zen/zen-materials'
import { useZenAddAgentClick } from '../ZenTemplateControls'
import { requestZenComposeFocus } from '@/lib/zen/zen-compose-focus'
import { useZenAddAgentStore } from '@/lib/zen/zen-add-agent'
import { zenGardenHomeKey } from '@/lib/zen/zen-garden-homes'
import { zenAgentsSource } from '@/lib/zen/zen-rail-views'
import type { ZenFocusGroups } from '@/lib/zen/zen-data'
import FocusGroupDropdown from '@/components/Sidebar/FocusGroupDropdown'
import { useZenRecentFirst, useZenRecentFirstStore, zenRecentFirstProp } from '@/lib/zen/zen-recent-first'
import {
  ZEN_PIN_COL_GAP,
  ZEN_PIN_GRID_BOTTOM_PX,
  ZEN_PIN_ROW_GAP,
  zenAgentsDisplay,
  zenPinAvatarPx,
  zenPinLimit,
  zenPinGridCentred,
  zenPinGridColumns,
} from '@/lib/zen/zen-pin-grid'
import { STATE_WORDS } from '@k2/activity'
import { ZenGardenSettingsButton } from './ZenGardenSettings'
import { dropTargetIndex, useRowDragReorder } from '@/components/Sidebar/row-drag-reorder'
import {
  ZEN_AGENTS_VIEW_UNSET,
  mergeZenAgentsOrder,
  moveZenAddress,
  orderZenAgentRows,
  retainZenAgentsOrderLive,
  setZenAgentsView,
  toggleZenPin,
  useZenAgentsOrderStore,
  zenGridGapAt,
  zenRowPinned,
  type ZenAgentsMoveTarget,
} from '@/lib/zen/zen-agents-order'
import { useTip } from '@/lib/tip'

export const ZEN_EMPTY_HOME = 'This group has no agents yet. Use Add agent to add some.'
export const ZEN_EMPTY_SERVER = 'No agents on this server yet.'
export const ZEN_EMPTY_FOCUS_GROUP = 'No agents in this focus group.'
export const ZEN_EMPTY_LIST = 'Nothing listed yet'
/** CA12: the list mode footer. */
export const zenOthersNeedYou = (n: number): string => (n === 1 ? '1 other needs you' : `${n} others need you`)
export const zenAgentNotOnHome = (agent: string, home: string): string => `${agent} isn’t in ${home}.`

function propString(props: Record<string, unknown>, name: string): string | null {
  const v = props[name]
  return typeof v === 'string' && v.trim() ? v.trim() : null
}

function homePickerOn(props: Record<string, unknown>): boolean {
  return props['home-picker'] === true || props.homePicker === true || props.home_picker === true
}

function propOn(props: Record<string, unknown>, name: string): boolean {
  return props[name] !== false
}

/** Which `status` prop value shows an activity. The prop keeps its three
 *  values (`working`, `needs-you`, `idle`): `monitoring` shows with
 *  `working` and `unverifiable` with `idle` (Q13). */
function statusGroup(activity: NonNullable<ZenAgentRow['activity']>): string {
  if (activity === 'monitoring') return 'working'
  if (activity === 'unverifiable') return 'idle'
  return activity
}

/** The row as this widget's display props show it. */
function displayRow(row: ZenAgentRow, props: Record<string, unknown>): ZenAgentRow {
  const statuses = Array.isArray(props.status) ? props.status.filter((s): s is string => typeof s === 'string') : null
  const activity =
    row.activity !== null && statuses && !statuses.includes(statusGroup(row.activity)) ? null : row.activity
  return {
    ...row,
    server: propOn(props, 'server-tag') ? row.server : null,
    preview: propOn(props, 'preview') ? row.preview : null,
    unread: propOn(props, 'unread') ? (row.unread ?? null) : null,
    activity,
  }
}

/** The widget's own Home picker (G27): "Home: [Work ▾]". */
function HomePicker({
  homes,
  current,
  onPick,
}: {
  homes: ZenHomeSummary[]
  current: ZenHomeSummary | null
  onPick(id: string): void
}): React.JSX.Element {
  const tip = useTip()
  const [open, setOpen] = useState(false)
  // Portalled into the Zen root and fixed to the button: the column card's
  // `overflow: hidden` (ZenPage) can't cut it off.
  const menu = useAnchoredMenu<HTMLButtonElement>({
    open,
    onClose: () => setOpen(false),
    gap: 4,
    width: 'min',
    minWidth: 180,
  })
  return (
    <div className="relative flex min-w-0 items-center gap-1.5" data-zen-home-picker="">
      <span style={{ color: 'var(--zen-text-muted)' }}>Group:</span>
      <button
        ref={menu.anchorRef}
        type="button"
        aria-haspopup="menu"
        aria-expanded={open}
        title={tip('Show another group here')}
        data-zen-home-picker-button=""
        data-zen-soft-button=""
        {...ZEN_GLASS_PILL_PROPS}
        onClick={() => setOpen((v) => !v)}
        className="flex min-w-0 items-center gap-1 cursor-pointer"
        style={{
          padding: '1px 8px',
          borderRadius: 999,
          border: '1px solid var(--zen-border)',
          color: 'var(--zen-text)',
          textTransform: 'none',
          letterSpacing: 0,
          fontWeight: 600,
        }}
      >
        <span className="max-w-[10rem] truncate">{current?.name ?? 'Pick a group'}</span>
        <svg width="9" height="9" viewBox="0 0 10 10" aria-hidden style={{ color: 'var(--zen-text-muted)' }}>
          <path d="M2 3.5 5 6.5 8 3.5" fill="none" stroke="currentColor" strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" />
        </svg>
      </button>
      {open && menu.portal(
        <div
          ref={menu.menuRef}
          role="menu"
          data-zen-home-picker-menu=""
          {...ZEN_TILE_RAISED_PROPS}
          data-placement={menu.placement}
          className="no-drag flex flex-col"
          style={{
            ...menu.style,
            padding: 4,
            gap: 2,
            background: 'var(--zen-surface-raised)',
            border: '1px solid var(--zen-border)',
            borderRadius: 'var(--zen-radius)',
            boxShadow: '0 10px 30px rgba(0, 0, 0, 0.14)',
            textTransform: 'none',
            letterSpacing: 0,
            fontWeight: 400,
          }}
        >
          {homes.map((h) => (
            <button
              key={h.id}
              type="button"
              role="menuitemradio"
              aria-checked={h.id === current?.id}
              data-zen-home-choice={h.id}
              onClick={() => {
                setOpen(false)
                onPick(h.id)
              }}
              className="flex w-full items-center text-left cursor-pointer"
              style={{
                minHeight: 28,
                padding: '4px 10px',
                borderRadius: 'calc(var(--zen-radius) - 4px)',
                color: 'var(--zen-text)',
                background: h.id === current?.id ? 'var(--zen-surface)' : 'transparent',
                fontWeight: h.id === current?.id ? 600 : 400,
              }}
            >
              <span className="truncate">{h.name}</span>
            </button>
          ))}
        </div>
      )}
    </div>
  )
}

/** The app's focus groups (`focusGroups.get` + `focusGroups.subscribe`),
 *  for the Agents view; null in a Home view. */
function useFocusGroups(bridge: ZenWidgetBridge, on: boolean): ZenFocusGroups | null {
  const [groups, setGroups] = useState<ZenFocusGroups | null>(() =>
    on ? (bridge.call('focusGroups.get') as ZenFocusGroups) : null,
  )
  useEffect(() => {
    if (!on) {
      setGroups(null)
      return
    }
    setGroups(bridge.call('focusGroups.get') as ZenFocusGroups)
    const off = bridge.call('focusGroups.subscribe', (next: ZenFocusGroups) => setGroups(next))
    if (typeof off !== 'function') throw new Error('zen: focusGroups.subscribe returned no unsubscribe')
    return off as () => void
  }, [bridge, on])
  return groups
}

/** The Agents view's focus-group dropdown: the app's own component. */
function FocusGroupPicker({ bridge, groups }: { bridge: ZenWidgetBridge; groups: ZenFocusGroups }): React.JSX.Element {
  return (
    <div
      data-zen-focus-group-picker=""
      className="min-w-0 flex items-center gap-1.5"
      style={{ width: 240 }}
    >
      <span data-zen-focus-group-label="" className="flex-shrink-0 text-[11px] font-semibold uppercase tracking-wide opacity-70">
        Group:
      </span>
      <div className="min-w-0 flex-1" style={{ textTransform: 'none', letterSpacing: 0, fontWeight: 400 }}>
      <FocusGroupDropdown
        options={groups.groups.map((g) => ({ id: g.id, name: g.name, color: g.color }))}
        value={groups.active}
        menuAttributes={{ 'data-zen-focus-group-menu': '' }}
        onChange={(id) => {
          if (id === null) return
          try {
            bridge.call('focusGroups.set', id)
          } catch (err) {
            console.warn('[zen] picking a focus group failed:', err)
          }
        }}
      />
      </div>
    </div>
  )
}

/** The widget's Home (`agents.home`), re-read as its rows change. */
function useWidgetHome(bridge: ZenWidgetBridge, rows: ZenAgentRow[]): [string | null, (id: string) => void] {
  const [homeId, setHomeId] = useState<string | null>(() => bridge.call('agents.home') as string | null)
  useEffect(() => {
    setHomeId(bridge.call('agents.home') as string | null)
  }, [bridge, rows])
  const pick = (id: string): void => {
    bridge.call('agents.setHome', id)
    setHomeId(id)
  }
  return [homeId, pick]
}

// 0.46.5 activity SDK: the state words are @k2/activity's, the same ones
// every activity bar says.
const ACTIVITY_TEXT = {
  working: STATE_WORDS.working.toLowerCase(),
  monitoring: STATE_WORDS.monitoring.toLowerCase(),
  'needs-you': STATE_WORDS['needs-you'].toLowerCase(),
  unverifiable: STATE_WORDS.unverifiable.toLowerCase(),
  idle: STATE_WORDS.idle.toLowerCase(),
} as const

/** The one state a Zen dot shows, by the app's rank (plan-agent-status-
 *  unify-v1 Q4/S7: Zen keeps its circles, mapped to the same states):
 *  needs you > failed > done > working > monitoring > no update > idle. */
export type ZenDotState = 'needs-you' | 'failed' | 'done' | 'working' | 'monitoring' | 'unverifiable' | 'idle'

export function zenDotState(row: Pick<ZenAgentRow, 'activity' | 'unseen'>): ZenDotState | null {
  if (row.activity === null) return null
  if (row.activity === 'needs-you') return 'needs-you'
  if (row.unseen === 'failed') return 'failed'
  if (row.unseen === 'done') return 'done'
  return row.activity
}

const DOT_TITLE: Record<ZenDotState, string> = {
  'needs-you': STATE_WORDS['needs-you'],
  failed: 'Failed (not viewed yet)',
  done: 'Done (not viewed yet)',
  working: STATE_WORDS.working,
  monitoring: STATE_WORDS.monitoring,
  unverifiable: STATE_WORDS.unverifiable,
  idle: STATE_WORDS.idle,
}

/** The status mark on the avatar. Circles (Zen's own look), one shape per
 *  state: filled = needs you / working (pulsing), a ring with × = failed, a
 *  ring with ✓ = done, a hollow accent ring = monitoring, a dashed ring = no
 *  update, a thin muted ring = idle. */
export function ZenStatusDot({ row, size = 10 }: { row: ZenAgentRow; size?: number }): React.JSX.Element | null {
  const state = zenDotState(row)
  if (state === null) return null
  if (state === 'failed' || state === 'done') {
    const ink = state === 'failed' ? 'var(--zen-danger)' : 'var(--zen-ok)'
    return (
      <svg
        role="img"
        aria-label={DOT_TITLE[state]}
        data-zen-status-dot={state}
        width={size}
        height={size}
        viewBox="0 0 12 12"
        style={{ display: 'inline-block', flex: 'none' }}
      >
        <circle cx="6" cy="6" r="5" fill="var(--zen-surface)" stroke={ink} strokeWidth="1.75" />
        {state === 'failed' ? (
          <path d="M4.2 4.2 L7.8 7.8 M7.8 4.2 L4.2 7.8" stroke={ink} strokeWidth="1.5" strokeLinecap="round" fill="none" />
        ) : (
          <path d="M3.7 6.2 L5.3 7.8 L8.4 4.4" stroke={ink} strokeWidth="1.5" strokeLinecap="round" strokeLinejoin="round" fill="none" />
        )}
      </svg>
    )
  }
  const color = state === 'working' ? 'var(--zen-working)' : state === 'needs-you' ? 'var(--zen-needs-you)' : 'transparent'
  const border =
    state === 'idle'
      ? '1.5px solid var(--zen-text-muted)'
      : state === 'monitoring'
        ? '2px solid var(--zen-accent)'
        : state === 'unverifiable'
          ? '1.5px dashed var(--zen-text-muted)'
          : '2px solid var(--zen-surface)'
  return (
    <span
      role="img"
      aria-label={DOT_TITLE[state]}
      data-zen-status-dot={state}
      data-zen-pulse={state === 'working' ? '' : undefined}
      style={{
        display: 'inline-block',
        width: size,
        height: size,
        borderRadius: 999,
        background: color,
        border,
        boxSizing: 'border-box',
      }}
    />
  )
}

/** "99+" above 99; null at 0. */
function zenCountText(n: number): string | null {
  if (!Number.isFinite(n) || n <= 0) return null
  return n > 99 ? '99+' : String(Math.floor(n))
}

/** thread-read-v1: the row's unread count (accent; grey when muted) and
 *  cards waiting on you (the needs-you colour). Zen variables only (Z20). */
export function ZenUnreadPills({ unread }: { unread: NonNullable<ZenAgentRow['unread']> }): React.JSX.Element | null {
  const tip = useTip()
  const count = zenCountText(unread.unread)
  const waiting = zenCountText(unread.waiting)
  if (count === null && waiting === null) return null
  const pill: React.CSSProperties = {
    minWidth: '1.5em',
    padding: '0 0.4em',
    borderRadius: 999,
    fontSize: '0.7em',
    fontWeight: 700,
    lineHeight: '1.5em',
    textAlign: 'center',
  }
  return (
    <span className="flex flex-shrink-0 items-center" style={{ gap: 3 }} data-zen-unread="">
      {waiting !== null && (
        <span
          data-zen-unread-waiting={waiting}
          title={tip(`${unread.waiting} waiting on you`)}
          style={{ ...pill, background: 'var(--zen-needs-you)', color: 'var(--zen-accent-text)' }}
        >
          {waiting}
        </span>
      )}
      {count !== null && (
        <span
          data-zen-unread-count={count}
          data-muted={unread.muted ? 'true' : 'false'}
          title={tip(unread.muted ? `${count} unread (muted)` : `${count} unread`)}
          style={{
            ...pill,
            background: unread.muted ? 'var(--zen-text-muted)' : 'var(--zen-accent)',
            color: 'var(--zen-accent-text)',
          }}
        >
          {count}
        </span>
      )}
    </span>
  )
}

/** 0.46.4: what a row or pin does for the person's order and pins (absent:
 *  nothing, as before). */
interface ZenRowGestures {
  /** Press to drag (the shared row drag); absent when this zone can't move. */
  onMouseDown?(e: React.MouseEvent): void
  onClickCapture?(e: React.MouseEvent): void
  /** Alt+arrows move; Shift+F10 / the context-menu key open the menu. */
  onKeyDown(e: React.KeyboardEvent<HTMLButtonElement>): void
  onContextMenu(e: React.MouseEvent<HTMLButtonElement>): void
  /** The row being dragged (drawn as a ghost). */
  dragging: boolean
  /** Grid only: the drop mark on this cell's leading or trailing edge. */
  dropMark: 'before' | 'after' | null
  keyshortcuts: string
}

/** The 2px accent line in the gap a dragged row will land in (Zen tokens). */
function ZenDropLine(): React.JSX.Element {
  return (
    <li role="presentation" data-zen-agents-drop-line="" style={{ listStyle: 'none' }}>
      <div style={{ height: 2, margin: '0 12px', background: 'var(--zen-accent)', borderRadius: 1 }} />
    </li>
  )
}

function AgentRow({
  row,
  nowSec,
  onOpen,
  gestures,
}: {
  row: ZenAgentRow
  nowSec: number
  onOpen(address: string): void
  gestures?: ZenRowGestures
}): React.JSX.Element {
  const tip = useTip()
  const second = row.state !== 'ok'
    ? row.stateLabel
    : row.preview
      ? `${row.preview.mine ? 'You: ' : ''}${row.preview.text}`
      : null
  const muted = row.state !== 'ok'
  // Small, beside the word, only while the agent is busy (the finished
  // turn's numbers stay on an idle row; they aren't news).
  const busy = row.activity === 'working' || row.activity === 'monitoring' || row.activity === 'needs-you'
  const countsText = row.state === 'ok' && busy ? zenCountsText(row.counts) : null
  return (
    <li role="presentation" onMouseDown={gestures?.onMouseDown} onClickCapture={gestures?.onClickCapture}>
      <button
        type="button"
        role="option"
        aria-selected={row.selected}
        aria-keyshortcuts={gestures?.keyshortcuts}
        title={tip(row.detail ?? (row.server ? `${row.label} on ${row.server}` : row.label))}
        data-zen-agent-row={row.address}
        data-selected={row.selected ? '' : undefined}
        data-activity={row.activity ?? 'unknown'}
        data-state={row.state}
        data-row-drag-handle={gestures?.onMouseDown ? '' : undefined}
        data-zen-dragging={gestures?.dragging ? '' : undefined}
        onClick={() => onOpen(row.address)}
        onKeyDown={gestures?.onKeyDown}
        onContextMenu={gestures?.onContextMenu}
        className="flex w-full items-center gap-3 text-left"
        style={{
          padding: '10px 12px',
          borderRadius: 'var(--zen-radius)',
          color: 'var(--zen-text)',
          background: 'transparent',
          opacity: gestures?.dragging ? 0.4 : muted ? 0.72 : 1,
          cursor: 'default',
        }}
      >
        <span className="relative flex-shrink-0" style={{ width: 40, height: 40 }}>
          <ZenAgentAvatar
            label={row.label}
            url={row.avatarUrl}
            size={40}
            agentColor={row.selected ? null : row.color}
            background={row.selected ? 'var(--zen-accent)' : 'var(--zen-bubble-agent)'}
            color={row.selected ? 'var(--zen-accent-text)' : 'var(--zen-bubble-agent-text)'}
            fontSize="0.95em"
          />
          <span className="absolute" style={{ right: -1, bottom: -1, lineHeight: 0 }}>
            <ZenStatusDot row={row} size={12} />
          </span>
        </span>
        <span className="flex min-w-0 flex-1 flex-col" style={{ gap: 2 }}>
          <span className="flex min-w-0 items-baseline gap-2">
            <span className="truncate" style={{ fontWeight: 600 }} data-zen-agent-name="">
              {row.label}
            </span>
            {row.server && (
              <span
                className="flex-shrink-0 truncate"
                data-zen-server-tag=""
                {...ZEN_GLASS_PILL_PROPS}
                style={{
                  maxWidth: '9rem',
                  fontSize: '0.72em',
                  padding: '1px 7px',
                  borderRadius: 999,
                  border: '1px solid var(--zen-border)',
                  color: 'var(--zen-text-muted)',
                }}
              >
                {row.server}
              </span>
            )}
            <span className="ml-auto flex-shrink-0" style={{ fontSize: '0.75em', color: 'var(--zen-text-muted)' }}>
              {row.state === 'ok' && row.preview ? shortAge(row.preview.at, nowSec) : ''}
            </span>
            {row.unread ? <ZenUnreadPills unread={row.unread} /> : null}
          </span>
          <span className="flex min-w-0 items-center gap-2" style={{ fontSize: '0.86em' }}>
            <span
              className="min-w-0 flex-1 truncate"
              data-zen-preview={row.state === 'ok' && row.preview ? '' : undefined}
              style={{ color: 'var(--zen-text-muted)' }}
            >
              {second ?? ' '}
            </span>
            {countsText && (
              <span
                className="flex-shrink-0"
                data-zen-activity-counts=""
                style={{ fontSize: '0.78em', color: 'var(--zen-text-muted)' }}
              >
                {countsText}
              </span>
            )}
            {row.activity !== null && row.state === 'ok' && (
              <span
                className="flex-shrink-0"
                data-zen-activity={row.activity}
                style={{
                  fontSize: '0.85em',
                  color:
                    row.activity === 'working'
                      ? 'var(--zen-working)'
                      : row.activity === 'needs-you'
                        ? 'var(--zen-needs-you)'
                        : row.activity === 'monitoring'
                          ? 'var(--zen-accent)'
                          : 'var(--zen-text-muted)',
                  fontWeight: row.activity === 'idle' || row.activity === 'unverifiable' ? 400 : 600,
                }}
              >
                {ACTIVITY_TEXT[row.activity]}
              </span>
            )}
          </span>
        </span>
      </button>
    </li>
  )
}

/** One pinned agent in the grid: its picture with the status mark, its
 *  name, and while it's busy the status word under it. */
function PinCell({
  row,
  avatarPx,
  onOpen,
  gestures,
}: {
  row: ZenAgentRow
  avatarPx: number
  onOpen(address: string): void
  gestures?: ZenRowGestures
}): React.JSX.Element {
  const tip = useTip()
  const busy = row.state === 'ok' && (row.activity === 'working' || row.activity === 'monitoring' || row.activity === 'needs-you')
  const tone =
    row.activity === 'working' ? 'var(--zen-working)' : row.activity === 'needs-you' ? 'var(--zen-needs-you)' : 'var(--zen-accent)'
  const dotPx = Math.max(10, Math.round(avatarPx * 0.24))
  const spoken = `Pinned ${row.label}${busy && row.activity ? `, ${ACTIVITY_TEXT[row.activity]}` : row.state !== 'ok' && row.stateLabel ? `, ${row.stateLabel}` : ''}`
  const mark = gestures?.dropMark ?? null
  return (
    <li
      role="presentation"
      className="min-w-0"
      data-zen-pin-drop={mark ?? undefined}
      onMouseDown={gestures?.onMouseDown}
      onClickCapture={gestures?.onClickCapture}
      style={
        mark
          ? { boxShadow: mark === 'before' ? '-10px 0 0 -8px var(--zen-accent)' : '10px 0 0 -8px var(--zen-accent)' }
          : undefined
      }
    >
      <button
        type="button"
        role="option"
        aria-selected={row.selected}
        aria-label={spoken}
        aria-keyshortcuts={gestures?.keyshortcuts}
        title={tip(row.detail ?? (row.server ? `${row.label} on ${row.server}` : row.label))}
        data-zen-pin={row.address}
        data-selected={row.selected ? '' : undefined}
        data-activity={row.activity ?? 'unknown'}
        data-state={row.state}
        data-row-drag-handle={gestures?.onMouseDown ? '' : undefined}
        data-zen-dragging={gestures?.dragging ? '' : undefined}
        onClick={() => onOpen(row.address)}
        onKeyDown={gestures?.onKeyDown}
        onContextMenu={gestures?.onContextMenu}
        className="flex w-full min-w-0 flex-col items-center text-center cursor-pointer"
        style={{
          padding: 0,
          background: 'transparent',
          color: 'var(--zen-text)',
          opacity: gestures?.dragging ? 0.4 : row.state !== 'ok' ? 0.72 : 1,
        }}
      >
        <span
          className="relative inline-flex"
          data-zen-pin-avatar=""
          style={{
            marginBottom: 6,
            borderRadius: 999,
            boxShadow: row.selected ? '0 0 0 2px var(--zen-surface), 0 0 0 4px var(--zen-accent)' : 'none',
          }}
        >
          <ZenAgentAvatar
            label={row.label}
            url={row.avatarUrl}
            size={avatarPx}
            agentColor={row.color}
            background="var(--zen-bubble-agent)"
            color="var(--zen-bubble-agent-text)"
            fontSize={`${Math.max(12, Math.round(avatarPx * 0.35))}px`}
          />
          <span className="absolute" style={{ right: 1, bottom: 1, lineHeight: 0 }}>
            <ZenStatusDot row={row} size={dotPx} />
          </span>
          {row.unread ? (
            // 0.46.1: the unread / waiting counts at the picture's top right.
            <span className="absolute" data-zen-pin-unread="" style={{ right: -6, top: -4 }}>
              <ZenUnreadPills unread={row.unread} />
            </span>
          ) : null}
        </span>
        <span className="block w-full truncate" data-zen-pin-name="" style={{ fontSize: '0.8em', maxWidth: 110 }}>
          {row.label}
        </span>
        {busy && row.activity && (
          <span className="block w-full truncate" data-zen-pin-activity={row.activity} style={{ fontSize: '0.72em', color: tone, maxWidth: 110 }}>
            {ACTIVITY_TEXT[row.activity]}
          </span>
        )}
      </button>
    </li>
  )
}

/** Garden 1's pin grid (`pins`): three across, more rows as you pin more;
 *  one or two pins centred, a partial last row left-aligned. */
function PinGrid({
  rows,
  onOpen,
  gestureFor,
}: {
  rows: ZenAgentRow[]
  onOpen(address: string): void
  gestureFor?: (index: number, row: ZenAgentRow) => ZenRowGestures | undefined
}): React.JSX.Element {
  const ref = useRef<HTMLUListElement | null>(null)
  const [width, setWidth] = useState(0)
  useLayoutEffect(() => {
    const el = ref.current
    if (!el) return
    const measure = (): void => {
      const cs = typeof getComputedStyle === 'function' ? getComputedStyle(el) : null
      const pad = cs ? (parseFloat(cs.paddingLeft) || 0) + (parseFloat(cs.paddingRight) || 0) : 0
      setWidth(el.clientWidth - pad)
    }
    measure()
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(measure)
    ro.observe(el)
    return () => ro.disconnect()
  }, [])
  const avatarPx = zenPinAvatarPx(width)
  return (
    <ul
      ref={ref}
      role="listbox"
      aria-label="Pinned agents"
      data-zen-pins=""
      data-zen-pin-count={rows.length}
      className="grid flex-shrink-0"
      style={{
        gridTemplateColumns: zenPinGridColumns(rows.length),
        justifyContent: zenPinGridCentred(rows.length) ? 'center' : undefined,
        gap: `${ZEN_PIN_ROW_GAP}px ${ZEN_PIN_COL_GAP}px`,
        padding: `6px 18px ${ZEN_PIN_GRID_BOTTOM_PX}px`,
        margin: 0,
      }}
    >
      {rows.map((row, i) => (
        <PinCell key={row.address} row={row} avatarPx={avatarPx} onOpen={onOpen} gestures={gestureFor?.(i, row)} />
      ))}
    </ul>
  )
}

/** One item of a row's menu (0.46.4). */
interface ZenRowMenuItem {
  id: 'pin' | 'unpin' | 'up' | 'down' | 'reset-order' | 'workspace-pins'
  label: string
  disabled?: string | null
  run(): void
}

/** A row's menu: right-click, Shift+F10 or the context-menu key. Focus goes
 *  to its first item; ↑ / ↓ move and wrap; Esc closes and puts focus back on
 *  the row; Tab or a click outside closes it. */
function ZenRowMenu({
  anchor,
  label,
  items,
  onClose,
}: {
  anchor: HTMLElement
  label: string
  items: ZenRowMenuItem[]
  onClose(refocus: boolean): void
}): React.ReactPortal | null {
  const tip = useTip()
  const menu = useAnchoredMenu<HTMLElement>({ open: true, onClose: () => onClose(false), gap: 4, width: 'min', minWidth: 200 })
  menu.anchorRef.current = anchor
  const listRef = useRef<HTMLDivElement | null>(null)
  const enabled = (): HTMLButtonElement[] =>
    Array.from(listRef.current?.querySelectorAll<HTMLButtonElement>('button[role="menuitem"]:not([disabled])') ?? [])
  useEffect(() => {
    enabled()[0]?.focus()
  }, [])
  const onKeyDown = (e: React.KeyboardEvent): void => {
    if (e.key === 'Escape') {
      e.preventDefault()
      e.stopPropagation()
      onClose(true)
      return
    }
    if (e.key === 'Tab') {
      onClose(false)
      return
    }
    if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return
    e.preventDefault()
    const list = enabled()
    if (list.length === 0) return
    const at = list.findIndex((b) => b === document.activeElement)
    const next = e.key === 'ArrowDown' ? (at + 1) % list.length : (at <= 0 ? list.length : at) - 1
    list[next].focus()
  }
  return menu.portal(
    <div
      ref={(el) => {
        listRef.current = el
        menu.menuRef(el)
      }}
      role="menu"
      aria-label={`${label}: order and pins in this Garden`}
      data-zen-agent-menu=""
      {...ZEN_TILE_RAISED_PROPS}
      data-placement={menu.placement}
      className="no-drag flex flex-col"
      onKeyDown={onKeyDown}
      style={{
        ...menu.style,
        padding: 4,
        gap: 2,
        background: 'var(--zen-surface-raised)',
        border: '1px solid var(--zen-border)',
        borderRadius: 'var(--zen-radius)',
        boxShadow: '0 10px 30px rgba(0, 0, 0, 0.14)',
        color: 'var(--zen-text)',
      }}
    >
      {items.map((it) => (
        <button
          key={it.id}
          type="button"
          role="menuitem"
          data-zen-agent-menu-item={it.id}
          disabled={Boolean(it.disabled)}
          title={tip(it.disabled ?? undefined)}
          onClick={() => {
            onClose(true)
            it.run()
          }}
          className="flex w-full items-center text-left cursor-pointer"
          style={{
            minHeight: 28,
            padding: '4px 10px',
            borderRadius: 'calc(var(--zen-radius) - 4px)',
            color: it.disabled ? 'var(--zen-text-muted)' : 'var(--zen-text)',
            background: 'transparent',
          }}
        >
          {it.label}
        </button>
      ))}
    </div>,
  )
}

/** The list's last row: Add agent (bottom left of the widget). */
function AddAgentRow({ bridge }: { bridge: ZenWidgetBridge }): React.JSX.Element {
  const tip = useTip()
  const { ref, onClick } = useZenAddAgentClick(bridge)
  return (
    <div className="flex flex-shrink-0 items-center" data-zen-agents-footer="" style={{ padding: '0 8px 10px' }}>
      <button
        ref={ref}
        type="button"
        aria-haspopup="dialog"
        title={tip('Add an agent to this group')}
        onClick={onClick}
        data-zen-add-agent=""
        data-zen-soft-button=""
        className="no-drag flex items-center gap-3 text-left cursor-pointer"
        style={{
          padding: '8px 12px',
          borderRadius: 'var(--zen-radius)',
          color: 'var(--zen-text-muted)',
          background: 'transparent',
        }}
      >
        {/* The "+" at full ink at rest, like the header pills' text
            (`--zen-text`): K2 Companion's Agents bottom-bar plus is white
            like its header bubbles' icons (Rosson 2026-10-18). The words
            stay muted. */}
        <span
          aria-hidden
          data-zen-add-agent-plus=""
          className="flex flex-shrink-0 items-center justify-center"
          style={{ width: 28, height: 28, borderRadius: 999, border: '1.5px dashed var(--zen-border)', color: 'var(--zen-text)' }}
        >
          <svg width="12" height="12" viewBox="0 0 12 12" aria-hidden>
            <path d="M6 1.5v9M1.5 6h9" fill="none" stroke="currentColor" strokeWidth="1.6" strokeLinecap="round" />
          </svg>
        </span>
        <span style={{ fontWeight: 600, fontSize: '0.9em' }}>Add agent</span>
      </button>
    </div>
  )
}

export function ZenAgentsWidget({ bridge, decl }: ZenWidgetProps): React.JSX.Element {
  const all = useZenRows(bridge)
  const nowSec = useNowSec()
  const workspaces = zenAgentsSource(decl.props) === 'workspaces'
  // 0.46.3 r10: list mode (`list-from`; ignored in the Agents rail view).
  const listMode = !workspaces && propString(decl.props, 'list-from') !== null
  // List mode's rows off the list that need you come flagged `offList`:
  // counted in the footer, never drawn.
  const rows = listMode ? all.filter((r) => !r.offList) : all
  const othersNeedYou = listMode ? all.length - rows.length : 0
  const [homeId, pickHome] = useWidgetHome(bridge, rows)
  const groups = useFocusGroups(bridge, workspaces)
  const picker = !workspaces && !listMode && homePickerOn(decl.props)
  // `mode: "home"` shows the whole Home even when `agent` is set.
  const agent = decl.props.mode === 'home' || listMode ? null : propString(decl.props, 'agent')
  // Home names only when they show (the picker, or the single-agent note).
  const homes = picker || (agent && rows.length === 0) ? bridge.homes.list() : []
  const home = homes.find((h) => h.id === homeId) ?? null
  // 0.45.6 Garden 1: the pin grid (`pins`, not in one-agent mode) and
  // "Recent agents first" (the Garden's own setting, this computer).
  // 0.46.0: `recent-first` is the Garden's default (the person's own
  // choice on this computer wins); `pin-limit` caps the grid. Both unset on
  // an older daemon: today's behaviour.
  const recentFirstDefault = zenRecentFirstProp(decl.props)
  // Recent agents first is off in list mode: the list's order wins (CA13).
  const recentFirst = useZenRecentFirst(recentFirstDefault) && !listMode
  const sent = useZenRecentFirstStore((s) => s.sent)
  const pinsOn = decl.props.pins === true && !agent
  const pinLimit = zenPinLimit(decl.props)
  // 0.46.4: the person's order and pins for this Garden, on this computer
  // (the daemon's; agents read, never set). Not in one-agent mode.
  const gardenId = bridge.gardens.current()?.id ?? ''
  const personal = !agent && gardenId !== ''
  useEffect(() => (personal ? retainZenAgentsOrderLive() : undefined), [personal])
  const orderStatus = useZenAgentsOrderStore((s) => s.status)
  const storedView = useZenAgentsOrderStore((s) => s.byGarden[gardenId])
  const view = personal ? (storedView ?? ZEN_AGENTS_VIEW_UNSET) : ZEN_AGENTS_VIEW_UNSET
  const editable = personal && orderStatus === 'ready'
  const ordered = orderZenAgentRows(rows, view.order)
  const isPinned = (r: ZenAgentRow): boolean => zenRowPinned(r, view.pins)
  const { pins, list } = zenAgentsDisplay(ordered, { grid: pinsOn, recentFirst, sent, limit: pinLimit, isPinned })
  const settingsOn = decl.props.settings === true
  // ⌘↑ / ⌘↓ walk what's drawn: the grid, then the list.
  const rowsRef = useRef(rows)
  rowsRef.current = [...pins, ...list]
  const open = (address: string): void => {
    void Promise.resolve()
      .then(() => bridge.call('conversation.open', address))
      .catch((err: unknown) => console.warn('[zen] open conversation failed:', err))
  }
  const openRef = useRef(open)
  openRef.current = open
  // A row the person clicked: open it, and put the caret in its box.
  const pick = (address: string): void => {
    requestZenComposeFocus(address)
    open(address)
  }

  // An agent added through this widget's Add agent: open it the same way.
  const added = useZenAddAgentStore((s) => s.added)
  const handledAdd = useRef(added?.seq ?? 0)
  useEffect(() => {
    if (!added || added.seq === handledAdd.current) return
    handledAdd.current = added.seq
    if (added.viewKey !== zenGardenHomeKey(gardenId, decl.id)) return
    requestZenComposeFocus(added.address)
    openRef.current(added.address)
  }, [added, gardenId, decl.id])

  // Z32: ⌘↑ / ⌘↓ move between conversations.
  useEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      if (!e.metaKey || e.shiftKey || e.altKey || e.ctrlKey) return
      if (e.key !== 'ArrowUp' && e.key !== 'ArrowDown') return
      const list = rowsRef.current
      if (list.length === 0) return
      e.preventDefault()
      const at = list.findIndex((r) => r.selected)
      const next =
        at < 0 ? (e.key === 'ArrowDown' ? 0 : list.length - 1) : Math.max(0, Math.min(list.length - 1, at + (e.key === 'ArrowDown' ? 1 : -1)))
      if (next !== at) openRef.current(list[next].address)
    }
    window.addEventListener('keydown', onKey)
    return () => window.removeEventListener('keydown', onKey)
  }, [])

  // ── 0.46.4: the person's order and pins (drag, Alt+arrows, the row menu) ──
  const rootRef = useRef<HTMLDivElement | null>(null)
  const rowDrag = useRowDragReorder<'pins' | 'list'>()
  const [menuFor, setMenuFor] = useState<{ address: string; el: HTMLElement } | null>(null)
  const [spoken, setSpoken] = useState('')
  // With Recent agents first on, the list is ordered by recency: only the
  // pin grid moves.
  const listMovable = editable && !recentFirst
  const zoneRows = (zone: 'pins' | 'list'): ZenAgentRow[] => (zone === 'pins' ? pins : list)
  const zoneMovable = (zone: 'pins' | 'list'): boolean => (zone === 'pins' ? editable : listMovable) && zoneRows(zone).length > 1
  const labelOf = (address: string): string => rows.find((r) => r.address === address)?.label ?? address
  const focusRow = (address: string): void => {
    const root = rootRef.current
    if (!root) return
    const el = Array.from(root.querySelectorAll<HTMLElement>('[data-zen-agent-row], [data-zen-pin]')).find(
      (e) => (e.getAttribute('data-zen-agent-row') ?? e.getAttribute('data-zen-pin')) === address,
    )
    el?.focus()
  }
  const moveRow = (address: string, target: ZenAgentsMoveTarget, refocus: boolean): void => {
    const next = moveZenAddress(
      ordered.map((r) => r.address),
      address,
      target,
    )
    if (!next) return
    void setZenAgentsView(gardenId, { order: mergeZenAgentsOrder(view.order, next) })
    if (refocus) requestAnimationFrame(() => focusRow(address))
  }
  const moveBy = (zone: 'pins' | 'list', address: string, delta: -1 | 1): boolean => {
    const zr = zoneRows(zone)
    const i = zr.findIndex((r) => r.address === address)
    const j = i + delta
    if (i < 0 || j < 0 || j >= zr.length) return false
    moveRow(address, delta < 0 ? { before: zr[j].address } : { after: zr[j].address }, true)
    setSpoken(`${labelOf(address)} moved ${delta < 0 ? 'up' : 'down'}`)
    return true
  }
  const dropIn = (zone: 'pins' | 'list', from: number, gap: number): void => {
    const zr = zoneRows(zone)
    if (dropTargetIndex(from, gap) === null || !zr[from] || zr.length === 0) return
    const target = gap >= zr.length ? { after: zr[zr.length - 1].address } : { before: zr[gap].address }
    moveRow(zr[from].address, target, false)
  }
  const togglePin = (address: string): void => {
    const was = zenRowPinned(rows.find((r) => r.address === address) ?? { address }, view.pins)
    void setZenAgentsView(gardenId, { pins: toggleZenPin(view.pins, rows, address) })
    setSpoken(`${labelOf(address)} ${was ? 'unpinned' : 'pinned'} in this Garden`)
  }
  const menuItems = (address: string): ZenRowMenuItem[] => {
    if (!editable) return []
    const items: ZenRowMenuItem[] = []
    const row = rows.find((r) => r.address === address)
    if (!row) return items
    if (pinsOn) {
      const pinned = isPinned(row)
      items.push({
        id: pinned ? 'unpin' : 'pin',
        label: pinned ? 'Unpin in this Garden' : 'Pin in this Garden',
        run: () => togglePin(address),
      })
    }
    const zone: 'pins' | 'list' = pins.some((r) => r.address === address) ? 'pins' : 'list'
    const zr = zoneRows(zone)
    const i = zr.findIndex((r) => r.address === address)
    const why = zone === 'list' && recentFirst ? 'Recent agents first orders this list' : null
    items.push({
      id: 'up',
      label: 'Move up',
      disabled: why ?? (i <= 0 ? 'Already first' : null),
      run: () => moveBy(zone, address, -1),
    })
    items.push({
      id: 'down',
      label: 'Move down',
      disabled: why ?? (i < 0 || i >= zr.length - 1 ? 'Already last' : null),
      run: () => moveBy(zone, address, 1),
    })
    if (view.order !== null) {
      items.push({
        id: 'reset-order',
        label: listMode ? 'Reset to the list’s order' : workspaces ? 'Reset order' : 'Reset to the group’s order',
        run: () => {
          void setZenAgentsView(gardenId, { order: null })
          setSpoken('Order reset')
        },
      })
    }
    if (pinsOn && view.pins !== null) {
      items.push({
        id: 'workspace-pins',
        label: 'Use the agents’ own pins',
        run: () => {
          void setZenAgentsView(gardenId, { pins: null })
          setSpoken('This Garden shows the agents’ own pins again')
        },
      })
    }
    return items
  }
  const openMenu = (address: string, el: HTMLElement): boolean => {
    if (menuItems(address).length === 0) return false
    setMenuFor({ address, el })
    return true
  }
  const gesturesFor = (zone: 'pins' | 'list', index: number, row: ZenAgentRow): ZenRowGestures | undefined => {
    if (!editable) return undefined
    const movable = zoneMovable(zone)
    const zr = zoneRows(zone)
    return {
      onMouseDown: movable
        ? (e) =>
            rowDrag.onRowMouseDown(e, {
              zone,
              index,
              container: () => rootRef.current?.querySelector(zone === 'pins' ? '[data-zen-pins]' : '[data-zen-agents-list]') ?? null,
              rowSelector: zone === 'pins' ? '[data-zen-pin]' : '[data-zen-agent-row]',
              gapAt:
                zone === 'pins'
                  ? (container, x, y) =>
                      zenGridGapAt(
                        Array.from(container.querySelectorAll('[data-zen-pin]')).map((el) => el.getBoundingClientRect()),
                        x,
                        y,
                      )
                  : undefined,
              onDrop: (from, gap) => dropIn(zone, from, gap),
            })
        : undefined,
      onClickCapture: movable ? rowDrag.onRowClickCapture : undefined,
      onKeyDown: (e) => {
        if ((e.shiftKey && e.key === 'F10') || e.key === 'ContextMenu') {
          if (openMenu(row.address, e.currentTarget)) e.preventDefault()
          return
        }
        if (!e.altKey || e.metaKey || e.ctrlKey || e.shiftKey || !movable) return
        const delta = e.key === 'ArrowUp' || e.key === 'ArrowLeft' ? -1 : e.key === 'ArrowDown' || e.key === 'ArrowRight' ? 1 : 0
        if (delta === 0) return
        e.preventDefault()
        e.stopPropagation()
        moveBy(zone, row.address, delta)
      },
      onContextMenu: (e) => {
        if (openMenu(row.address, e.currentTarget)) e.preventDefault()
      },
      dragging: rowDrag.isDragging(zone, index),
      dropMark:
        zone !== 'pins'
          ? null
          : rowDrag.showsDropLineAt('pins', index)
            ? 'before'
            : index === zr.length - 1 && rowDrag.showsDropLineAt('pins', zr.length)
              ? 'after'
              : null,
      keyshortcuts: movable ? 'Alt+ArrowUp Alt+ArrowDown Shift+F10' : 'Shift+F10',
    }
  }
  const menuRow = menuFor ? rows.find((r) => r.address === menuFor.address) : undefined
  const openItems = menuFor && menuRow ? menuItems(menuFor.address) : []

  return (
    <div
      ref={rootRef}
      className="flex h-full min-h-0 w-full flex-col"
      data-zen-widget="agents"
      data-zen-widget-id={decl.id}
      data-zen-agents-mode={listMode ? 'list' : agent ? 'agent' : 'home'}
      data-zen-agents-source={workspaces ? 'workspaces' : 'home'}
      data-zen-agents-home={homeId ?? undefined}
      data-zen-agents-own-order={view.order !== null ? '' : undefined}
      data-zen-agents-garden-pins={view.pins !== null ? '' : undefined}
      data-zen-agents-editable={editable ? '' : undefined}
    >
      <ZenWidgetStyles />
      <div
        className="flex flex-shrink-0 items-center justify-between gap-3"
        style={{
          padding: '14px 18px 6px',
          fontSize: '0.78em',
          fontWeight: 600,
          letterSpacing: '0.04em',
          textTransform: 'uppercase',
          color: 'var(--zen-text-muted)',
        }}
      >
        <span>{agent ? 'Agent' : 'Agents'}</span>
        {picker && <HomePicker homes={homes} current={home} onPick={pickHome} />}
        {groups?.enabled && <FocusGroupPicker bridge={bridge} groups={groups} />}
        {settingsOn && (
          <ZenGardenSettingsButton
            gardenId={gardenId || null}
            pinsOn={pinsOn}
            pinLimit={pinLimit}
            recentFirstDefault={recentFirstDefault}
          />
        )}
      </div>
      {rows.length === 0 ? (
        <div
          className="flex flex-1 items-center justify-center text-center"
          data-zen-agents-empty=""
          style={{ padding: 24, color: 'var(--zen-text-muted)' }}
        >
          {workspaces
            ? groups?.enabled
              ? ZEN_EMPTY_FOCUS_GROUP
              : ZEN_EMPTY_SERVER
            : listMode
              ? ZEN_EMPTY_LIST
              : agent
                ? zenAgentNotOnHome(agent, home?.name ?? 'this group')
                : ZEN_EMPTY_HOME}
        </div>
      ) : (
        // One scroller: the pin grid scrolls away with the list.
        <div data-zen-agents-scroll="" className="flex min-h-0 flex-1 flex-col overflow-y-auto">
          {pins.length > 0 && (
            <PinGrid
              rows={pins.map((row) => displayRow(row, decl.props))}
              onOpen={pick}
              gestureFor={(i, row) => gesturesFor('pins', i, row)}
            />
          )}
          <ul
            role="listbox"
            aria-label="Agents"
            data-zen-agents-list=""
            data-zen-agents-order={recentFirst ? 'recent-first' : 'home'}
            className="flex flex-shrink-0 flex-col"
            style={{ padding: '2px 8px 10px', gap: 2, margin: 0 }}
          >
            {list.map((row, i) => (
              <Fragment key={row.address}>
                {rowDrag.showsDropLineAt('list', i) && <ZenDropLine />}
                <AgentRow
                  row={displayRow(row, decl.props)}
                  nowSec={nowSec}
                  onOpen={pick}
                  gestures={gesturesFor('list', i, row)}
                />
              </Fragment>
            ))}
            {rowDrag.showsDropLineAt('list', list.length) && <ZenDropLine />}
          </ul>
        </div>
      )}
      {menuFor && menuRow && openItems.length > 0 && (
        <ZenRowMenu
          anchor={menuFor.el}
          label={menuRow.label}
          items={openItems}
          onClose={(refocus) => {
            const el = menuFor.el
            setMenuFor(null)
            if (refocus && el.isConnected) el.focus()
          }}
        />
      )}
      {editable && (
        <div
          role="status"
          aria-live="polite"
          data-zen-agents-spoken=""
          style={{ position: 'absolute', width: 1, height: 1, overflow: 'hidden', clip: 'rect(0 0 0 0)', whiteSpace: 'nowrap' }}
        >
          {spoken}
        </div>
      )}
      {listMode && othersNeedYou > 0 && (
        <div
          className="flex flex-shrink-0 items-center"
          data-zen-agents-others-need-you={othersNeedYou}
          role="status"
          aria-live="polite"
          style={{ padding: '4px 18px 12px', fontSize: '0.82em', fontWeight: 600, color: 'var(--zen-needs-you)' }}
        >
          {zenOthersNeedYou(othersNeedYou)}
        </div>
      )}
      {!agent && !workspaces && !listMode && bridge.caps.has('agents:add') && <AddAgentRow bridge={bridge} />}
    </div>
  )
}
