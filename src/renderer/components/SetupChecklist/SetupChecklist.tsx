// Setup checklist (prd-setup-checklist-v1): the setup a person still has
// to do on the window's server, kept with the main navigation until it's
// done or hidden. The daemon decides every row and who sees it
// (`GET /cli/first-run/status`); this draws that answer. Each row opens the
// step itself, each row can be skipped, and the whole list can be hidden.
//
// Shown in the Agents sidebar and the Home sidebar; the collapsed rails get
// `SetupChecklistRailButton`, a count of the rows left that opens the nav.
// Nothing renders while the server's switch is off, or once it's finished.
// Hidden, it sits as a full-width "Get started" button in the same place;
// the button brings the list back (`POST first-run/show`, as `k2 setup
// show`). Hide folds the list down into the button and Show opens it back
// up out of it (`GetStartedSlot`; instant under reduced motion). The
// sidebar's 260 floor holds for the open list only
// (`isSetupChecklistShowing`); the nav's collapse button and ⌘B wait for
// setup to finish either way (`setupNotFinished`).
//
// Look (K2 Design): the nav's own section language. The header is the
// shared `NavSectionLabel` with the count left and a quiet Hide; a thin
// accent bar shows how far along it is. Each row is a status mark (round in
// Glass from `--radius-status`, cut in Terminal like the other small
// controls), the step, and a quiet Skip. The current step (the first row
// still to do) leads: its title is set heavier and its mark is the accent;
// the other rows to do stay quiet. A row's line and its note share one muted
// voice, with one gap between title, line and note.
//
// Skip (or a skipped row's SKIPPED tag) sits on the title's first line, its
// right edge on Hide's. A row is one line that never wraps: the step's
// column (title, then its line and note) takes what's left and wraps inside
// itself, and Skip keeps its own width beside it, so no zoom or long title
// pushes Skip under the step. While the checklist shows, the sidebar is
// never narrower than SETUP_CHECKLIST_MIN_SIDEBAR_WIDTH (260). Skip is always
// shown and comes after its row in keyboard order. A skipped row reads
// through its mark and its tag, never by fading. Done rows drop their line and go muted. Under the pointer the
// muted words (and the marks) step up to secondary, so they keep 4.5:1 on
// the hover wash: the wash is the row's own :hover and the step-up is
// `group-hover/row`, a named group on that same row (not any outer group),
// so whenever the wash shows, so does the step-up. Focus is an inset ring:
// nothing moves. Tokens only, so every Style and palette draws it.
//
// Developer tools (`dev_tools`, first, only while git doesn't run on the
// server): on a Mac the row opens Apple's installer; while the daemon says
// it is open (`note: installing`) the mark is a spinner, the note says where
// the installer may be (behind this window, in the Dock), a click on the row
// looks again instead of opening it twice, and Check again asks the server
// to look for git now. On Linux the step is "Install git": the distro's
// install line shows under it, in mono and selectable, a click on the row
// copies it, and Check again is there too. Either way the row reads done
// by itself once git runs.
//
// Learn your way around: the guided tours the daemon offers this person
// (`tours`), as a small group under the setup rows, in the same row style.
// It shows only while the list itself is shown, isn't counted in "N left",
// and never holds the list open (the daemon's finish rule leaves tours
// out). A row starts its tour, or resumes it at the step it was left on
// ("Step N of M"); a done tour can be taken again. A tour this app has no
// steps for yet isn't offered. Settings → Getting started → Tours lists the
// same tours whether or not the list is on.
//
// States: nothing until the first answer (the switch may be off, so there is
// no placeholder to flash); a failed read or gesture after that keeps the
// last list and says so quietly, with Try again; when the person finishes
// with the list open, "You're set up" shows for a moment, then nothing.

