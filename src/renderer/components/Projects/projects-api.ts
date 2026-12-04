// Projects V1 P4 — renderer-side client for the daemon's
// `/cli/project-group/*` routes (P2, project_group_routes.rs) + the pure
// helpers the Projects page renders from.
//
// Wire shapes mirror k2-core's `ProjectGroup`/`ProjectGroupDashboard`
// (camelCase serde — crates/k2-core/src/project_groups.rs) and the show
// route's enriched member rows. All calls ride the HOST-AWARE
// daemonCliGet/daemonCliPost layer (the feedback-api idiom), so remoting
// into a server renders THAT server's projects.

import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { asArray } from '@/lib/as-array'
import { readFileText } from '@/lib/read-file-text'
import type { ServerScope } from '@/kessel/server-scope'

/** The views a project can open its agents in (prd-projects-threads-v1 §4;
 *  k2-core `project_groups::DEFAULT_VIEWS`). Split is an Agents-page view
 *  only and never a project default. */
export type ProjectDefaultView = 'terminal' | 'thread' | 'chatter'

export const PROJECT_DEFAULT_VIEWS: readonly ProjectDefaultView[] = ['terminal', 'thread', 'chatter']

/** One group row (`/cli/project-group/list` + the create/pin responses). */
export interface ProjectGroup {
  id: string
  name: string
  /** `projects.id` of the PoC; null only while the group is memberless. */
  pocWorkspaceId: string | null
  /** Canonical nav Pinned-section flag (resolved Q4). */
  pinned: boolean
  /** §6.7.7 avatar fallback background (`#rrggbb`); null = the hashed
   *  palette. The icon dataUrl is deliberately NOT here — it rides its
   *  own GET (`fetchProjectGroupIcon`) so list/show stay light. */
  color: string | null
  sortOrder: number
  createdAt: number
  updatedAt: number
  memberCount: number
  /** Present on newer daemons' list payload (possibly empty). When every
   *  row carries this array, the nav skips N `show`s for chips. */
  memberWorkspaceIds?: string[]
  /** 0.46.1 daemons: the icon's cache key (changes exactly when the icon
   *  does; null = no icon). Absent (undefined) from older daemons — then
   *  the icon cache falls back to event-driven invalidation. */
  iconKey?: string | null
  /** The view the project's agent tiles open in (migration 0282). Absent
   *  (undefined) from daemons before it: read it through
   *  `projectDefaultView`, which treats absent as `thread`. */
  defaultView?: ProjectDefaultView
}

/** A project's default view, `thread` when the daemon predates 0282 (field
 *  absent) or sends a word this client doesn't know. */
export function projectDefaultView(group: Pick<ProjectGroup, 'defaultView'>): ProjectDefaultView {
  const v = group.defaultView
  return v !== undefined && PROJECT_DEFAULT_VIEWS.includes(v) ? v : 'thread'
}

/** A member row as `show` enriches it (workspace registry name/path +
 *  agent display name). name/path are null when the workspace has been
 *  unregistered since it was added. */
export interface ProjectGroupMemberInfo {
  workspaceId: string
  name: string | null
  path: string | null
  agentName: string | null
  createdAt: number
  /** Whether the agent has a live session, as `show` was read (the answer
   *  `sessions/lookup-by-agent` gives, for every member at once). A
   *  snapshot: no event moves it; the page reads `show` again on a member
   *  change and on its session starting or ending. Absent from older
   *  daemons: unknown. */
  sessionAlive?: boolean
  sessionId?: string | null
  /** 0302: the view this agent's tile opens in, for everyone: its own,
   *  else the project's. Absent from older daemons: read it through
   *  `memberDefaultView`. */
  defaultView?: ProjectDefaultView
  /** 0302: the agent's own view, or null when it follows the project's. */
  ownDefaultView?: ProjectDefaultView | null
}

/** The view a member's tile opens in when nobody switched it: its own,
 *  else the project's (`projectDefaultView`). A word this client doesn't
 *  know falls back the same way. */
