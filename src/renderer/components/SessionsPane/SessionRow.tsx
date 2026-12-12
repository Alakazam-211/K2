// One session's row, shared by the floating pane and the tray: its avatar
// (the name's first letter on a presence colour; no vendor logos), its name
// (Primary with the pin), its unread dot and state, then the CLI and model,
// and the brief's title. The pane's row shows ⋯ on hover or focus in the
// state's place; the tray's row is the phone's: name, a state line, a tick
// on the one shown.

import { EllipsisIcon, CheckIcon } from 'lucide-react'
import { PinIcon } from '@/components/icons/K2Icons'
import { StatusGlyph, WorkingGrid } from '@/components/AgentStatus/StatusGlyphs'
import type { SessionItem } from '@/lib/sessions-model'
import { useTip } from '@/lib/tip'
import { PRESENCE_TOKEN, type PresenceSlot } from '@/lib/live-view/shared/presence-slots'

/** The avatars' colours, in list order (Primary first). */
const SLOTS: readonly PresenceSlot[] = [1, 3, 2, 4]

export function sessionSlot(index: number): string {
  return PRESENCE_TOKEN[SLOTS[index % SLOTS.length]]
}

export function SessionAvatar({ item, color }: { item: SessionItem; color: string }): React.JSX.Element {
  const letter = (item.name.trim()[0] ?? '?').toUpperCase()
  return (
    <span data-session-avatar="" data-k2-chamfer="chip" aria-hidden="true" style={{ background: color }}>
      {letter}
    </span>
  )
}

function StateMark({ item }: { item: SessionItem }): React.JSX.Element | null {
  if (item.state === 'needs-you') return <StatusGlyph status="needs-you" size={12} />
  if (item.state === 'working') return <WorkingGrid size={12} />
  return null
}

export function SessionRow({
  id,
  item,
  color,
  selected,
  active,
  menuOpen,
  onPick,
  onMenu,
}: {
  id: string
  item: SessionItem
  color: string
  selected: boolean
  active: boolean
  menuOpen: boolean
  onPick: (item: SessionItem) => void
  onMenu: (item: SessionItem) => void
}): React.JSX.Element {
  const tip = useTip()
  return (
    <div
      id={id}
      role="option"
      aria-selected={selected}
      data-session-row=""
      data-session={item.agentName}
      data-state={item.state}
      data-active={active ? '' : undefined}
      data-menu-open={menuOpen ? '' : undefined}
      onClick={() => onPick(item)}
      onContextMenu={(e) => {
        e.preventDefault()
        onMenu(item)
      }}
    >
      <SessionAvatar item={item} color={color} />
      <div data-session-text="">
        <div data-session-l1="">
          <span data-session-name="">{item.name}</span>
          {item.kind === 'primary' ? (
            <span data-session-pin="" title={tip("The workspace's primary session")}>
              <PinIcon size={11} />
            </span>
          ) : null}
          {item.unread > 0 ? (
            <span data-session-unread="" data-muted={item.unreadMuted ? '' : undefined} role="img" aria-label="Unread" />
          ) : null}
          <span data-session-state={item.state}>
            <StateMark item={item} />
            {item.stateText}
          </span>
          <button
            type="button"
            tabIndex={-1}
            data-session-more=""
            data-k2-chamfer="chip"
            aria-label={`More for ${item.name}`}
            onClick={(e) => {
              e.stopPropagation()
              onMenu(item)
            }}
          >
            <EllipsisIcon size={14} aria-hidden="true" />
          </button>
        </div>
        <p data-session-l2="">
          <span data-session-cli="">{item.detail}</span>
          {item.age ? (
            <span data-session-age="" title={tip(`Working for ${item.age}`)}>
              {item.age}
            </span>
          ) : null}
        </p>
        {item.line3 ? <p data-session-l3="">{item.line3}</p> : null}
      </div>
    </div>
  )
}

export function TrayRow({
  id,
  item,
  color,
  selected,
  active,
  onPick,
  onMenu,
}: {
  id: string
  item: SessionItem
  color: string
  selected: boolean
  active: boolean
  onPick: (item: SessionItem) => void
  onMenu: (item: SessionItem) => void
}): React.JSX.Element {
  const state = item.state === 'needs-you' || item.state === 'working' ? item.state : 'idle'
  return (
    <div
      id={id}
      role="option"
      aria-selected={selected}
      data-tray-row=""
      data-session={item.agentName}
      data-active={active ? '' : undefined}
      onClick={() => onPick(item)}
      onContextMenu={(e) => {
        e.preventDefault()
        onMenu(item)
      }}
    >
      <SessionAvatar item={item} color={color} />
      <span data-tray-text="">
        <span data-tray-name="">
          {item.name}
          {item.kind === 'primary' ? (
            <span data-session-pin="">
              <PinIcon size={11} />
            </span>
          ) : null}
          {item.unread > 0 ? (
            <span data-session-unread="" data-muted={item.unreadMuted ? '' : undefined} role="img" aria-label="Unread" />
          ) : null}
        </span>
        <span data-tray-state={state}>
          {state === 'needs-you' ? (
            <span data-tray-glyph="" aria-hidden="true">
              <StatusGlyph status="needs-you" size={12} />
            </span>
          ) : (
            <i aria-hidden="true" />
          )}
          {item.stateText}
        </span>
      </span>
      {selected ? (
        <span data-tray-tick="">
          <CheckIcon size={14} strokeWidth={2.5} aria-hidden="true" />
        </span>
      ) : null}
    </div>
  )
}
