// Home → Projects across servers (H4; K2 Design's spec §2.1, §2.3): the
// pieces Home mode adds to the Projects nav.
//
//   - "Added · drag to reorder": the projects you added from your other
//     servers, in your synced order (`useHomeProjectsStore`). Each row is
//     today's project row with its server's tag after the name and the
//     waiting and unread pills from THAT server's read; a server that
//     didn't answer keeps the saved name, a red light and no counts; a
//     project its server no longer lists says "Removed".
//   - Reorder: drag by the grip (transform only), ⌥↑ / ⌥↓ on a focused row,
//     or the menu; each move is announced in a polite live region.
//   - The row's menu: Open, Move up, Move down, Manage on <server> ↗ (the
//     window switches there), Remove from Home (only your Homes item goes).
//   - The foot: "Add from another server", which opens the picker.
//
// No request here: the rows render from `home-projects-live`'s last read.

import React, { useCallback, useEffect, useRef, useState } from 'react'
import { useStore } from 'zustand'
import { showContextMenu } from '@/lib/context-menu'
import { cx } from '@/components/ui'
import { SETTING_LIST_ROW_HOVER, AVATAR_ROUND } from '@/components/Settings/controls/SettingControls'
import { UnreadBadge } from '@/components/common/UnreadBadge'
import { HomeServerTag } from '@/components/Feedback/HomeTicketsView'
import { roomFailureActions } from '@/components/Home/room/RoomFailure'
import ProjectGroupAvatar from './ProjectGroupAvatar'
import { agentCountText } from './project-settings'
import { useHomeProjectsStore, type AddedProject } from '@/stores/home-projects'
import { homeProjectsLive, homeServerLabel } from '@/stores/home-projects-live-instance'
import {
  addedRowView,
  dropIndex,
  movedAnnouncement,
  moveItem,
  type AddedRowView,
} from '@/lib/home-projects-view'
import { useToastStore } from '@/stores/toast'

/** Focus an Added row by its address (after a move or an add). */
export function focusAddedRow(address: string): void {
  requestAnimationFrame(() => {
    document.querySelector<HTMLElement>(`[data-added-project="${CSS.escape(address)}"]`)?.focus()
  })
}

/** Move an Added row and say so in the live region. */
function moveAdded(address: string, delta: -1 | 1, name: string, announce: (text: string) => void): void {
  const st = useHomeProjectsStore.getState()
  if (!st.move(address, delta)) return
  const list = useHomeProjectsStore.getState().projects
  const at = list.findIndex((p) => p.address === address)
  announce(movedAnnouncement(name, at, list.length))
  focusAddedRow(address)
}

/** Remove an Added row from Home (only your item; the project stays). */
function removeAdded(view: AddedRowView): void {
  if (!useHomeProjectsStore.getState().remove(view.address)) return
  const live = homeProjectsLive()
  if (live.store.getState().selected === view.address) live.select(null)
  useToastStore.getState().addToast(`Removed ${view.name} from your Home.`, 'success')
}

/** "Manage on <server>": the window switches to that server. */
export function manageOnServer(hostKey: string): void {
  roomFailureActions(hostKey).openServer()
}

function GripIcon(): React.JSX.Element {
  return (
    <svg aria-hidden="true" viewBox="0 0 12 12" className="w-3 h-3 block" fill="currentColor">
      <circle cx="4" cy="3" r="1" />
      <circle cx="8" cy="3" r="1" />
      <circle cx="4" cy="6" r="1" />
      <circle cx="8" cy="6" r="1" />
      <circle cx="4" cy="9" r="1" />
      <circle cx="8" cy="9" r="1" />
    </svg>
  )
}