export function memberDefaultView(
  member: Pick<ProjectGroupMemberInfo, 'defaultView'>,
  project: Pick<ProjectGroup, 'defaultView'>,
): ProjectDefaultView {
  const v = member.defaultView
  return v !== undefined && PROJECT_DEFAULT_VIEWS.includes(v) ? v : projectDefaultView(project)
}

/** The member's own view, or null when it follows the project's (or the
 *  daemon predates 0302). */
export function memberOwnDefaultView(member: Pick<ProjectGroupMemberInfo, 'ownDefaultView'>): ProjectDefaultView | null {
  const v = member.ownDefaultView
  return v !== undefined && v !== null && PROJECT_DEFAULT_VIEWS.includes(v) ? v : null
}

/** Whether a session event's folder is one of the project's agents (the
 *  page reads `show` again then, so the nav's awake/asleep is current). */
export function pathIsMember(members: Pick<ProjectGroupMemberInfo, 'path'>[], path: string | null | undefined): boolean {
  if (!path) return false
  const norm = (p: string): string => p.replace(/\\/g, '/').replace(/\/+$/, '')
  const want = norm(path)
  return members.some((m) => m.path !== null && norm(m.path) === want)
}

/** Whether this daemon has per-agent views (0302): its `show` members carry
 *  `ownDefaultView` (null included). */
export function daemonKnowsMemberViews(members: Pick<ProjectGroupMemberInfo, 'ownDefaultView'>[]): boolean {
  return members.some((m) => m.ownDefaultView !== undefined)
}

export interface ProjectGroupDashboard {
  id: string
  groupId: string
  name: string
  /** Versioned layout blob (§6.3) — P5 parses it; P4 renders placeholders. */
  layoutJson: string
  revision: number
  position: number
  createdAt: number
  updatedAt: number
}

/** The `show` wire shape: the group's fields flat + members + dashboards. */
export interface ProjectGroupShow extends ProjectGroup {
  members: ProjectGroupMemberInfo[]
  dashboards: ProjectGroupDashboard[]
}

export interface ProjectGroupMessage {
  id: string
  groupId: string
  author: string
  body: string
  createdAt: number
  /** Per-group sequence, 1..n (thread-read-v1 servers; absent before). The
   *  read cursor compares against it. */
  seq?: number
  /** `person` | `agent` (thread-read-v1 servers). */
  authorKind?: string
}

/** One page of the chat stream, oldest-first (`MessagePage` wire shape).
 *  `truncated` = more rows matched than the effective limit allowed. */
export interface ProjectGroupMessagesPage {
  messages: ProjectGroupMessage[]
  truncated: boolean
}

/** The `msg` POST response: the stored row + the §4.3 delivery outcome
 *  (`delivered` / `deliveryReason` / `deliveredSessionId`) — a delivery
 *  failure never fails the store, so this is always an Ok shape. */
export interface PostedProjectGroupMessage {
  id: string
  groupId: string
  author: string
  body: string
  createdAt: number
  delivered: boolean
  deliveryReason: string | null
  deliveredSessionId: string | null
  /** thread-read-v1 servers: the stored line's per-group seq. */
  seq?: number
  authorKind?: string
}

/** GET /cli/project-group/list — all groups, pinned-first then
 *  sort_order then name (daemon-side ordering; the nav renders as-is). */
export async function fetchProjectGroups(scope: ServerScope): Promise<ProjectGroup[]> {
  const res = await daemonCliGet<{ ok: boolean; groups: ProjectGroup[] }>(scope, 'project-group/list')
  return asArray<ProjectGroup>(res?.groups)
}

/** GET /cli/project-group/show?group=<id|name> — one group with enriched
 *  members + its dashboards ('Main' only in V1). */
export async function fetchProjectGroupShow(scope: ServerScope, group: string): Promise<ProjectGroupShow> {
  const show = await daemonCliGet<ProjectGroupShow>(scope, 'project-group/show', { group })
  // asArray: an older or odd server can send `members`/`dashboards` as an
  // object; the page spreads `dashboards` in render (orderedDashboards).
  return {
    ...show,
    members: asArray<ProjectGroupMemberInfo>(show?.members),
    dashboards: asArray<ProjectGroupDashboard>(show?.dashboards),
  }
}