import { forwardRef, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { Button, Spinner, Tag, cx } from '@/components/ui'
import { ChecklistIcon } from '@/components/icons/K2Icons'
import { NavSectionLabel } from '@/components/Sidebar/NavSection'
import { primaryScope } from '@/kessel/server-scope'
import { checkDevToolsAgain, copyDevToolsCommand, openFirstRunTarget } from '@/lib/first-run-openers'
import { APPLE_INSTALLER_BEHIND_HINT } from '@/lib/git-tools'
import { INFRA_ZONE } from '@/lib/brand'
import { useSidebarStore } from '@/stores/sidebar'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { slowMotionTiming } from '@/lib/motion-timing'
import {
  rowsLeft,
  showsCollapsed,
  useFirstRunStore,
  visibleRows,
  watchFirstRun,
  type FirstRunNote,
  type FirstRunRow,
  type FirstRunRowId,
  type FirstRunRowState,
} from '@/stores/first-run'
import { LEAD_AGENT_NAME } from '@/lib/brand-copy'
import { useTip } from '@/lib/tip'
import { useTourEntries, type TourEntry, type TourEntryState } from '@/lib/tours/entries'
import { beginTour } from '@/lib/tours/begin'
import type { TourId } from '@/lib/tours/registry'

/** The contract's copy: what each step is for, never where or how it looks. */
export const SETUP_CHECKLIST_COPY: Record<FirstRunRowId, { label: string; line: string }> = {
  dev_tools: { label: 'Install developer tools', line: 'Apple’s tools include git, which workspaces need.' },
  llm_sign_in: { label: 'Sign in to an AI tool', line: 'Claude, Codex or Grok. Your agents think with it.' },
  agent_reports: { label: 'Agent reports', line: 'Not answered yet. Agents do not send reports until you choose.' },
  chief_of_staff: { label: 'Hire your Chief of Staff', line: `Your lead agent. ${LEAD_AGENT_NAME} hires it with you.` },
  first_agent: { label: 'Make your first agent', line: 'Each workspace is an agent with its own folder.' },
  tunnel: {
    label: 'Link your subdomain',
    line: `Gives this server an address of its own at ${INFRA_ZONE}, so your phone and other people can reach it.`,
  },
  phone: { label: 'Connect your phone', line: 'Talk to your agents from your phone.' },
  own_sign_in: { label: 'Make your own sign-in', line: 'Sign in from your phone and your other devices.' },
}

/** The tours group's head (purpose only). */
export const TOURS_GROUP_TITLE = 'Learn your way around'

/** Each guided tour's row: what it's for, never where or how it looks. */
export const TOUR_ROW_COPY: Record<TourId, { label: string; line: string }> = {
  tour_app: { label: 'Tour the app', line: 'What the top bar is for, by using it.' },
  tour_workspace: { label: 'Get around a workspace', line: 'Thread, terminal, tabs and drawers.' },
  tour_make_agent: { label: 'Make an agent', line: 'Where new agents come from.' },
}

/** A tour left partway: where it resumes. */
export function tourStepText(n: number, of: number): string {
  return `Step ${n} of ${of}`
}

/** A tour row's state, for screen readers (and "Step N of M" on screen). */
export function tourStateText(state: TourEntryState): string {
  if (state.kind === 'partway') return tourStepText(state.n, state.of)
  return state.kind === 'done' ? 'Done' : 'Not started'
}

export const NEEDS_TUNNEL_NOTE = 'Away from home, your phone needs your subdomain first.'
export const NEEDS_KESSEL_NOTE = `You’ll meet ${LEAD_AGENT_NAME} first.`
export const INSTALLING_NOTE = `Waiting for the Apple installer. ${APPLE_INSTALLER_BEHIND_HINT} This step finishes by itself.`
/** `dev_tools` on Linux (no installer to open; the note is the command). */
export const DEV_TOOLS_LINUX_LINE = 'Workspaces need git.'
/** `dev_tools`'s title on Linux, where the step is git itself. */
export const DEV_TOOLS_LINUX_LABEL = 'Install git'
/** `dev_tools`'s quiet action: the server looks for git now. */
export const CHECK_AGAIN_TEXT = 'Check again'

/** Each note's copy (a note this client doesn't know never reaches here). */
export const SETUP_NOTE_COPY: Record<FirstRunNote, string> = {
  needs_tunnel: NEEDS_TUNNEL_NOTE,
  needs_kessel: NEEDS_KESSEL_NOTE,
  installing: INSTALLING_NOTE,
}

/** Linux's `dev_tools`: no installer to open, the daemon sends the
 *  command to run instead. */
function isLinuxDevTools(row: FirstRunRow): boolean {
  return row.id === 'dev_tools' && row.opens === null
}

/** A row's title: the copy's, except Linux's `dev_tools` ("Install git"). */
export function rowLabel(row: FirstRunRow): string {
  return isLinuxDevTools(row) ? DEV_TOOLS_LINUX_LABEL : SETUP_CHECKLIST_COPY[row.id].label
}

/** A row's line: the copy's, except Linux's `dev_tools` (it opens nothing). */
export function rowLine(row: FirstRunRow): string {
  if (isLinuxDevTools(row)) return DEV_TOOLS_LINUX_LINE
  return SETUP_CHECKLIST_COPY[row.id].line
}

/** What a click on the row does, or null when it does nothing. On Mac's
 *  `dev_tools` while the installer is open it looks again (never a second
 *  install); on Linux's it copies the command. */
function rowAction(row: FirstRunRow): (() => void) | null {
  const todo = row.state === 'todo'
  if (row.id === 'dev_tools' && todo && row.note === 'installing') return () => void checkDevToolsAgain()
  if (row.id === 'dev_tools' && todo && row.command) {
    const command = row.command
    return () => void copyDevToolsCommand(command)
  }
  if (row.opens === null) return null
  const opens = row.opens
  return () => void openFirstRunTarget(opens)
}

/** `dev_tools` offers Check again while it waits on something the server
 *  notices by itself: Apple's installer, or the command run on Linux. */
function offersCheckAgain(row: FirstRunRow): boolean {
  return row.id === 'dev_tools' && row.state === 'todo' && (row.note === 'installing' || !!row.command)
}


/** A row's state, for screen readers (the mark draws it) and, for a
 *  skipped row, on screen too. */
const STATE_TEXT: Record<FirstRunRowState, string> = { done: 'Done', todo: 'To do', skipped: 'Skipped' }

/** Said once, when the person finishes with the list open. */
export const SET_UP_TEXT = 'You’re set up'
/** The header's count once every drawn row is done or skipped. */
export const ALL_DONE_TEXT = 'All done'
/** A read or a gesture failed; the last list stays. */
export const CHECKLIST_ERROR_TEXT = 'Couldn’t update the checklist.'

/** The hidden list's bubble: its label, and its accessible name (followed
 *  by the count left). */
export const GET_STARTED_TEXT = 'Get started'
export const GET_STARTED_LABEL = 'Get started: show the setup list'
/** The list's head: the bubble's own words, so the bubble names what it
 *  opens. */
export const CHECKLIST_TITLE = GET_STARTED_TEXT

/** How long "You're set up" stays before the list goes. */
const SET_UP_MS = 4000

/** The window's server's checklist rows, watched while mounted (null when
 *  nothing should show). `finished`: the daemon marked the list finished
 *  (with the switch on and the list not hidden). `collapsed`: the person
 *  hid it with steps left, so it sits as the "Get started" bubble. */
export function useSetupChecklistRows(): {
  rows: FirstRunRow[] | null
  error: string | null
  finished: boolean
  collapsed: boolean
  /** Steps still to do while hidden (the bubble's count). */
  collapsedLeft: number
  /** Every row the daemon sent, hidden or not (the folded list draws them
   *  while it folds into the button). */
  allRows: FirstRunRow[] | null
} {
  const scope = primaryScope()
  useEffect(() => watchFirstRun(scope), [scope])
  const entry = useFirstRunStore((s) => s.entries[scope.id])
  const doc = entry?.doc
  return {
    rows: visibleRows(doc),
    error: entry?.error ?? null,
    finished: !!doc && doc.enabled && !doc.hidden && doc.finished,
    collapsed: showsCollapsed(doc),
    collapsedLeft: doc && showsCollapsed(doc) ? rowsLeft(doc.rows) : 0,
    allRows: doc?.rows ?? null,
  }
}

export function leftText(n: number): string {
  return n === 1 ? '1 left' : `${n} left`
}

/** The quiet text action (Hide, Skip, Try again): no fill or edge, muted
 *  until hovered; the focus ring is the list rows' (`data-k2-focus`). */
const QUIET_ACTION_CLASS =
  'relative no-drag flex-shrink-0 px-1.5 py-0.5 type-hint text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] transition-colors cursor-pointer'

/** A row's status mark: hollow to do (the accent for the current step),
 *  filled with a check when done, a dash when skipped. Round in Glass
 *  (`--radius-status`), cut in Terminal like the radios and checkboxes
 *  (`data-k2-chamfer="chip"`, `--chamfer-chip`). */
function StepMark({ state, current = false, lift = false }: { state: FirstRunRowState; current?: boolean; lift?: boolean }): React.JSX.Element {
  const base = 'mt-[3px] w-3 h-3 flex-shrink-0 flex items-center justify-center rounded-[var(--radius-status)]'
  if (state === 'done') {
    return (
      <span
        aria-hidden="true"
        data-step-mark="done"
        data-k2-chamfer="chip"
        className={cx(base, 'border border-[var(--color-status-ok)] bg-[var(--color-status-ok)] text-[var(--color-bg)]')}
      >
        <svg width="8" height="8" viewBox="0 0 8 8" fill="none" stroke="currentColor" strokeWidth={1.6}>
          <path d="M1.5 4.2 3.2 5.8 6.5 2.4" />
        </svg>
      </span>
    )
  }
  if (state === 'skipped') {
    return (
      <span aria-hidden="true" data-step-mark="skipped" data-k2-chamfer="chip" className={cx(base, 'border border-[var(--color-border-strong)]')}>
        <span className={cx('w-1.5 h-px bg-[var(--color-text-muted)]', lift && 'group-hover/row:bg-[var(--color-text-secondary)]')} />
      </span>
    )
  }
  return (
    <span
      aria-hidden="true"
      data-step-mark="todo"
      data-k2-chamfer="chip"
      className={cx(
        base,
        'border-[1.5px] [--k2-ch-bw:1.5px]',
        current ? 'border-[var(--color-accent)]' : cx('border-[var(--color-text-muted)]', lift && 'group-hover/row:border-[var(--color-text-secondary)]'),
      )}
    />
  )
}

/** The current step: the first row still to do (null when none is). */
export function currentRowId(rows: readonly FirstRunRow[]): FirstRunRowId | null {
  return rows.find((r) => r.state === 'todo')?.id ?? null
}

/** Check again on `dev_tools`: quiet, under the row's words, lined up with
 *  the title; it says nothing while the look runs (the row redraws). */
function CheckAgain(): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  return (
    <div className="pl-[24px] pr-2 pb-1.5 -mt-1">
      <button
        type="button"
        data-k2-focus=""
        className={cx(QUIET_ACTION_CLASS, 'group-hover/row:text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)]! disabled:cursor-default')}
        data-testid="setup-recheck-dev_tools"
        disabled={busy}
        onClick={() => {
          setBusy(true)
          void checkDevToolsAgain().finally(() => setBusy(false))
        }}
      >
        {CHECK_AGAIN_TEXT}
      </button>
    </div>
  )
}