function AddedRow({
  view,
  selected,
  index,
  total,
  onOpen,
  announce,
  onGripDown,
  dragOffset,
}: {
  view: AddedRowView
  selected: boolean
  index: number
  total: number
  onOpen: () => void
  announce: (text: string) => void
  onGripDown: (e: React.PointerEvent) => void
  /** px the row is lifted by while dragged (transform only), else null. */
  dragOffset: number | null
}): React.JSX.Element {
  const server = homeServerLabel(view.hostKey)
  const dim = view.state !== 'live'
  const onMenu = async (e: React.MouseEvent): Promise<void> => {
    e.preventDefault()
    const id = await showContextMenu([
      { id: 'open', label: 'Open' },
      { id: 'up', label: 'Move up (⌥↑)', enabled: index > 0 },
      { id: 'down', label: 'Move down (⌥↓)', enabled: index < total - 1 },
      { id: 'sep-1', label: '', type: 'separator' },
      { id: 'manage', label: `Manage on ${server} ↗` },
      { id: 'sep-2', label: '', type: 'separator' },
      { id: 'remove', label: 'Remove from Home' },
    ])
    if (id === 'open') onOpen()
    else if (id === 'up') moveAdded(view.address, -1, view.name, announce)
    else if (id === 'down') moveAdded(view.address, 1, view.name, announce)
    else if (id === 'manage') manageOnServer(view.hostKey)
    else if (id === 'remove') removeAdded(view)
  }
  const tagState = view.state === 'removed' ? 'live' : view.state
  const title =
    view.state === 'removed'
      ? `${view.name} · removed from ${server}`
      : view.group
        ? `${view.name} · ${agentCountText(view.group.memberCount)} · on ${server}`
        : `${view.name} · on ${server}`
  return (
    <div
      className="no-drag group/added relative"
      style={dragOffset !== null ? { transform: `translateY(${dragOffset}px)`, zIndex: 1 } : undefined}
      data-added-row={view.address}
      data-dragging={dragOffset !== null ? '' : undefined}
    >
      <span
        aria-hidden="true"
        data-added-grip=""
        onPointerDown={onGripDown}
        className="absolute left-0 top-0 bottom-0 w-3 flex items-center justify-center cursor-grab text-[var(--color-text-muted)] opacity-0 group-hover/added:opacity-100 group-focus-within/added:opacity-100 transition-opacity"
      >
        <GripIcon />
      </span>
      <button
        type="button"
        title={title}
        data-added-project={view.address}
        data-added-state={view.state}
        data-k2-focus=""
        aria-current={selected ? 'true' : undefined}
        onClick={onOpen}
        onContextMenu={(e) => void onMenu(e)}
        onKeyDown={(e) => {
          if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return
          e.preventDefault()
          moveAdded(view.address, e.key === 'ArrowUp' ? -1 : 1, view.name, announce)
        }}
        className={cx(
          'relative w-full flex items-center gap-2.5 px-3 py-1.5 text-left outline-none cursor-pointer select-none',
          selected ? 'bg-[var(--color-accent)]/15' : SETTING_LIST_ROW_HOVER,
        )}
      >
        {selected && <span aria-hidden="true" className="absolute left-0 top-0 bottom-0 w-[3px] bg-[var(--color-accent)]" />}
        <span className={cx(AVATAR_ROUND, dim ? 'opacity-60' : '')}>
          <ProjectGroupAvatar name={view.name} groupId={view.groupId} size={20} color={view.group?.color ?? null} noFetch />
        </span>
        <span className={cx('min-w-0 flex-1 flex items-center gap-1.5', dim ? 'opacity-60' : '')}>
          <span className="min-w-0 truncate type-name text-[var(--color-text-primary)]">{view.name}</span>
          <HomeServerTag label={server} state={tagState} />
        </span>
        {view.state === 'removed' ? (
          <span className="flex-shrink-0 text-[10px] text-[var(--color-text-secondary)]" data-added-removed="">
            Removed
          </span>
        ) : view.counts ? (
          <UnreadBadge
            unread={view.counts.unread}
            waiting={view.counts.waiting}
            muted={view.counts.muted}
            label="project messages"
          />
        ) : null}
      </button>
    </div>
  )
}