/** POST /cli/project-group/create — `{name}` → the new group (the daemon
 *  auto-creates its 'Main' dashboard). Throws on `name_taken`. */
export async function createProjectGroup(scope: ServerScope, name: string): Promise<ProjectGroup> {
  return daemonCliPost<ProjectGroup>(scope, 'project-group/create', { name })
}

/** POST /cli/project-group/pin — canonical nav Pinned-section flag.
 *  Answers with the updated group. */
export async function pinProjectGroup(scope: ServerScope, group: string, pinned: boolean): Promise<ProjectGroup> {
  return daemonCliPost<ProjectGroup>(scope, 'project-group/pin', { group, pinned })
}

/** POST /cli/project-group/rename — `{group, name}` → the renamed
 *  group. Throws on `name_taken` (P8 Settings surfaces it inline). */
export async function renameProjectGroup(scope: ServerScope, group: string, name: string): Promise<ProjectGroup> {
  return daemonCliPost<ProjectGroup>(scope, 'project-group/rename', { group, name })
}

/** POST /cli/project-group/delete — cascades the group's member/
 *  message/dashboard rows only, NEVER the workspaces themselves
 *  (locked default, §6.5 danger zone). */
export async function deleteProjectGroup(scope: ServerScope, group: string): Promise<void> {
  await daemonCliPost(scope, 'project-group/delete', { group })
}

/** POST /cli/project-group/add-member — `workspace` accepts a name,
 *  absolute path, or workspace UUID; the FIRST member of an empty
 *  group auto-becomes the PoC (daemon rule). */
export async function addProjectGroupMember(scope: ServerScope, group: string, workspace: string): Promise<void> {
  await daemonCliPost(scope, 'project-group/add-member', { group, workspace })
}

/** POST /cli/project-group/remove-member — removing the PoC throws the
 *  409 `poc_successor_required` backstop (the Settings UI disables the
 *  button first; §6.5). */
export async function removeProjectGroupMember(scope: ServerScope, group: string, workspace: string): Promise<void> {
  await daemonCliPost(scope, 'project-group/remove-member', { group, workspace })
}

/** POST /cli/project-group/set-poc — the reassignment dropdown's
 *  write; the target must already be a member (`not_a_member`). */
export async function setProjectGroupPoc(scope: ServerScope, group: string, workspace: string): Promise<ProjectGroup> {
  return daemonCliPost<ProjectGroup>(scope, 'project-group/set-poc', { group, workspace })
}

/** GET /cli/project-group/icon — the group's icon dataUrl (§6.7.7),
 *  deliberately outside list/show payloads. `found:false` (or a null
 *  dataUrl) = unset; the avatar falls back to color + initials. */
export async function fetchProjectGroupIcon(
  scope: ServerScope,
  group: string,
): Promise<{ found: boolean; dataUrl: string | null; iconKey?: string | null }> {
  const res = await daemonCliGet<{
    ok: boolean
    found: boolean
    dataUrl: string | null
    iconKey?: string | null
  }>(scope, 'project-group/icon', { group })
  const out: { found: boolean; dataUrl: string | null; iconKey?: string | null } = {
    found: res.found ?? false,
    dataUrl: res.dataUrl ?? null,
  }
  // 0.46.1 daemons report the key the blob was cached under.
  if (res.iconKey !== undefined) out.iconKey = res.iconKey
  return out
}

/** POST /cli/project-group/set-icon — `{group, dataUrl}`; null clears.
 *  `data:image/*` only, ~2MB cap daemon-side (the crop dialog's 128px
 *  PNG is far under). Owner-or-admin; emits groups-changed, which drops
 *  the icon cache (group-icon-cache.ts) so avatars refetch. */
