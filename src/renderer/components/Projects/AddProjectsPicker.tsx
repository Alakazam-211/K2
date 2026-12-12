// Home → Projects: "Add projects from another server" (H4; K2 Design's spec
// §2.2). One two-column dialog on Add to Home's frame: your other servers on
// the left (each with its state under its name), the chosen server's
// projects on the right, ticked to add. Projects already on your Home are
// checked, locked and say "On your Home". A server that can't list says
// why in the projects column (offline + Retry, sign in + that server's own
// sign-in, no access, needs an update).
//
// Every read goes through that server's Home project scope
// (`home-projects-live`): its own sign-in, never another's; a server saved
// with only its key is never asked. Adding writes only your Homes items
// (address + label), never a token.
//
// Keys: focus starts on the selected server; ↑/↓ move between servers,
// Enter or → open its projects; there ↑/↓ move, Space ticks, ← goes back.
// Tab cycles the columns, Cancel, Add and ×; Esc closes; ⌘Enter adds.

import { useCallback, useEffect, useId, useMemo, useRef, useState, type JSX, type KeyboardEvent, useLayoutEffect } from 'react'
import { createPortal } from 'react-dom'
import { useStore } from 'zustand'
import { DialogFrame, DialogScrim } from '@/components/ui/Dialog'
import { Button, cx } from '@/components/ui'
import { Checkbox } from '@/components/ui/Checkbox'
import { ServerIcon } from '@/components/icons/K2Icons'
import { REACH_LED } from '@/lib/home-agent-status'
import { AddSourceHead } from '@/components/Home/HomeAddPanels'
import { roomFailureActions } from '@/components/Home/room/RoomFailure'
import { serverReach } from '@/components/Feedback/HomeTicketsView'
import ProjectGroupAvatar from './ProjectGroupAvatar'
import { agentCountText } from './project-settings'
import { useTip } from '@/lib/tip'
import { addedProjectAddress, useHomeProjectsStore } from '@/stores/home-projects'
import { homeProjectsLive, pickerServers } from '@/stores/home-projects-live-instance'
import { addProjectsButtonText, pickerNote, pickerServerWord, plainLabel, tagState } from '@/lib/home-projects-view'

/** The server picked last in this window (the next open starts there). */
let lastServer: string | null = null

