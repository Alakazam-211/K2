// The floating Sessions pane (Sessions in the Thread): every agent session in
// the workspace, Primary first in its own group, then a divider and the
// Sidecars, then Other (worktrees and heartbeat runs), collapsed. A listbox:
// ↑/↓, Home/End and Enter (or Space) show a session in the Chat tab; a click
// does too. ⋯ or a right-click opens the row's menu. The header has + (a new
// agent session) and Minimize (to the header's Sessions button); the footer
// says how many sidecars run of the server's cap.

import { useCallback, useId, useMemo, useState, type KeyboardEvent, type ReactNode } from 'react'
import { ChevronDownIcon, Minimize2Icon, PlusIcon } from 'lucide-react'
import type { SessionItem, SessionsModel } from '@/lib/sessions-model'
import { SessionRow, TrayRow, sessionSlot } from './SessionRow'
import { useTip } from '@/lib/tip'
import './sessions-pane.css'

/** The rows a keyboard walks, in order (Other only while open). */
function visibleRows(model: SessionsModel, otherOpen: boolean): SessionItem[] {
  return [...(model.primary ? [model.primary] : []), ...model.sidecars, ...(otherOpen ? model.other : [])]
}

function optionId(base: string, agentName: string): string {
  return `${base}-opt-${agentName}`
}

/** The listbox's keyboard and active row, shared by the pane and the tray. */
export function useSessionsListbox(
  rows: readonly SessionItem[],
  shownAgent: string | null,
  onPick: (item: SessionItem) => void,
  onEscape?: () => void,
): { active: string | null; setActive: (a: string) => void; onKeyDown: (e: KeyboardEvent<HTMLElement>) => void } {
  const [picked, setActive] = useState<string | null>(null)
  const active =
    picked && rows.some((r) => r.agentName === picked)
      ? picked
      : shownAgent && rows.some((r) => r.agentName === shownAgent)
        ? shownAgent
        : rows[0]?.agentName ?? null
  const onKeyDown = useCallback(
    (e: KeyboardEvent<HTMLElement>) => {
      const i = rows.findIndex((r) => r.agentName === active)
      const go = (n: number): void => {
        const r = rows[Math.max(0, Math.min(rows.length - 1, n))]
        if (r) setActive(r.agentName)
      }
      switch (e.key) {
        case 'ArrowDown':
          go(i + 1)
          break
        case 'ArrowUp':
          go(i - 1)
          break
        case 'Home':
          go(0)
          break
        case 'End':
          go(rows.length - 1)
          break
        case 'Enter':
        case ' ': {
          const r = rows[i]
          if (r) onPick(r)
          break
        }
        case 'Escape':
          if (!onEscape) return
          onEscape()
          break
        default:
          return
      }
      e.preventDefault()
      e.stopPropagation()
    },
    [rows, active, onPick, onEscape],
  )
  return { active, setActive, onKeyDown }
}

/** The colour of each row's avatar, by its place in the whole list. */
function useSlots(model: SessionsModel): (agentName: string) => string {
  return useMemo(() => {
    const at = new Map(model.all.map((s, i) => [s.agentName, sessionSlot(i)]))
    return (a: string) => at.get(a) ?? sessionSlot(0)
  }, [model.all])
}

/** Primary, the divider, Sidecars and Other, drawn with `draw`. */
export function SessionGroups({
  model,
  otherOpen,
  onToggleOther,
  draw,
}: {
  model: SessionsModel
  otherOpen: boolean
  onToggleOther: () => void
  draw: (item: SessionItem) => ReactNode
}): React.JSX.Element {
  return (
    <>
      {model.primary ? (
        <div role="group" aria-label="Primary" data-sessions-group="">
          {draw(model.primary)}
        </div>
      ) : null}
      {model.primary && (model.sidecars.length > 0 || model.other.length > 0) ? (
        <div role="separator" data-sessions-divider="" />
      ) : null}
      {model.sidecars.length > 0 ? (
        <div role="group" aria-label="Sidecars" data-sessions-group="">
          <p role="presentation" data-sessions-heading="">
            Sidecars
          </p>
          {model.sidecars.map(draw)}
        </div>
      ) : null}
      {model.other.length > 0 ? (
        <div role="group" aria-label="Other" data-sessions-group="">
          <button type="button" data-sessions-heading="" aria-expanded={otherOpen} onClick={onToggleOther}>
            <ChevronDownIcon aria-hidden="true" />
            Other <span data-sessions-count="">{model.other.length}</span>
          </button>
          {otherOpen ? model.other.map(draw) : null}
        </div>
      ) : null}
    </>
  )
}