function ChecklistRow({ row, current }: { row: FirstRunRow; current: boolean }): React.JSX.Element {
  const label = rowLabel(row)
  const todo = row.state === 'todo'
  const skipped = row.state === 'skipped'
  const action = rowAction(row)
  const opens = action !== null
  const note = row.note !== null && todo ? SETUP_NOTE_COPY[row.note] : null
  const command = todo && row.command ? row.command : null
  // Apple's installer is open: the mark waits with it.
  const waiting = row.id === 'dev_tools' && todo && row.note === 'installing'
  // Muted words step up to secondary under the pointer, so they keep 4.5:1
  // on the hover wash.
  const muted = cx('text-[var(--color-text-muted)]', opens && 'group-hover/row:text-[var(--color-text-secondary)]')
  return (
    <li
      // The wash is this row's own :hover; the step-up is `group-hover/row`,
      // i.e. the same row's :hover, so the two always show together.
      className={cx('group/row relative', opens && 'hover:bg-[var(--color-wash-2)] transition-colors')}
      data-setup-row={row.id}
      data-state={row.state}
      data-current={current ? '' : undefined}
    >
      {/* One line, never wrapping: the row's button takes what's left and
          its words wrap inside it; Skip keeps its own width at the right,
          on the title's first line. Skip is in the flow, not laid over the
          row, so it can never cover the title. */}
      <div className="flex items-start" data-setup-line="">
        <button
          type="button"
          data-testid={`setup-row-${row.id}`}
          data-setup-row-button=""
          data-k2-focus=""
          aria-current={current ? 'step' : undefined}
          className="relative no-drag flex-1 min-w-0 flex items-start gap-1.5 pl-3 pr-2 py-1.5 text-left cursor-pointer disabled:cursor-default"
          disabled={!opens}
          onClick={() => action?.()}
        >
          {waiting ? (
            <span className="mt-[2px] flex-shrink-0" data-setup-waiting="">
              <Spinner className="!h-3 !w-3" />
            </span>
          ) : (
            <StepMark state={row.state} current={current} lift={opens} />
          )}
          <span className="min-w-0 flex-1" data-setup-text="">
            {/* The title line: the title, then a skipped row's SKIPPED tag.
                The line and note sit under it in the same column. */}
            <span className="flex items-start gap-2">
              <span
                className={cx(
                  'min-w-0 flex-1 type-row leading-snug',
                  current
                    ? 'font-semibold text-[var(--color-text-primary)]'
                    : todo
                      ? 'text-[var(--color-text-secondary)]'
                      : muted,
                )}
                data-setup-title=""
              >
                {label}
              </span>
              {skipped ? (
                <Tag
                  tone="muted"
                  aria-hidden="true"
                  className="mr-1.5 mt-px group-hover/row:[--k2-tag-ink:var(--color-text-secondary)]!"
                  data-testid={`setup-skipped-${row.id}`}
                >
                  {STATE_TEXT.skipped}
                </Tag>
              ) : null}
            </span>
            {/* Balanced, so a hint never leaves one word alone on its last line. */}
            {todo && <span className={cx('block type-hint leading-snug text-balance mt-0.5', muted)}>{rowLine(row)}</span>}
            {note ? (
              <span className={cx('block type-hint leading-snug text-balance mt-0.5', muted)} data-setup-note={row.note}>
                {note}
              </span>
            ) : null}
          </span>
          <span className="sr-only">{STATE_TEXT[row.state]}</span>
        </button>
        {todo && (
          <button
            type="button"
            data-k2-focus=""
            className={cx(
              'relative flex-none mt-1 mr-2 no-drag px-1.5 py-0.5 type-hint leading-snug whitespace-nowrap text-[var(--color-text-muted)] transition-colors cursor-pointer',
              'group-hover/row:text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)]!',
            )}
            aria-label={`Skip: ${label}`}
            data-testid={`setup-skip-${row.id}`}
            onClick={() => void useFirstRunStore.getState().skip(row.id)}
          >
            Skip
          </button>
        )}
      </div>
      {/* Linux's install line: outside the row's button so it can be
          selected and copied; lined up with the title. */}
      {command ? (
        <code
          className="block pl-[30px] pr-2 pb-1.5 -mt-1 type-hint leading-snug font-mono break-all select-text cursor-text text-[var(--color-text-secondary)]"
          data-setup-command=""
          data-testid={`setup-command-${row.id}`}
        >
          {command}
        </code>
      ) : null}
      {offersCheckAgain(row) ? <CheckAgain /> : null}
    </li>
  )
}

