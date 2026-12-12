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

import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useStore } from 'zustand'
import { showContextMenu } from '@/lib/context-menu'
import { cx } from '@/components/ui'
import { SETTING_LIST_ROW_HOVER, AVATAR_ROUND } from '@/components/Settings/controls/SettingControls'
import { UnreadBadge } from '@/components/common/UnreadBadge'
import { HomeServerTag } from '@/components/Feedback/HomeTicketsView'
import { roomFailureActions } from '@/components/Home/room/RoomFailure'
import ProjectGroupAvatar from './ProjectGroupAvatar'
import { agentCountText } from './project-settings'
import { parseAddedProjectAddress, useHomeProjectsStore, type AddedProject } from '@/stores/home-projects'
import { homeProjectsLive, homeServerLabel, onHomeServer, useHomeProjectsServer } from '@/stores/home-projects-live-instance'
import {
  addedRowView,
  dropIndex,
  movedAnnouncement,
  moveItem,
  type AddedRowView,
} from '@/lib/home-projects-view'
import { useToastStore } from '@/stores/toast'
import { useTip } from '@/lib/tip'

/** Focus an Added row by its address (after a move or an add). */
export function focusAddedRow(address: string): void {
  requestAnimationFrame(() => {
    document.querySelector<HTMLElement>(`[data-added-project="${CSS.escape(address)}"]`)?.focus()
  })
}

/** An added project's host key, by the one parser (IPv6 keys keep their
 *  colons); '' for an address that doesn't parse. */
function addressHost(address: string): string {
  return parseAddedProjectAddress(address)?.hostKey ?? ''
}

/** The Added rows shown: your list less any project on your home server
 *  (those are in the top section). */
function shownAdded(list: readonly AddedProject[], homeKey: string): AddedProject[] {
  return list.filter((p) => {
    const parsed = parseAddedProjectAddress(p.address)
    return parsed !== null && !onHomeServer(parsed.hostKey, homeKey)
  })
}

/** Move a shown row from `from` to `to` among the shown rows; rows that
 *  aren't shown keep their places in your list. True when it moved. */
function moveShown(homeKey: string, from: number, to: number): boolean {
  const full = useHomeProjectsStore.getState().projects
  const shown = shownAdded(full, homeKey)
  if (from < 0 || from >= shown.length || to < 0 || to >= shown.length || from === to) return false
  const next = moveItem(shown, from, to)
  const shownSet = new Set(shown.map((p) => p.address))
  let k = 0
  const order = full.map((p) => (shownSet.has(p.address) ? next[k++].address : p.address))
  return useHomeProjectsStore.getState().reorder(order)
}