export async function setProjectGroupIcon(
  scope: ServerScope,
  group: string,
  dataUrl: string | null,
): Promise<{ iconKey?: string | null }> {
  const res = await daemonCliPost<{ iconKey?: string | null } | null>(scope, 'project-group/set-icon', {
    group,
    dataUrl,
  })
  // 0.46.1 daemons answer with the new icon's cache key.
  return res && res.iconKey !== undefined ? { iconKey: res.iconKey } : {}
}

/** POST /cli/project-group/set-color — `{group, color}` (`#rrggbb`);
 *  null clears back to the hashed palette. Owner-or-admin; emits
 *  groups-changed, so the list refetch carries the new `color`. */
export async function setProjectGroupColor(
  scope: ServerScope,
  group: string,
  color: string | null,
): Promise<void> {
  await daemonCliPost(scope, 'project-group/set-color', { group, color })
}

/** POST /cli/project-group/set-default-view — `{group, view}`; answers the
 *  updated group. Owner or admin (an agent needs 'Manage K2 projects'); a
 *  Member gets 403 `forbidden`, a bad view 400 `usage`. Emits
 *  groups-changed, so the list refetch carries the new `defaultView`. */
export async function setProjectGroupDefaultView(
  scope: ServerScope,
  group: string,
  view: ProjectDefaultView,
): Promise<ProjectGroup> {
  return daemonCliPost<ProjectGroup>(scope, 'project-group/set-default-view', { group, view })
}

/** The `set-member-default-view` answer: the member's `show` fields. */
export interface MemberDefaultViewResult {
  ok: boolean
  groupId: string
  workspaceId: string
  defaultView: ProjectDefaultView
  ownDefaultView: ProjectDefaultView | null
}

/** POST /cli/project-group/set-member-default-view (0302) — `{group,
 *  workspace, view}`: the view one agent's tile opens in, for everyone;
 *  `view: null` makes it follow the project's again (the key is always
 *  sent). Same rule as `set-default-view`: owner or admin (an agent needs
 *  'Manage K2 projects'); a Member gets 403 `forbidden`, a workspace
 *  outside the project 403 `not_a_member`. Emits members-changed. */
export async function setProjectGroupMemberDefaultView(
  scope: ServerScope,
  group: string,
  workspace: string,
  view: ProjectDefaultView | null,
): Promise<MemberDefaultViewResult> {
  return daemonCliPost<MemberDefaultViewResult>(scope, 'project-group/set-member-default-view', { group, workspace, view })
}

/** POST /cli/project-group/dashboard/rename — P8's §6.5 Main-row
 *  rename (owner-or-admin gated daemon-side, like save-layout). Emits
 *  `project-group:groups-changed`, so open `show` views refetch. */
export async function renameProjectGroupDashboard(
  scope: ServerScope,
  group: string,
  dashboardId: string,
  name: string,
): Promise<ProjectGroupDashboard> {
  return daemonCliPost<ProjectGroupDashboard>(scope, 'project-group/dashboard/rename', {
    group,
    dashboardId,
    name,
  })
}

/** POST /cli/project-group/dashboard/create — `{group, name}` → the
 *  new dashboard (§6.7.6; owner-or-admin gated like save-layout).
 *  Throws on 409 `name_taken` (Settings surfaces it inline). Emits
 *  `project-group:groups-changed`, so open `show` views refetch. */
export async function createProjectGroupDashboard(
  scope: ServerScope,
  group: string,
  name: string,
): Promise<ProjectGroupDashboard> {
  const res = await daemonCliPost<{ ok: boolean; dashboard: ProjectGroupDashboard }>(scope,
    'project-group/dashboard/create',
    { group, name },
  )
  return res.dashboard
}

/** POST /cli/project-group/dashboard/delete — deleting a project's
 *  LAST dashboard is refused with 409 `last_dashboard` (§6.7.6; the
 *  Settings UI also disables the button when only one exists). Never
 *  touches sessions/workspaces. */