/** A tour's row: its mark, its name and line, and "Step N of M" when it was
 *  left partway. The whole row starts or resumes it; a done tour (its line
 *  dropped, muted, as a done step) starts again. */
function TourRow({ entry }: { entry: TourEntry }): React.JSX.Element {
  const copy = TOUR_ROW_COPY[entry.id]
  const done = entry.state.kind === 'done'
  const partway = entry.state.kind === 'partway'
  const muted = 'text-[var(--color-text-muted)] group-hover/row:text-[var(--color-text-secondary)]'
  return (
    <li
      className="group/row relative hover:bg-[var(--color-wash-2)] transition-colors"
      data-setup-tour={entry.id}
      data-state={entry.state.kind}
    >
      <button
        type="button"
        data-testid={`setup-tour-${entry.id}`}
        data-setup-tour-button=""
        data-k2-focus=""
        className="relative no-drag w-full flex items-start gap-1.5 pl-3 pr-2 py-1.5 text-left cursor-pointer"
        onClick={() => void beginTour(entry.id)}
      >
        <StepMark state={done ? 'done' : 'todo'} lift />
        <span className="min-w-0 flex-1">
          <span className="flex items-start gap-2">
            <span className={cx('min-w-0 flex-1 type-row leading-snug', done ? muted : 'text-[var(--color-text-secondary)]')}>
              {copy.label}
            </span>
            {partway ? (
              <span
                className={cx('flex-none mr-1.5 mt-px type-hint leading-snug whitespace-nowrap tabular-nums', muted)}
                data-testid={`setup-tour-step-${entry.id}`}
              >
                {tourStateText(entry.state)}
              </span>
            ) : null}
          </span>
          {!done && <span className={cx('block type-hint leading-snug text-balance mt-0.5', muted)}>{copy.line}</span>}
        </span>
        {!partway && <span className="sr-only">{tourStateText(entry.state)}</span>}
      </button>
    </li>
  )
}