export function SessionsPaneView({
  model,
  shownAgent,
  workspaceName,
  menuFor,
  onPick,
  onMenu,
  onNew,
  onMinimize,
}: {
  model: SessionsModel
  /** The session the Chat tab shows. */
  shownAgent: string | null
  workspaceName: string
  /** The row whose menu is open. */
  menuFor?: string | null
  onPick: (item: SessionItem) => void
  onMenu: (item: SessionItem) => void
  onNew: () => void
  onMinimize: () => void
}): React.JSX.Element {
  const tip = useTip()
  const base = useId()
  const [otherOpen, setOtherOpen] = useState(false)
  const rows = useMemo(() => visibleRows(model, otherOpen), [model, otherOpen])
  const { active, setActive, onKeyDown } = useSessionsListbox(rows, shownAgent, onPick)
  const slot = useSlots(model)
  const pick = useCallback(
    (item: SessionItem) => {
      setActive(item.agentName)
      onPick(item)
    },
    [setActive, onPick],
  )
  const draw = (item: SessionItem): ReactNode => (
    <SessionRow
      key={item.agentName}
      id={optionId(base, item.agentName)}
      item={item}
      color={slot(item.agentName)}
      selected={item.agentName === shownAgent}
      active={item.agentName === active}
      menuOpen={menuFor === item.agentName}
      onPick={pick}
      onMenu={onMenu}
    />
  )
  return (
    <>
      <div data-sessions-head="">
        <span data-sessions-title="">Sessions</span>
        <span data-sessions-count="">{model.all.length}</span>
        <span data-sessions-spacer="" />
        <button type="button" data-sessions-icon-button="" data-k2-chamfer="chip" title={tip('New session')} aria-label="New session" onClick={onNew}>
          <PlusIcon size={15} aria-hidden="true" />
        </button>
        <button
          type="button"
          data-sessions-icon-button=""
          data-k2-chamfer="chip"
          title={tip('Minimize to the Sessions button')}
          aria-label="Minimize Sessions"
          onClick={onMinimize}
        >
          <Minimize2Icon size={15} aria-hidden="true" />
        </button>
      </div>
      <div
        role="listbox"
        tabIndex={0}
        aria-label={`Sessions in ${workspaceName}`}
        aria-activedescendant={active ? optionId(base, active) : undefined}
        data-sessions-list=""
        onKeyDown={onKeyDown}
      >
        <SessionGroups model={model} otherOpen={otherOpen} onToggleOther={() => setOtherOpen((v) => !v)} draw={draw} />
      </div>
      {model.footer ? <div data-sessions-foot="">{model.footer}</div> : null}
    </>
  )
}

/** The tray's list (the phone's Sessions drawer): the same groups, the
 *  tray's rows. */
export function SessionsTrayList({
  model,
  shownAgent,
  workspaceName,
  onPick,
  onMenu,
  onEscape,
}: {
  model: SessionsModel
  shownAgent: string | null
  workspaceName: string
  onPick: (item: SessionItem) => void
  onMenu: (item: SessionItem) => void
  onEscape: () => void
}): React.JSX.Element {
  const base = useId()
  const [otherOpen, setOtherOpen] = useState(false)
  const rows = useMemo(() => visibleRows(model, otherOpen), [model, otherOpen])
  const { active, onKeyDown } = useSessionsListbox(rows, shownAgent, onPick, onEscape)
  const slot = useSlots(model)
  return (
    <div
      role="listbox"
      tabIndex={0}
      aria-label={`Sessions in ${workspaceName}`}
      aria-activedescendant={active ? optionId(base, active) : undefined}
      data-sessions-list=""
      onKeyDown={onKeyDown}
      data-autofocus=""
    >
      <SessionGroups
        model={model}
        otherOpen={otherOpen}
        onToggleOther={() => setOtherOpen((v) => !v)}
        draw={(item) => (
          <TrayRow
            key={item.agentName}
            id={optionId(base, item.agentName)}
            item={item}
            color={slot(item.agentName)}
            selected={item.agentName === shownAgent}
            active={item.agentName === active}
            onPick={onPick}
            onMenu={onMenu}
          />
        )}
      />
    </div>
  )
}