export async function deleteProjectGroupDashboard(
  scope: ServerScope,
  group: string,
  dashboardId: string,
): Promise<void> {
  await daemonCliPost(scope, 'project-group/dashboard/delete', { group, dashboardId })
}

/** POST /cli/project-group/dashboard/reorder — `{group, order}` writes
 *  the full id order → the reordered dashboard rows (new `position`s).
 *  Owner-or-admin gated; emits `project-group:groups-changed`. */
export async function reorderProjectGroupDashboards(
  scope: ServerScope,
  group: string,
  order: string[],
): Promise<ProjectGroupDashboard[]> {
  const res = await daemonCliPost<{ ok: boolean; dashboards: ProjectGroupDashboard[] }>(scope,
    'project-group/dashboard/reorder',
    { group, order },
  )
  return res.dashboards ?? []
}

/** One resource from `GET /cli/project-group/resources` (html-docs is a
 *  compat alias). Wire kept so Settings + old clients keep parsing. */
export interface ProjectGroupHtmlDoc {
  workspaceId: string
  workspaceName: string | null
  agentName: string | null
  filePath: string
  fileName: string
  missing?: boolean
  /** `path_escape`: the pin now leads outside its workspace ({@link pinEscaped}). */
  error?: string
}

/** One row from `GET /cli/workspace/resources`. */
export interface WorkspaceResource {
  filePath: string
  fileName: string
  addedAt?: number
  missing?: boolean
  /** `path_escape`: the pin now leads outside its workspace ({@link pinEscaped}). */
  error?: string
}

/** The daemon's read-time refusal for a pinned row (0.47.0): the file was
 *  replaced, after it was pinned, by a link out of its workspace. */
export const PIN_ESCAPED = 'path_escape'

/** The words a person sees when an escaped pin is refused. */
export const PIN_ESCAPED_TEXT =
  'This pinned file now leads outside its workspace (path_escape), so it is not opened. Unpin it, or pin the real file again.'

/** A list row the daemon marked escaped: never open it. */
export function pinEscaped(row: { error?: string } | null | undefined): boolean {
  return row?.error === PIN_ESCAPED
}

/** Whether the pin `(workspace, filePath)` leads outside its workspace now,
 *  from a fresh list (the daemon re-checks every row when it lists). */
export async function pinnedRowEscaped(scope: ServerScope, workspace: string, filePath: string): Promise<boolean> {
  const rows = await fetchWorkspaceResources(scope, workspace)
  return pinEscaped(rows.find((r) => r.filePath === filePath))
}

/** A pinned file's text, read only after the daemon's read-time check:
 *  an escaped pin throws {@link PIN_ESCAPED} and is never read. */
export async function readPinnedText(scope: ServerScope, workspace: string, filePath: string): Promise<string> {
  if (await pinnedRowEscaped(scope, workspace, filePath)) throw new Error(PIN_ESCAPED_TEXT)
  return readFileText(scope, filePath)
}

/** GET /cli/workspace/resources?workspace= name|path|UUID. */
export async function fetchWorkspaceResources(scope: ServerScope, workspace: string): Promise<WorkspaceResource[]> {
  const res = await daemonCliGet<{ ok: boolean; docs: WorkspaceResource[] }>(scope,
    'workspace/resources',
    { workspace },
  )
  return res.docs ?? []
}

/** POST /cli/workspace/resources/add — `{workspace, path}`. Idempotent. */
export async function addWorkspaceResource(scope: ServerScope, workspace: string, path: string): Promise<void> {
  await daemonCliPost(scope, 'workspace/resources/add', { workspace, path })
}

/** POST /cli/workspace/resources/remove — `{workspace, path}`. 404 if missing. */
export async function removeWorkspaceResource(scope: ServerScope, workspace: string, path: string): Promise<void> {
  await daemonCliPost(scope, 'workspace/resources/remove', { workspace, path })
}

/** GET /cli/project-group/resources?group= — union of member Workspace
 *  Resources. Prefer this over the html-docs alias. */