/** Learn your way around: the tours offered in this window, under the
 *  setup rows. Nothing when none is offered. */
function ToursGroup(): React.JSX.Element | null {
  const entries = useTourEntries()
  if (entries.length === 0) return null
  return (
    <section aria-labelledby="setup-tours-title" data-setup-tours="" className="pt-1.5">
      <h3 id="setup-tours-title" className="m-0 flex pl-3 pr-2 pt-1 pb-0.5 leading-none whitespace-nowrap">
        <NavSectionLabel>{TOURS_GROUP_TITLE}</NavSectionLabel>
      </h3>
      <ul className="m-0 p-0 list-none">
        {entries.map((entry) => (
          <TourRow key={entry.id} entry={entry} />
        ))}
      </ul>
    </section>
  )
}

/** "You're set up" for a moment after the person finishes with the list
 *  open (the daemon's finish lands while it's shown), then nothing. */
function useSetUpMoment(rows: FirstRunRow[] | null, finished: boolean): boolean {
  const [moment, setMoment] = useState(false)
  const wasShown = useRef(false)
  useEffect(() => {
    if (rows) {
      wasShown.current = true
      return
    }
    if (finished && wasShown.current) setMoment(true)
    wasShown.current = false
  }, [rows, finished])
  useEffect(() => {
    if (!moment) return
    const t = setTimeout(() => setMoment(false), SET_UP_MS)
    return () => clearTimeout(t)
  }, [moment])
  return moment && !rows
}

/** The checklist, for a sidebar. Renders nothing when there's nothing to do. */
export function SetupChecklist({ className }: { className?: string }): React.JSX.Element | null {
  const { rows, error, finished, collapsed, collapsedLeft, allRows } = useSetupChecklistRows()
  const setUpMoment = useSetUpMoment(rows, finished)
  if (setUpMoment) {
    return (
      <section
        data-setup-checklist=""
        data-setup-finished=""
        role="status"
        className={cx('flex items-center gap-2.5 px-3 py-2 border-t border-[var(--color-border)] flex-shrink-0', className)}
      >
        <StepMark state="done" />
        <span className="type-row text-[var(--color-text-secondary)]">{SET_UP_TEXT}</span>
      </section>
    )
  }
  const drawn = rows ?? (collapsed ? allRows : null)
  if (!drawn) return null
  return <GetStartedSlot open={!collapsed} rows={drawn} left={collapsedLeft} error={error} className={className} />
}

/** Which part the slot draws: the list, the button, or both while one
 *  folds into the other. */
type SlotParts = 'list' | 'button' | 'both'

/** An element's height with its sidebar's own motion skipped to the end:
 *  the sidebar's animations are seeked to their end, measured, and put
 *  back in the same task, so nothing is painted in between. */
function atRestHeight(el: HTMLElement): number {
  const tile = el.closest<HTMLElement>('[data-nav-tile]')
  const held = typeof tile?.getAnimations === 'function' ? tile.getAnimations().map((a) => [a, a.currentTime] as const) : []
  for (const [a] of held) {
    const end = a.effect?.getComputedTiming().endTime
    if (typeof end === 'number') a.currentTime = end
  }
  const h = el.offsetHeight
  for (const [a, t] of held) a.currentTime = t
  return h
}

