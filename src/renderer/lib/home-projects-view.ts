// Home → Projects across servers (prd-home-cross-server-projects-tickets-v1
// H4/H5; K2 Design's spec §2–§3): the pure pieces. What an Added row shows
// from its server's last read, the picker's words per server state, the
// reorder announcement and the Add button's words. No requests here: the
// reads live in `stores/home-projects-live`.

import type { ProjectGroup } from '@/components/Projects/projects-api'
import type { AddedProject } from '@/stores/home-projects'
import { parseAddedProjectAddress } from '@/lib/added-project-address'

/** One server's state for Home Projects (the Tickets words, without
 *  `same-as`: an added project names its server by host key). */
export type ProjectServerState =
  | 'checking'
  | 'live'
  | 'offline'
  | 'sign-in'
  | 'no-access'
  | 'update-needed'
  | 'removed'
  /** The project's server isn't saved on this computer (the list came from
   *  another device): add it, or sign in, to open it. */
  | 'not-saved'

/** The words for a server this computer can't ask (`not-saved`). */
export const NOT_SAVED_TITLE = 'Not saved on this computer'

/** The server tag's light for a project state: a removed project's server
 *  still answers; a server not saved here is neither live nor offline. */
export function tagState(
  state: ProjectServerState | undefined,
): Exclude<ProjectServerState, 'not-saved'> | undefined {
  if (state === 'not-saved') return 'checking'
  return state
}

/** Waiting and unread for one project's chat, from that server's
 *  `thread/unread`. */
export interface ProjectCounts {
  unread: number
  waiting: number
  muted: boolean
}

/** One server's last read for Home Projects. */
export interface ProjectServerRead {
  hostKey: string
  label: string
  state: ProjectServerState
  /** Why it isn't live (a tooltip), or null. */
  detail: string | null
  /** Its projects from the last good read (kept while offline), or null
   *  before the first good read. */
  groups: ProjectGroup[] | null
  /** Per project id, from the last good read. */
  counts: Record<string, ProjectCounts>
  fetchedAt: number | null
}

/** What an Added row shows. */
export interface AddedRowView {
  address: string
  groupId: string
  hostKey: string
  /** The server's name for it when known, else the saved label. */
  name: string
  /** live: on its server; removed: its server lists no such project;
   *  otherwise the server's state (the row keeps the saved label). */
  state: ProjectServerState
  /** The live project, when its server listed it. */
  group: ProjectGroup | null
  /** The server's name differs from the saved label. */
  renamed: boolean
  /** Counts, only while the server answers. */
  counts: ProjectCounts | null
}

/** A label as plain text for display: control, line-separator and
 *  direction-mark or -override characters out (a synced label is someone's words, never markup or a
 *  way to reorder the row's text), trimmed. */
export function plainLabel(label: string): string {
  return label.replace(/[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u2028\u2029\u202a-\u202e\u2066-\u2069]/g, '').trim()
}

/** An Added row from the saved item and its server's last read. */
export function addedRowView(project: AddedProject, read: ProjectServerRead | undefined): AddedRowView | null {
  const parsed = parseAddedProjectAddress(project.address)
  if (!parsed) return null
  const base = { address: project.address, groupId: parsed.groupId, hostKey: parsed.hostKey }
  if (!read || read.groups === null) {
    return { ...base, name: plainLabel(project.label) || parsed.groupId, state: read?.state ?? 'checking', group: null, renamed: false, counts: null }
  }
  const group = read.groups.find((g) => g.id === parsed.groupId) ?? null
  if (!group) {
    // A server that answers and lists no such project: removed there. A
    // server that didn't answer this time keeps its last rows' word.
    const state: ProjectServerState = read.state === 'live' ? 'removed' : read.state
    return { ...base, name: plainLabel(project.label) || parsed.groupId, state, group: null, renamed: false, counts: null }
  }
  const live = read.state === 'live'
  return {
    ...base,
    name: plainLabel(group.name) || parsed.groupId,
    state: read.state,
    group,
    renamed: plainLabel(group.name) !== '' && group.name !== project.label,
    counts: live ? (read.counts[group.id] ?? { unread: 0, waiting: 0, muted: false }) : null,
  }
}

/** The picker's word under a server's name (§2.2). */
export function pickerServerWord(read: ProjectServerRead | undefined): string {
  if (!read) return 'Checking…'
  switch (read.state) {
    case 'live': {
      const n = read.groups?.length ?? 0
      return n === 1 ? '1 project' : `${n} projects`
    }
    case 'checking':
      return 'Checking…'
    case 'offline':
      return 'Offline'
    case 'sign-in':
      return 'Sign in'
    case 'no-access':
      return 'No access'
    case 'update-needed':
      return 'Needs an update'
    case 'removed':
      return 'Removed'
    case 'not-saved':
      return NOT_SAVED_TITLE
  }
}

/** The picker's note in the projects column for a server it can't list
 *  (§2.2's table), or null when it lists. */
export function pickerNote(
  read: ProjectServerRead | undefined,
  label: string,
): { lead: string; rest: string; action: 'retry' | 'sign-in' | null } | null {
  const state = read?.state ?? 'checking'
  switch (state) {
    case 'live':
    case 'checking':
      return null
    case 'offline':
      return { lead: `${label} didn’t answer.`, rest: ' Its projects show when it’s back.', action: 'retry' }
    case 'sign-in':
      return { lead: `Sign in to ${label}`, rest: ' to see its projects.', action: 'sign-in' }
    case 'no-access':
      return { lead: '', rest: `Your login on ${label} can’t see projects.`, action: null }
    case 'update-needed':
      return { lead: `Update ${label}`, rest: ' to add its projects.', action: null }
    case 'removed':
      return { lead: '', rest: `${label} was removed from this computer.`, action: null }
    case 'not-saved':
      return { lead: '', rest: `${label} isn’t saved on this computer.`, action: null }
  }
}

/** The Add button's words: "Add" (disabled) for none, "Add 1 project",
 *  "Add N projects". */
export function addProjectsButtonText(n: number): string {
  if (n <= 0) return 'Add'
  return n === 1 ? 'Add 1 project' : `Add ${n} projects`
}

/** What the live region says after a move (§2.3). */
export function movedAnnouncement(name: string, index: number, total: number): string {
  return `${name} moved to ${index + 1} of ${total}`
}

/** Where a dragged row lands: the index among `mids` (each row's vertical
 *  middle, in list order, the dragged row's own included) for a pointer at
 *  `y`, as the dragged row's new index. */
export function dropIndex(mids: readonly number[], from: number, y: number): number {
  let to = 0
  for (let i = 0; i < mids.length; i++) {
    if (i === from) continue
    if (y > mids[i]) to += 1
  }
  return Math.max(0, Math.min(mids.length - 1, to))
}

/** The list with the item at `from` moved to `to`. */
export function moveItem<T>(list: readonly T[], from: number, to: number): T[] {
  const next = [...list]
  if (from < 0 || from >= next.length) return next
  const [x] = next.splice(from, 1)
  next.splice(Math.max(0, Math.min(next.length, to)), 0, x)
  return next
}