export async function fetchProjectGroupResources(scope: ServerScope, group: string): Promise<ProjectGroupHtmlDoc[]> {
  const res = await daemonCliGet<{ ok: boolean; docs: ProjectGroupHtmlDoc[] }>(scope,
    'project-group/resources',
    { group },
  )
  return res.docs ?? []
}

/** GET /cli/project-group/html-docs?group= — compat alias of
 *  {@link fetchProjectGroupResources}. */
export async function fetchProjectGroupHtmlDocs(scope: ServerScope, group: string): Promise<ProjectGroupHtmlDoc[]> {
  return fetchProjectGroupResources(scope, group)
}

/** POST /cli/project-group/dashboard/save-layout — canonical
 *  last-write-wins save (§6.3a): the daemon bumps `revision` and emits
 *  `project-group:layout-changed {groupId, dashboardId, revision}`.
 *  Owner-or-admin gated daemon-side; the response is the saved
 *  dashboard row (its `revision` feeds the echo guard). */
export async function saveDashboardLayout(
  scope: ServerScope,
  group: string,
  dashboardId: string,
  layoutJson: string,
): Promise<ProjectGroupDashboard> {
  return daemonCliPost<ProjectGroupDashboard>(scope, 'project-group/dashboard/save-layout', {
    group,
    dashboardId,
    layoutJson,
  })
}

/** One pane a client may add to or take off a dashboard. */
export type DashboardPaneGesture =
  | { kind: 'terminal'; workspaceId: string }
  | { kind: 'htmlDoc'; workspaceId: string; filePath: string }

/** The dashboard after an add/remove; `changed: false` = nothing to do
 *  (already there / not there). */
export interface DashboardPaneResult extends ProjectGroupDashboard {
  changed: boolean
}

/** POST /cli/project-group/dashboard/add-pane — 0.46.1 daemon-first:
 *  send the ONE pane, the daemon appends it (right edge) under its own
 *  lock, so another client's change in between is never overwritten.
 *  Idempotent. Owner or admin. */
export async function addDashboardPane(
  scope: ServerScope,
  group: string,
  dashboardId: string,
  pane: DashboardPaneGesture,
): Promise<DashboardPaneResult> {
  return daemonCliPost<DashboardPaneResult>(scope, 'project-group/dashboard/add-pane', {
    group,
    dashboardId,
    pane,
  })
}

/** POST /cli/project-group/dashboard/remove-pane — the remove twin of
 *  {@link addDashboardPane}. */
export async function removeDashboardPane(
  scope: ServerScope,
  group: string,
  dashboardId: string,
  pane: DashboardPaneGesture,
): Promise<DashboardPaneResult> {
  return daemonCliPost<DashboardPaneResult>(scope, 'project-group/dashboard/remove-pane', {
    group,
    dashboardId,
    pane,
  })
}

/** GET /cli/project-group/messages — the single chat stream,
 *  oldest-first. No `after` → the LATEST `limit` (default 20, max 500);
 *  `after` is strictly-greater unix seconds (the incremental path). The
 *  P6 drawer loads the recent page and "loads earlier" by re-reading
 *  the tail with a bigger limit (there is no `before` param). */
export async function fetchProjectGroupMessages(
  scope: ServerScope,
  group: string,
  opts: { after?: number; limit?: number } = {},
): Promise<ProjectGroupMessagesPage> {
  const res = await daemonCliGet<{
    ok: boolean
    messages: ProjectGroupMessage[]
    truncated: boolean
  }>(scope, 'project-group/messages', { group, after: opts.after, limit: opts.limit })
  return { messages: res.messages ?? [], truncated: res.truncated ?? false }
}

/** POST /cli/project-group/msg — post to the project chat AS THE HUMAN
 *  OWNER (`author` omitted → the daemon defaults it to `owner`, the app
 *  drawer's attribution seam). The daemon stores, emits
 *  `project-group:message-created`, then best-effort injects into the
 *  PoC's canonical session; the outcome rides the response (§4.3/§6.4). */