/** The setup list or its Get started button, in the list's place.
 *
 *  Hide folds the list down into the button: the list's height closes to
 *  nothing (its head riding down with its top edge, the rows going under
 *  the button) and fades out late, while the button's room opens under it
 *  and the button fades in. The total height moves smoothly from the list's
 *  to the button's, so nothing above jumps. Show is the same fold run back:
 *  the list opens up out of the button and the button fades away. Both on
 *  the Style's slow motion tokens; instant under reduced motion (and where
 *  the Web Animations API isn't there). A fold reversed midway starts from
 *  where it is.
 *
 *  Focus follows the gesture: after Hide, the Get started button; after
 *  Show, the current step's row (else the first row that opens something,
 *  else Hide). Only when focus was in the part going away, or the person
 *  pressed Hide or Get started (WebKit doesn't focus a clicked button), so a
 *  hide from elsewhere (`k2 setup hide`) never pulls focus. */
function GetStartedSlot({
  open,
  rows,
  left,
  error,
  className,
}: {
  open: boolean
  rows: FirstRunRow[]
  left: number
  error: string | null
  className?: string
}): React.JSX.Element {
  const reduced = useReducedMotion()
  const [parts, setParts] = useState<SlotParts>(open ? 'list' : 'button')
  const listRef = useRef<HTMLElement>(null)
  const buttonSlotRef = useRef<HTMLElement>(null)
  const buttonRef = useRef<HTMLButtonElement>(null)
  const prevOpen = useRef(open)
  const anims = useRef<Animation[]>([])
  /** A fold waiting for both parts to mount: the heights it starts from. */
  const pendingFold = useRef<{ list: number; button: number } | null>(null)
  /** The person asked (Hide, Get started): move focus with the fold. */
  const focusAsked = useRef(false)
  const pendingFocus = useRef(false)
  const openRef = useRef(open)
  openRef.current = open
  /** The open list's height as last laid out at rest (no fold running),
   *  kept by a ResizeObserver. A fold that shuts it starts from this, not
   *  from a reading taken in the commit that hides it: the nav's setup floor
   *  narrows the nav in that same commit, the rows rewrap taller there, and
   *  the fold would start a step away from what was on screen. */
  const restListHeight = useRef<number | null>(null)

  /** Focus the part the fold goes to, once it's drawn; false until then. */
  const focusIncoming = (): boolean => {
    const list = listRef.current
    const target = openRef.current
      ? (list?.querySelector<HTMLElement>('[aria-current="step"]') ??
        list?.querySelector<HTMLElement>('[data-setup-row-button]:not(:disabled)') ??
        list?.querySelector<HTMLElement>('[data-testid="setup-hide"]'))
      : buttonRef.current
    if (!target) return false
    target.focus({ preventScroll: true })
    return true
  }
  const focusIfAsked = (): void => {
    if (pendingFocus.current && focusIncoming()) pendingFocus.current = false
  }

  const stopFold = (): void => {
    for (const a of anims.current) a.cancel()
    anims.current = []
    for (const el of [listRef.current, buttonSlotRef.current]) if (el) el.style.overflow = ''
  }

  const runFold = (from: { list: number; button: number }): void => {
    const list = listRef.current
    const slot = buttonSlotRef.current
    if (!list || !slot) return
    stopFold()
    const showing = openRef.current
    // The parts' own heights, read with no fold on them, and the list's at
    // the sidebar's final width: the sidebar may be widening to its floor
    // with this fold (`useSidebarFloorMotion`), and rows wrap less there.
    const listTo = showing ? atRestHeight(list) : 0
    const buttonTo = showing ? 0 : slot.offsetHeight
    const { duration, easing } = slowMotionTiming()
    const timing: KeyframeAnimationOptions = { duration, easing, fill: 'forwards' }
    list.style.overflow = 'hidden'
    slot.style.overflow = 'hidden'
    const px = (n: number): string => `${n}px`
    let listAnim: Animation
    let buttonAnim: Animation
    try {
      // The list's top line is part of its height: at no height it has no
      // line either, so the fold neither starts nor ends with a 1px step.
      const edge = (h: number): Keyframe => (h > 0 ? {} : { borderTopWidth: '0px' })
      listAnim = list.animate(
        showing
          ? [{ height: px(from.list), opacity: 0, ...edge(from.list) }, { opacity: 1, offset: 0.65 }, { height: px(listTo), opacity: 1 }]
          : [{ height: px(from.list), opacity: 1 }, { opacity: 1, offset: 0.3 }, { height: px(listTo), opacity: 0, ...edge(listTo) }],
        timing,
      )
      buttonAnim = slot.animate(
        showing
          ? [{ height: px(from.button), opacity: 1 }, { opacity: 1, offset: 0.35 }, { height: px(buttonTo), opacity: 0 }]
          : [{ height: px(from.button), opacity: 0 }, { opacity: 1, offset: 0.5 }, { height: px(buttonTo), opacity: 1 }],
        timing,
      )
    } catch {
      stopFold()
      setParts(showing ? 'list' : 'button')
      return
    }
    anims.current = [listAnim, buttonAnim]
    const mine = anims.current
    void Promise.all(mine.map((a) => a.finished)).then(
      () => {
        if (anims.current === mine) setParts(openRef.current ? 'list' : 'button')
      },
      () => {},
    )
  }

  // The list opened or closed: fold, or swap at once.
  useLayoutEffect(() => {
    if (prevOpen.current === open) return
    prevOpen.current = open
    const going = open ? buttonSlotRef.current : listRef.current
    pendingFocus.current = focusAsked.current || (!!going && going.contains(document.activeElement))
    focusAsked.current = false
    const canFold = !reduced && typeof HTMLElement.prototype.animate === 'function'
    if (!canFold) {
      stopFold()
      setParts(open ? 'list' : 'button')
      return
    }
    // Start from where things are now (mid-fold too); a list at rest from
    // its last height on screen (see restListHeight).
    const h = (el: HTMLElement | null): number => (el ? parseFloat(getComputedStyle(el).height) || el.offsetHeight : 0)
    const listNow = listRef.current ? (parts === 'list' && restListHeight.current !== null ? restListHeight.current : h(listRef.current)) : 0
    const from = { list: listNow, button: buttonSlotRef.current ? h(buttonSlotRef.current) : 0 }
    if (parts === 'both') {
      focusIfAsked()
      runFold(from)
      return
    }
    pendingFold.current = from
    setParts('both')
  }, [open]) // eslint-disable-line react-hooks/exhaustive-deps

  // After each commit: start a fold once both parts are in, move focus once
  // the part it goes to is in, and drop the fold once it's over.
  useLayoutEffect(() => {
    if (parts === 'both' && pendingFold.current) {
      const from = pendingFold.current
      pendingFold.current = null
      focusIfAsked()
      runFold(from)
      return
    }
    if (parts !== 'both') {
      if (anims.current.length) stopFold()
      focusIfAsked()
    }
  })

  useEffect(() => () => {
    for (const a of anims.current) a.cancel()
  }, [])

  // Keep the list's height at rest (only while it's the one part drawn).
  useLayoutEffect(() => {
    const el = listRef.current
    if (parts !== 'list' || !el) {
      restListHeight.current = null
      return
    }
    restListHeight.current = el.offsetHeight
    if (typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(() => {
      if (anims.current.length === 0) restListHeight.current = el.offsetHeight
    })
    ro.observe(el)
    return () => ro.disconnect()
  }, [parts])

  const leftNow = rowsLeft(rows)
  return (
    <>
      {parts !== 'button' && (
        <ChecklistList
          ref={listRef}
          rows={rows}
          error={error}
          className={className}
          onHide={() => {
            focusAsked.current = true
            void useFirstRunStore.getState().hide()
          }}
          folding={parts === 'both'}
        />
      )}
      {parts !== 'list' && (
        <GetStartedBubble
          ref={buttonSlotRef}
          buttonRef={buttonRef}
          left={open ? leftNow : left}
          error={error}
          className={className}
          folding={parts === 'both'}
          onShow={() => {
            focusAsked.current = true
            void useFirstRunStore.getState().show()
          }}
        />
      )}
    </>
  )
}

/** The open list: its head (Get started, the count, Hide), the progress
 *  bar, a failed gesture's note, and the rows. The separator above it is
 *  the list's own; the folded button has none. */
const ChecklistList = forwardRef<
  HTMLElement,
  { rows: FirstRunRow[]; error: string | null; className?: string; onHide: () => void; folding: boolean }
>(function ChecklistList({ rows, error, className, onHide, folding }, ref) {
  const tip = useTip()
  const left = rowsLeft(rows)
  const current = currentRowId(rows)
  const progress = rows.length === 0 ? 0 : (rows.length - left) / rows.length
  return (
    <section
      ref={ref}
      data-setup-checklist=""
      data-setup-folding={folding ? '' : undefined}
      aria-labelledby="setup-checklist-title"
      className={cx('flex flex-col min-h-0 flex-shrink max-h-[45%] border-t border-[var(--color-border)]', className)}
    >
      <div className="flex items-center gap-1.5 pl-3 pr-2 pt-2 pb-1 flex-shrink-0">
        <h2 id="setup-checklist-title" className="m-0 flex flex-shrink-0 leading-none whitespace-nowrap">
          <NavSectionLabel>{CHECKLIST_TITLE}</NavSectionLabel>
        </h2>
        <span className="min-w-0 truncate text-[10px] tabular-nums text-[var(--color-text-muted)]" data-testid="setup-left">
          {left === 0 ? ALL_DONE_TEXT : leftText(left)}
        </span>
        <span className="flex-1" />
        <button
          type="button"
          data-k2-focus=""
          className={QUIET_ACTION_CLASS}
          aria-label="Hide the setup list"
          data-testid="setup-hide"
          onClick={onHide}
        >
          Hide
        </button>
      </div>
      <div aria-hidden="true" className="mx-3 mb-1 h-0.5 flex-shrink-0 bg-[var(--color-border)] rounded-[var(--radius-pill)] overflow-hidden">
        <div
          data-setup-progress=""
          className="h-full bg-[var(--color-accent)] rounded-[var(--radius-pill)] transition-[width] duration-300"
          style={{ width: `${Math.round(progress * 100)}%` }}
        />
      </div>
      {error && (
        <div role="alert" className="flex items-center gap-2 pl-3 pr-2 py-0.5 flex-shrink-0" data-testid="setup-error">
          <span aria-hidden="true" className="w-1.5 h-1.5 flex-shrink-0 rounded-[var(--radius-status)] bg-[var(--color-status-warn)]" />
          <span className="flex-1 min-w-0 type-hint text-[var(--color-text-secondary)]" title={tip(error)}>
            {CHECKLIST_ERROR_TEXT}
          </span>
          <button
            type="button"
            data-k2-focus=""
            className={QUIET_ACTION_CLASS}
            data-testid="setup-retry"
            onClick={() => void useFirstRunStore.getState().load()}
          >
            Try again
          </button>
        </div>
      )}
      {/* The setup rows, then the tours group, scrolling together. */}
      <div className="min-h-0 overflow-y-auto pb-1" data-setup-scroll="">
        <ul className="m-0 p-0 list-none">
          {rows.map((row) => (
            <ChecklistRow key={row.id} row={row} current={row.id === current} />
          ))}
        </ul>
        <ToursGroup />
      </div>
    </section>
  )
})

/** The hidden list, as a Get started button where the list sits. Clicking
 *  it brings the list back (`POST first-run/show`); a failed show keeps the
 *  button and says so quietly.
 *
 *  Look (K2 Design): it reads as the theme's colour. The shared accent
 *  Button (the accent fill, the on-accent label and icon, the primary's
 *  hover and focus ring), in the theme's control shape: cut in Terminal,
 *  the field radius (a pill) in Glass. The full width of the nav's content,
 *  its edges on the footer buttons' (both `px-3`), and their height (30px)
 *  with a larger label (13px). No separator above it: the list's line goes
 *  with the list.
 *
 *  With steps left it says how many ("Get started · 4 left") where the slot
 *  is wide enough (a container query on the button's width: from 13.25rem,
 *  a sidebar of about 237px, where Terminal's mono label needs 209px);
 *  the accessible name always carries the count. */
const GetStartedBubble = forwardRef<
  HTMLElement,
  {
    left: number
    error: string | null
    className?: string
    folding: boolean
    onShow: () => void
    buttonRef: React.Ref<HTMLButtonElement>
  }
>(function GetStartedBubble({ left, error, className, folding, onShow, buttonRef }, ref) {
  const tip = useTip()
  return (
    <section
      ref={ref}
      data-setup-checklist-collapsed=""
      data-setup-folding={folding ? '' : undefined}
      // `relative`: the button paints over the list's rows as they fold
      // under it. The padding is on the inner box, so the fold can close
      // the section to nothing; the inner box is the container the count
      // asks about.
      className={cx('relative flex flex-col justify-end flex-shrink-0', className)}
    >
      <div className="@container flex flex-col gap-1 px-3 py-2">
        <Button
          ref={buttonRef}
          variant="accent"
          size="md"
          data-testid="setup-get-started"
          aria-label={left > 0 ? `${GET_STARTED_LABEL}, ${leftText(left)}` : GET_STARTED_LABEL}
          className="w-full h-[30px] flex-shrink-0 inline-flex items-center justify-center gap-2 text-[13px] font-medium"
          onClick={onShow}
        >
          <span aria-hidden="true" className="flex flex-shrink-0">
            <ChecklistIcon size={14} />
          </span>
          <span className="min-w-0 truncate">
            {GET_STARTED_TEXT}
            {left > 0 && (
              <span aria-hidden="true" className="hidden @min-[13.25rem]:inline font-normal tabular-nums" data-testid="setup-get-started-left">
                {' '}· {leftText(left)}
              </span>
            )}
          </span>
        </Button>
        {error && (
          <p role="alert" className="m-0 type-hint text-[var(--color-text-secondary)]" title={tip(error)} data-testid="setup-error">
            {CHECKLIST_ERROR_TEXT}
          </p>
        )}
      </div>
    </section>
  )
})

/** The collapsed rail's counterpart: the checklist icon with a badge of the
 *  rows left; opens the nav, where the checklist is. Nothing when none are
 *  left. */
export function SetupChecklistRailButton(): React.JSX.Element | null {
  const tip = useTip()
  const { rows } = useSetupChecklistRows()
  if (!rows) return null
  const left = rowsLeft(rows)
  if (left === 0) return null
  const label = `${CHECKLIST_TITLE}: ${leftText(left)}`
  return (
    <button
      type="button"
      data-material="frost"
      data-frost-shape="round"
      data-nav-control=""
      data-k2-focus=""
      data-testid="setup-rail"
      className="relative no-drag flex items-center justify-center w-8 h-8 flex-shrink-0 text-[var(--color-text-muted)] hover:text-[var(--color-text-secondary)] hover:bg-[var(--color-bg-hover)] transition-colors"
      title={tip(label)}
      aria-label={label}
      onClick={() => useSidebarStore.getState().expand()}
    >
      <ChecklistIcon />
      <span
        aria-hidden="true"
        data-testid="setup-rail-count"
        className="absolute -top-0.5 -right-0.5 min-w-[14px] h-[14px] px-0.5 flex items-center justify-center text-[8px] font-bold tabular-nums text-[var(--color-on-accent)] bg-[var(--color-accent)] rounded-[var(--radius-badge)]"
      >
        {left}
      </span>
    </button>
  )
}