/** Move an Added row and say so in the live region. */
function moveAdded(homeKey: string, address: string, delta: -1 | 1, name: string, announce: (text: string) => void): void {
  const shown = shownAdded(useHomeProjectsStore.getState().projects, homeKey)
  const at = shown.findIndex((p) => p.address === address)
  if (at < 0 || !moveShown(homeKey, at, at + delta)) return
  announce(movedAnnouncement(name, at + delta, shown.length))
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

/** A row's name for screen readers: its tooltip's words, plus its counts. */
function rowAriaLabel(title: string, view: AddedRowView): string {
  const c = view.counts
  if (!c) return title
  const parts = [c.waiting > 0 ? `${c.waiting} waiting` : null, c.unread > 0 ? `${c.unread} unread` : null].filter(Boolean)
  return parts.length > 0 ? `${title}, ${parts.join(', ')}` : title
}

/** A row's tooltip: name, agents and server ("· removed from <server>"). */
function rowTitle(view: AddedRowView, server: string): string {
  if (view.state === 'removed') return `${view.name} · removed from ${server}`
  if (view.state === 'not-saved') return `${view.name} · ${server} isn’t saved on this computer`
  if (view.group) return `${view.name} · ${agentCountText(view.group.memberCount)} · on ${server}`
  return `${view.name} · on ${server}`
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
  homeKey,
  view,
  selected,
  index,
  total,
  onOpen,
  announce,
  onGripDown,
  dragOffset,
}: {
  homeKey: string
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
  const tip = useTip()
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
    else if (id === 'up') moveAdded(homeKey, view.address, -1, view.name, announce)
    else if (id === 'down') moveAdded(homeKey, view.address, 1, view.name, announce)
    else if (id === 'manage') manageOnServer(view.hostKey)
    else if (id === 'remove') removeAdded(view)
  }
  const tagState = view.state === 'removed' ? 'live' : view.state === 'not-saved' ? 'checking' : view.state
  const title = rowTitle(view, server)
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
        title={tip(title)}
        aria-label={rowAriaLabel(title, view)}
        data-added-project={view.address}
        data-added-state={view.state}
        data-k2-focus=""
        aria-current={selected ? 'true' : undefined}
        onClick={onOpen}
        onContextMenu={(e) => void onMenu(e)}
        onKeyDown={(e) => {
          if (!e.altKey || (e.key !== 'ArrowUp' && e.key !== 'ArrowDown')) return
          e.preventDefault()
          moveAdded(homeKey, view.address, e.key === 'ArrowUp' ? -1 : 1, view.name, announce)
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
  const all = useHomeProjectsStore((s) => s.projects)
  const homeKey = useHomeProjectsServer()
  const projects = useMemo(() => shownAdded(all, homeKey), [all, homeKey])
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
      const list = shownAdded(useHomeProjectsStore.getState().projects, homeKey)
      const to = dropIndex(mids, d.from, e.clientY)
      const moved = list[d.from]
      if (!moved || to === d.from || !moveShown(homeKey, d.from, to)) return
      const name = addedRowView(moved, servers[addressHost(moved.address)])?.name ?? moved.label
      announce(movedAnnouncement(name, to, list.length))
    }
    window.addEventListener('pointermove', move)
    window.addEventListener('pointerup', up, { once: true })
    return () => {
      window.removeEventListener('pointermove', move)
      window.removeEventListener('pointerup', up)
    }
  }, [drag !== null, servers, announce, homeKey])

  if (projects.length === 0) return null
  const views = projects
    .map((p: AddedProject) => addedRowView(p, servers[addressHost(p.address)]))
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
            homeKey={homeKey}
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

/** The top section when the window is on another server: your home
 *  server's projects, read with your sign-in there (no tags: the heading
 *  names the server). Opening one opens it from Home, as an added one. */
export function HomeServerProjects({
  homeKey,
  selected,
  onOpen,
}: {
  homeKey: string
  selected: string | null
  onOpen: (address: string) => void
}): React.JSX.Element {
  const tip = useTip()
  const read = useStore(homeProjectsLive().store, (s) => s.servers[homeKey])
  const label = homeServerLabel(homeKey)
  const groups = read?.groups ?? []
  return (
    <section aria-label={label} data-home-window-projects="" data-home-server-remote="">
      <h3 className="px-4 pt-2 pb-1 type-hint font-semibold text-[var(--color-text-secondary)]">{label}</h3>
      {(!read || read.state === 'checking') && groups.length === 0 && (
        <p className="m-0 px-4 py-1 type-hint text-[var(--color-text-secondary)]">Checking…</p>
      )}
      {read && read.state !== 'live' && read.state !== 'checking' && (
        <p role="status" className="m-0 px-4 py-1 type-hint text-[var(--color-text-secondary)]" data-home-server-note={read.state}>
          {homeServerNote(read.state, label)}
        </p>
      )}
      <div className="px-1">
        {groups.map((g) => {
          const view = addedRowView({ address: `${g.id}::${homeKey}`, label: g.name }, read)
          if (!view) return null
          const title = rowTitle(view, label)
          const isSel = selected === view.address
          return (
            <button
              key={view.address}
              type="button"
              title={tip(title)}
              aria-label={rowAriaLabel(title, view)}
              aria-current={isSel ? 'true' : undefined}
              data-home-server-project={view.address}
              data-k2-focus=""
              onClick={() => onOpen(view.address)}
              className={cx(
                'relative w-full flex items-center gap-2.5 px-3 py-1.5 text-left outline-none cursor-pointer select-none',
                isSel ? 'bg-[var(--color-accent)]/15' : SETTING_LIST_ROW_HOVER,
              )}
            >
              {isSel && <span aria-hidden="true" className="absolute left-0 top-0 bottom-0 w-[3px] bg-[var(--color-accent)]" />}
              <span className={cx(AVATAR_ROUND, view.state !== 'live' ? 'opacity-60' : '')}>
                <ProjectGroupAvatar name={view.name} groupId={view.groupId} size={20} color={g.color} noFetch />
              </span>
              <span className={cx('min-w-0 flex-1 truncate type-name text-[var(--color-text-primary)]', view.state !== 'live' ? 'opacity-60' : '')}>
                {view.name}
              </span>
              {view.counts && (
                <UnreadBadge unread={view.counts.unread} waiting={view.counts.waiting} muted={view.counts.muted} label="project messages" />
              )}
            </button>
          )
        })}
      </div>
    </section>
  )
}