export async function postProjectGroupMessage(
  scope: ServerScope,
  group: string,
  body: string,
  /** post-idempotency-v1: the post's own id (only to a server that lists
   *  the feature; the caller checks). A repeat with the same id answers the
   *  stored line with `duplicate: true` and posts nothing again. */
  clientMsgId?: string,
): Promise<PostedProjectGroupMessage> {
  return daemonCliPost<PostedProjectGroupMessage>(scope, 'project-group/msg', {
    group,
    body,
    ...(clientMsgId ? { clientMsgId } : {}),
  })
}

// ── Pure helpers (unit-tested in projects-api.test.ts) ────────────────────

/** The daemon's project-group error contract is
 *  `{"ok":false,"error":{"code","hint"}}`; daemon-cli surfaces the RAW
 *  body as the thrown Error's message when `error` isn't a plain string.
 *  Recover the stable code + hint from it (best-effort — a non-JSON
 *  message yields neither). */
export function daemonErrorInfo(err: unknown): { code?: string; hint?: string } {
  const msg = err instanceof Error ? err.message : String(err)
  try {
    const parsed = JSON.parse(msg)
    const e = parsed?.error
    if (e && typeof e === 'object') {
      return {
        code: typeof e.code === 'string' ? e.code : undefined,
        hint: typeof e.hint === 'string' ? e.hint : undefined,
      }
    }
  } catch {
    /* not the JSON error shape — fall through */
  }
  return {}
}

/** User-facing message for a failed create — surfaces `name_taken`
 *  specifically (§6.1: the inline new-project input shows it). */
export function createErrorMessage(err: unknown): string {
  const { code, hint } = daemonErrorInfo(err)
  if (code === 'name_taken') return hint ?? 'A project with that name already exists.'
  if (hint) return hint
  return err instanceof Error ? err.message : String(err)
}

function byteToHex(n: number): string | null {
  if (!Number.isFinite(n) || n < 0 || n > 255) return null
  return Math.round(n).toString(16).padStart(2, '0')
}

function rgbToHex(r: string, g: string, b: string): string | null {
  const rh = byteToHex(Number(r))
  const gh = byteToHex(Number(g))
  const bh = byteToHex(Number(b))
  if (rh === null || gh === null || bh === null) return null
  return `#${rh}${gh}${bh}`
}

/** Normalize a user-typed color to the daemon's `#rrggbb` contract:
 *  hex (`#rrggbb` / `#rgb` / no hash), `rgb()` / `rgba()`, or `r,g,b`.
 *  Case folds. null = not a color (the custom input shows an error). */
export function normalizeHexColor(input: string): string | null {
  const trimmed = input.trim()
  const hex = trimmed.replace(/^#/, '').toLowerCase()
  if (/^[0-9a-f]{6}$/.test(hex)) return `#${hex}`
  if (/^[0-9a-f]{3}$/.test(hex)) {
    return `#${hex[0]}${hex[0]}${hex[1]}${hex[1]}${hex[2]}${hex[2]}`
  }
  const rgbFn = trimmed.match(
    /^rgba?\(\s*([0-9]{1,3})\s*[, ]\s*([0-9]{1,3})\s*[, ]\s*([0-9]{1,3})(?:\s*[,/]\s*[0-9.]+\s*)?\)$/i,
  )
  if (rgbFn) return rgbToHex(rgbFn[1], rgbFn[2], rgbFn[3])
  const csv = trimmed.match(/^([0-9]{1,3})\s*,\s*([0-9]{1,3})\s*,\s*([0-9]{1,3})$/)
  if (csv) return rgbToHex(csv[1], csv[2], csv[3])
  return null
}

/** Nav partition: canonical Pinned section on top, unpinned below
 *  (Sidebar.tsx `pinnedProjects` idiom). The daemon already orders
 *  pinned-first / sort_order / name; this just splits the sections. */
export function partitionPinned<T extends { pinned: boolean }>(
  groups: T[],
): { pinned: T[]; unpinned: T[] } {
  return {
    pinned: groups.filter((g) => g.pinned),
    unpinned: groups.filter((g) => !g.pinned),
  }
}