/** The "Added" section: your projects from other servers. */
export function HomeAddedSection({
  selected,
  onOpen,
}: {
  /** The open added project's address, or null. */
  selected: string | null
  onOpen: (address: string) => void
}): React.JSX.Element | null {
  const projects = useHomeProjectsStore((s) => s.projects)
  const servers = useStore(homeProjectsLive().store, (s) => s.servers)
  const [said, setSaid] = useState('')
  const announce = useCallback((text: string) => setSaid(text), [])

  // Drag by the grip: the row follows the pointer (transform only) and
  // lands at the slot its middle passes.
  const listRef = useRef<HTMLDivElement>(null)
  const [drag, setDrag] = useState<{ address: string; from: number; startY: number; dy: number } | null>(null)
  const dragRef = useRef(drag)
  dragRef.current = drag
  useEffect(() => {
    if (!drag) return
    const move = (e: PointerEvent): void => {
      const d = dragRef.current
      if (d) setDrag({ ...d, dy: e.clientY - d.startY })
    }
    const up = (e: PointerEvent): void => {
      const d = dragRef.current
      setDrag(null)
      if (!d || !listRef.current) return
      const rows = [...listRef.current.querySelectorAll<HTMLElement>('[data-added-row]')]
      const mids = rows.map((r, i) => {
        const box = r.getBoundingClientRect()
        // The dragged row's slot is where it started, not where it floats.
        return i === d.from ? box.top - d.dy + box.height / 2 : box.top + box.height / 2
      })
      const list = useHomeProjectsStore.getState().projects
      const to = dropIndex(mids, d.from, e.clientY)
      if (to === d.from) return
      const next = moveItem(list, d.from, to)
      if (!useHomeProjectsStore.getState().reorder(next.map((p) => p.address))) return
      const name = addedRowView(list[d.from], servers[(list[d.from].address.split('::')[1] ?? '')])?.name ?? list[d.from].label
      announce(movedAnnouncement(name, to, next.length))
    }
    window.addEventListener('pointermove', move)
    window.addEventListener('pointerup', up, { once: true })
    return () => {
      window.removeEventListener('pointermove', move)
      window.removeEventListener('pointerup', up)
    }
  }, [drag !== null, servers, announce])

  if (projects.length === 0) return null
  const views = projects
    .map((p: AddedProject) => addedRowView(p, servers[p.address.slice(p.address.indexOf('::') + 2)]))
    .filter((v): v is AddedRowView => v !== null)
  return (
    <section aria-label="Added" data-home-added="">
      <h3 className="px-4 pt-2 pb-1 type-hint font-semibold text-[var(--color-text-secondary)]">
        Added{views.length > 1 && <span className="font-normal text-[var(--color-text-muted)]"> · drag to reorder</span>}
      </h3>
      <div ref={listRef} className="px-1">
        {views.map((v, i) => (
          <AddedRow
            key={v.address}
            view={v}
            index={i}
            total={views.length}
            selected={selected === v.address}
            onOpen={() => onOpen(v.address)}
            announce={announce}
            dragOffset={drag?.address === v.address ? drag.dy : null}
            onGripDown={(e) => {
              if (e.button !== 0) return
              e.preventDefault()
              setDrag({ address: v.address, from: i, startY: e.clientY, dy: 0 })
            }}
          />
        ))}
      </div>
      <div aria-live="polite" role="status" className="sr-only" data-home-added-live="">
        {said}
      </div>
    </section>
  )
}

/** The nav's foot: "Add from another server". */
export function AddFromAnotherServerRow({ onOpen }: { onOpen: (opener: HTMLElement) => void }): React.JSX.Element {
  return (
    <div className="flex-shrink-0 border-t border-[var(--color-border)] px-1 py-1">
      <button
        type="button"
        aria-haspopup="dialog"
        data-home-projects-add=""
        data-k2-focus=""
        onClick={(e) => onOpen(e.currentTarget)}
        className={cx('w-full flex items-center gap-2.5 px-3 py-1.5 text-left outline-none cursor-pointer select-none', SETTING_LIST_ROW_HOVER)}
      >
        <span
          aria-hidden="true"
          className="flex items-center justify-center w-5 h-5 flex-shrink-0 border border-dashed border-[var(--color-control-edge)] text-[var(--color-text-secondary)]"
        >
          <svg viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" className="w-3 h-3 block">
            <path d="M8 3.5v9M3.5 8h9" />
          </svg>
        </span>
        <span className="type-name text-[var(--color-text-secondary)]">Add from another server</span>
      </button>
    </div>
  )
}