/** Why the home server's projects aren't listed right now. */
function homeServerNote(state: AddedRowView['state'], label: string): string {
  switch (state) {
    case 'offline':
      return `${label} didn’t answer. Its projects show when it’s back.`
    case 'sign-in':
      return `Sign in to ${label} to see its projects.`
    case 'no-access':
      return `Your login on ${label} can’t see projects.`
    case 'update-needed':
      return `Update ${label} to see its projects here.`
    default:
      return ''
  }
}

/** One added project in the collapsed rail: its picture with a dot for
 *  unread or waiting, the server in its tooltip and name. */
export function AddedRailIcon({
  view,
  selected,
  onOpen,
}: {
  view: AddedRowView
  selected: boolean
  onOpen: () => void
}): React.JSX.Element {
  const tip = useTip()
  const server = homeServerLabel(view.hostKey)
  const title = rowTitle(view, server)
  return (
    <button
      type="button"
      title={tip(title)}
      aria-label={rowAriaLabel(title, view)}
      aria-current={selected ? 'true' : undefined}
      data-added-rail={view.address}
      data-added-state={view.state}
      data-k2-focus=""
      onClick={onOpen}
      className={cx(
        'relative flex items-center justify-center w-9 h-9 outline-none cursor-pointer',
        selected ? 'bg-[var(--color-accent)]/15' : SETTING_LIST_ROW_HOVER,
      )}
    >
      {selected && <span aria-hidden="true" className="absolute left-0 top-0 bottom-0 w-[3px] bg-[var(--color-accent)]" />}
      <span className={cx(AVATAR_ROUND, view.state !== 'live' ? 'opacity-60' : '')}>
        <ProjectGroupAvatar name={view.name} groupId={view.groupId} size={24} color={view.group?.color ?? null} noFetch />
      </span>
      {view.counts && (
        <UnreadBadge
          variant="dot"
          unread={view.counts.unread}
          waiting={view.counts.waiting}
          muted={view.counts.muted}
          label="project messages"
          className="absolute top-0.5 right-0.5"
        />
      )}
    </button>
  )
}

/** The rail's Added icons (your projects from other servers, home's left
 *  out), in your order. */
export function AddedRail({ selected, onOpen }: { selected: string | null; onOpen: (address: string) => void }): React.JSX.Element | null {
  const all = useHomeProjectsStore((s) => s.projects)
  const homeKey = useHomeProjectsServer()
  const servers = useStore(homeProjectsLive().store, (s) => s.servers)
  const views = shownAdded(all, homeKey)
    .map((p) => addedRowView(p, servers[addressHost(p.address)]))
    .filter((v): v is AddedRowView => v !== null)
  if (views.length === 0) return null
  return (
    <div role="group" aria-label="Added" data-added-rail-group="" className="flex flex-col items-center gap-1 border-t border-[var(--color-border)] pt-1 mt-1">
      {views.map((v) => (
        <AddedRailIcon key={v.address} view={v} selected={selected === v.address} onOpen={() => onOpen(v.address)} />
      ))}
    </div>
  )
}

/** The rail's top when the window is on another server: your home
 *  server's projects as icons (as `HomeServerProjects`). */
export function HomeServerRail({
  homeKey,
  selected,
  onOpen,
}: {
  homeKey: string
  selected: string | null
  onOpen: (address: string) => void
}): React.JSX.Element {
  const read = useStore(homeProjectsLive().store, (s) => s.servers[homeKey])
  const views = (read?.groups ?? [])
    .map((g) => addedRowView({ address: `${g.id}::${homeKey}`, label: g.name }, read))
    .filter((v): v is AddedRowView => v !== null)
  return (
    <div role="group" aria-label={homeServerLabel(homeKey)} data-home-server-rail="" className="flex flex-col items-center gap-1">
      {views.map((v) => (
        <AddedRailIcon key={v.address} view={v} selected={selected === v.address} onOpen={() => onOpen(v.address)} />
      ))}
    </div>
  )
}