export function AddProjectsPicker({
  onClose,
  onAdded,
}: {
  onClose: () => void
  /** The addresses added, in order (the nav focuses the first). */
  onAdded: (addresses: string[]) => void
}): JSX.Element {
  const tip = useTip()
  const titleId = useId()
  const servers = useMemo(() => pickerServers(), [])
  const live = homeProjectsLive()
  const reads = useStore(live.store, (s) => s.servers)
  const onHome = useHomeProjectsStore((s) => s.projects)
  const onHomeSet = useMemo(() => new Set(onHome.map((p) => p.address)), [onHome])
  const [sel, setSel] = useState<string | null>(() =>
    lastServer && servers.some((s) => s.hostKey === lastServer) ? lastServer : (servers[0]?.hostKey ?? null),
  )
  const [ticked, setTicked] = useState<Map<string, string>>(new Map())
  const serverRefs = useRef(new Map<string, HTMLDivElement>())
  const projectRefs = useRef(new Map<string, HTMLDivElement>())

  // Read every offered server once on open (six at a time).
  useEffect(() => {
    void live.refresh(servers.map((s) => s.hostKey))
  }, [live, servers])

  // Focus starts on the selected server row (spec §2.2: the first server,
  // or the last one used this session), before the first paint; and once
  // more on the next frame if the click that opened the picker took it back.
  useLayoutEffect(() => {
    if (!sel) return
    const row = (): HTMLDivElement | undefined => serverRefs.current.get(sel)
    row()?.focus()
    const raf = requestAnimationFrame(() => {
      const el = row()
      if (el && !el.closest('[data-add-projects-picker]')?.contains(document.activeElement)) el.focus()
    })
    return () => cancelAnimationFrame(raf)
    // Only on open.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [])

  const pick = useCallback((hostKey: string) => {
    setSel(hostKey)
    lastServer = hostKey
  }, [])

  const selLabel = servers.find((s) => s.hostKey === sel)?.label ?? ''
  const read = sel ? reads[sel] : undefined
  const groups = read?.state === 'live' ? (read.groups ?? []) : []
  const note = sel ? pickerNote(read, selLabel) : null
  const checking = !!sel && (!read || read.state === 'checking')

  const enabledRows = groups.filter((g) => !onHomeSet.has(addedProjectAddress(g.id, sel as string)))

  const toggle = (address: string, label: string): void => {
    setTicked((cur) => {
      const next = new Map(cur)
      if (next.has(address)) next.delete(address)
      else next.set(address, label)
      return next
    })
  }

  const add = (): void => {
    if (ticked.size === 0) return
    const added = useHomeProjectsStore.getState().add([...ticked].map(([address, label]) => ({ address, label })))
    onClose()
    onAdded(added)
  }

  const onServerKey = (e: KeyboardEvent<HTMLDivElement>, index: number): void => {
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault()
      const next = servers[index + (e.key === 'ArrowDown' ? 1 : -1)]
      if (next) {
        pick(next.hostKey)
        serverRefs.current.get(next.hostKey)?.focus()
      }
    } else if (e.key === 'Enter' || e.key === 'ArrowRight') {
      e.preventDefault()
      const first = enabledRows[0]
      if (first && sel) projectRefs.current.get(addedProjectAddress(first.id, sel))?.focus()
    }
  }

  const onProjectKey = (e: KeyboardEvent<HTMLDivElement>, address: string, label: string, locked: boolean): void => {
    const rows = groups.map((g) => addedProjectAddress(g.id, sel as string))
    const at = rows.indexOf(address)
    if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
      e.preventDefault()
      const next = rows[at + (e.key === 'ArrowDown' ? 1 : -1)]
      if (next) projectRefs.current.get(next)?.focus()
    } else if (e.key === ' ') {
      e.preventDefault()
      if (!locked) toggle(address, label)
    } else if (e.key === 'ArrowLeft') {
      e.preventDefault()
      if (sel) serverRefs.current.get(sel)?.focus()
    }
  }

  return createPortal(
    <>
      <DialogScrim data-add-projects-scrim="" />
      <DialogFrame
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        data-add-projects-picker=""
        onCancel={onClose}
        className="flex flex-col overflow-hidden w-[600px] h-[460px] max-w-[calc(var(--k2-vw)-32px)] max-h-[calc(var(--k2-vh)-32px)]"
        onKeyDown={(e) => {
          if (e.key === 'Enter' && (e.metaKey || e.ctrlKey)) {
            e.preventDefault()
            add()
            return
          }
          // Esc closes from anywhere in the picker: its two columns are
          // listboxes, which the app's dialog Esc leaves alone (a listbox
          // usually closes itself first), so the picker handles it here.
          if (e.key === 'Escape' && !e.nativeEvent.isComposing) {
            e.preventDefault()
            e.stopPropagation()
            onClose()
          }
        }}
      >
        <div className="flex-shrink-0 pt-4 pr-12 pb-2.5 pl-5">
          <h2 id={titleId} className="m-0 text-[length:var(--type-xl)] font-semibold text-[var(--color-text-primary)]">
            Add projects from another server
          </h2>
          <p className="m-0 mt-1 type-hint text-[var(--color-text-secondary)]">
            They show under Added, on every device you sign in to.
          </p>
        </div>
        <div className="flex min-h-0 flex-1 border-t border-[var(--color-border)]">
          {/* Your other servers. */}
          <div className="w-[196px] flex-shrink-0 border-r border-[var(--color-border)] overflow-y-auto px-2 pb-2">
            <AddSourceHead label="Your servers" sub="" sourceKey="servers" />
            <div role="listbox" aria-label="Your other servers" data-picker-servers="">
              {servers.length === 0 && (
                <p className="m-0 px-2 py-3 type-hint text-[var(--color-text-secondary)]">No other servers are saved on this computer.</p>
              )}
              {servers.map((s, i) => {
                const word = pickerServerWord(reads[s.hostKey])
                const selected = s.hostKey === sel
                return (
                  <div
                    key={s.hostKey}
                    ref={(el) => {
                      if (el) serverRefs.current.set(s.hostKey, el)
                      else serverRefs.current.delete(s.hostKey)
                    }}
                    role="option"
                    aria-selected={selected}
                    aria-label={`${s.label}, ${word}`}
                    tabIndex={selected ? 0 : -1}
                    title={tip(s.label)}
                    data-picker-server={s.hostKey}
                    data-k2-focus=""
                    onClick={() => pick(s.hostKey)}
                    onKeyDown={(e) => onServerKey(e, i)}
                    className={cx(
                      'flex items-center gap-2.5 px-2 py-1.5 rounded-[var(--radius-selector)] cursor-pointer outline-none select-none',
                      selected ? 'bg-[var(--color-accent)]/15' : 'hover:bg-[var(--color-row-hover)]',
                    )}
                  >
                    <ServerIcon size={16} ledColor={REACH_LED[serverReach(tagState(reads[s.hostKey]?.state))]} />
                    <span className="min-w-0 flex-1">
                      <span className="block truncate type-name text-[var(--color-text-primary)]">{s.label}</span>
                      <span className="block truncate type-hint text-[var(--color-text-secondary)]">{word}</span>
                    </span>
                  </div>
                )
              })}
            </div>
          </div>
          {/* The chosen server's projects. */}
          <div className="flex min-w-0 flex-1 flex-col overflow-y-auto px-2 pb-2">
            {sel && (
              <AddSourceHead
                label={selLabel}
                sub={checking ? 'Loading projects…' : read?.state === 'live' ? pickerServerWord(read) : ''}
                sourceKey="projects"
              />
            )}
            {checking && (
              <div aria-busy="true" data-picker-checking="" className="flex flex-col gap-2 px-2 py-1">
                {[0, 1, 2].map((i) => (
                  <div key={i} className="flex items-center gap-2.5">
                    <span className="w-5 h-5 bg-[var(--color-wash-2)]" />
                    <span className="h-2.5 w-32 bg-[var(--color-wash-2)]" />
                  </div>
                ))}
              </div>
            )}
            {note && (
              <div role="status" data-picker-note={read?.state} className="px-2 py-3 type-hint text-[var(--color-text-secondary)]">
                <p className="m-0">
                  {note.lead && <b className="font-semibold text-[var(--color-text-primary)]">{note.lead}</b>}
                  {note.rest}
                </p>
                {note.action === 'retry' && sel && (
                  <Button variant="quiet" className="mt-2" onClick={() => void live.refresh([sel])}>
                    Retry
                  </Button>
                )}
                {note.action === 'sign-in' && sel && (
                  <Button variant="quiet" className="mt-2" onClick={() => roomFailureActions(sel).signIn()}>
                    Sign in
                  </Button>
                )}
              </div>
            )}
            {read?.state === 'live' && groups.length === 0 && (
              <p role="status" className="m-0 px-2 py-3 type-hint text-[var(--color-text-secondary)]">
                {selLabel} has no projects you can see.
              </p>
            )}
            {read?.state === 'live' && groups.length > 0 && sel && (
              <div role="listbox" aria-multiselectable="true" aria-label={`Projects on ${selLabel}`} data-picker-projects="">
                {groups.map((g, i) => {
                  const address = addedProjectAddress(g.id, sel)
                  const locked = onHomeSet.has(address)
                  const checked = locked || ticked.has(address)
                  const name = plainLabel(g.name) || g.id
                  const agents = agentCountText(g.memberCount)
                  const firstEnabled = !locked && enabledRows[0]?.id === g.id
                  return (
                    <div
                      key={g.id}
                      ref={(el) => {
                        if (el) projectRefs.current.set(address, el)
                        else projectRefs.current.delete(address)
                      }}
                      role="option"
                      aria-selected={checked}
                      aria-disabled={locked || undefined}
                      aria-label={`${name}, ${agents}${locked ? ', on your Home' : ''}`}
                      tabIndex={firstEnabled || (i === 0 && enabledRows.length === 0) ? 0 : -1}
                      data-picker-project={address}
                      data-k2-focus=""
                      onClick={() => {
                        if (!locked) toggle(address, g.name)
                      }}
                      onKeyDown={(e) => onProjectKey(e, address, g.name, locked)}
                      className={cx(
                        'flex items-center gap-2.5 px-2 py-1.5 rounded-[var(--radius-selector)] outline-none select-none',
                        locked ? 'cursor-default' : 'cursor-pointer hover:bg-[var(--color-row-hover)]',
                      )}
                    >
                      <Checkbox checked={checked} disabled={locked} readOnly tabIndex={-1} aria-hidden="true" className="w-3.5 h-3.5" />
                      <ProjectGroupAvatar name={name} groupId={g.id} size={20} color={g.color} noFetch />
                      <span className="min-w-0 flex-1">
                        <span className="block truncate type-name text-[var(--color-text-primary)]">{name}</span>
                        <span className="block truncate type-hint text-[var(--color-text-secondary)]">{agents}</span>
                      </span>
                      {locked && <span className="flex-shrink-0 type-hint text-[var(--color-text-secondary)]">On your Home</span>}
                    </div>
                  )
                })}
              </div>
            )}
          </div>
        </div>
        <div className="flex flex-shrink-0 items-center gap-2 border-t border-[var(--color-border)] px-5 py-2.5">
          <span className="min-w-0 flex-1 truncate type-hint text-[var(--color-text-secondary)]">
            Removing one later only takes it off your Home.
          </span>
          <Button variant="quiet" size="md" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="accent" size="md" disabled={ticked.size === 0} onClick={add} data-picker-add="">
            {addProjectsButtonText(ticked.size)}
          </Button>
        </div>
      </DialogFrame>
    </>,
    document.body,
  )
}
