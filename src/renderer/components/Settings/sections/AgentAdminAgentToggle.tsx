// "<product> Admin Agent" for one agent (prd-k5-admin-agent-v3 §6.2): the
// top row of the Agent tab's Permissions. On: this agent manages the other
// agents' permissions with its own judgement and what its person tells it.
//
// Daemon-first: the row is drawn only while the server's `/boot-status`
// lists `admin-agents-v1` (the server switch reads on); its state is whether
// `GET /cli/admin-agent/list` names this workspace. Owner only, both ways
// (an Admin sees it read-only; a Member never sees it). A flip posts
// `POST /cli/admin-agent/switch {workspace, mode}`. On a Mac or Windows PC
// the daemon asks this computer's own check on the request; on a server
// with no prompt of its own it answers `vault_presence_required` with the
// step's `confirm`, which this row takes through the vault confirm (an owner
// login's password) and sends again with its token.
//
// In the Agent drawer (`compact`) there's no room for the hint, so the row's
// label says what the switch does, as the rows below it do, and an Admin
// gets one line saying who can change it. Settings keeps the name and hint.
//
// 0.47.5: while the server switch is off but the server takes Kessel's
// setup step (`admin-agent-setup-v1`), the server's Kessel shows the same
// row off; an Owner turning it on takes that step
// (`POST /cli/admin-agent/setup`), the one the Kessel sheet's line takes.
// So a Kessel made without the line (no way to confirm it's the Owner then)
// can be turned on later. Where there is still no way, the daemon's plain
// words show under the row.

import { useCallback, useEffect, useId, useState } from 'react'
import { Toggle } from '@/components/ui'
import { fetchViewerRole } from '@/components/Presence/PresenceKickButton'
import { daemonErrorText } from '@/lib/daemon-error'
import { daemonCliGet, daemonCliPost, presenceConfirm } from '@/lib/daemon-cli'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { PRODUCT_NAME } from '@/lib/brand'
import type { ServerScope } from '@/kessel/server-scope'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import { useFirstRunStore } from '@/stores/first-run'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveNote, SettingSwitchRow, SettingsGroup, useSaveStatus } from '../controls/SettingControls'

/** The boot-status key the row waits for. */
export const ADMIN_AGENTS_FEATURE = 'admin-agents-v1' as const
/** The server takes Kessel's setup step (the Kessel sheet's line, and the
 *  server's Kessel's row while the server switch is off). */
export const ADMIN_AGENT_SETUP_FEATURE = 'admin-agent-setup-v1' as const
export const ADMIN_AGENT_ROW = 'projects.admin-agent'
export const ADMIN_AGENT_LABEL = `${PRODUCT_NAME} Admin Agent`
/** The row's label in the Agent drawer, which hides the hint. */
export const ADMIN_AGENT_DRAWER_LABEL = 'Let this agent manage other agents’ permissions'
/** In the drawer, under the label, for someone who sees the row but can't change it. */
export const ADMIN_AGENT_LOCKED_LINE = 'Only an Owner can change this.'
/** K5 Onboarding's tour anchor on the row. */
export const ADMIN_AGENT_TOUR = 'agent-panel-admin-agent'
export const ADMIN_AGENT_HINT =
  "This agent can manage your other agents' permissions with its own judgement and what you tell it. You're told of every change and can undo it. It never changes itself, other admin agents, secrets, logins, roles or billing."

type Role = 'owner' | 'admin' | 'member'

/** Who sees the row and who may flip it (Owner only, both ways). */
export function adminAgentRights(role: Role | null): { show: boolean; canFlip: boolean } {
  if (role === 'member') return { show: false, canFlip: false }
  return { show: true, canFlip: role === 'owner' }
}

type ListAnswer = { agents?: { workspace?: unknown }[] }
type Confirm = { action?: unknown; secretId?: unknown }

/** The step's confirm when `err` is the daemon's "needs this computer's own
 *  check" refusal for an admin-agent step, else null. */
function adminConfirmOf(err: unknown): { action: string; secretId: string } | null {
  if (!(err instanceof DaemonHttpError) || err.code !== 'vault_presence_required') return null
  const c = (err.body as { confirm?: Confirm } | null)?.confirm
  if (!c || (c.action !== 'admin-agent' && c.action !== 'admin-agents') || typeof c.secretId !== 'string' || c.secretId === '') return null
  return { action: c.action, secretId: c.secretId }
}

/** The server's Kessel, from the setup status (`kesselSeat`, else the live
 *  `kessel`); null when unknown. Loads the status when `enabled` and
 *  nothing has yet. */
export function useServerKesselId(scope: ServerScope, enabled: boolean): string | null {
  const doc = useFirstRunStore((s) => s.entries[scope.id]?.doc ?? null)
  const known = useFirstRunStore((s) => scope.id in s.entries)
  useEffect(() => {
    if (enabled && !known) void useFirstRunStore.getState().load(scope)
  }, [enabled, known, scope])
  return doc?.kesselSeat?.workspaceId ?? doc?.kessel?.workspaceId ?? null
}

/** Draw the row for `projectId`: the server switch is on, or it is the
 *  server's Kessel on a server that takes the setup step. */
export function adminAgentRowShown(listed: boolean, setupStep: boolean, projectId: string, kesselId: string | null): boolean {
  return listed || (setupStep && kesselId !== null && kesselId === projectId)
}

/** Settings → an agent → Permissions: the row in its own group, drawn when
 *  [`adminAgentRowShown`] (the server switch on, or the server's Kessel on a
 *  server that takes the setup step). */
export function AdminAgentGroup({ project, scope }: { project: ProjectWithWorkspaces; scope: ServerScope }): React.JSX.Element | null {
  const listed = scope.serverSupports(ADMIN_AGENTS_FEATURE)
  const setupStep = scope.serverSupports(ADMIN_AGENT_SETUP_FEATURE)
  const kesselId = useServerKesselId(scope, !listed && setupStep)
  if (!adminAgentRowShown(listed, setupStep, project.id, kesselId)) return null
  return (
    <SettingsGroup title={ADMIN_AGENT_LABEL} card>
      <AgentAdminAgentToggle project={project} scope={scope} />
    </SettingsGroup>
  )
}

export function AgentAdminAgentToggle({
  project,
  scope,
  compact = false,
}: {
  project: ProjectWithWorkspaces
  scope: ServerScope
  compact?: boolean
}): React.JSX.Element | null {
  const listed = scope.serverSupports(ADMIN_AGENTS_FEATURE)
  const [role, setRole] = useState<Role | null>(null)
  const [on, setOn] = useState<boolean | null>(null)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const save = useSaveStatus()
  const lockedId = useId()

  const load = useCallback(async (): Promise<void> => {
    try {
      const list = await daemonCliGet<ListAnswer>(scope, 'admin-agent/list')
      setOn((list.agents ?? []).some((a) => a.workspace === project.id))
    } catch (e) {
      setError(daemonErrorText(e))
    }
  }, [scope, project.id])

  useEffect(() => {
    if (!listed) return
    let live = true
    void fetchViewerRole().then((r) => {
      if (live) setRole(r as Role | null)
    })
    void load()
    return () => {
      live = false
    }
  }, [listed, load])

  if (!listed) return <KesselAdminSetupRow project={project} scope={scope} compact={compact} />
  const { show, canFlip } = adminAgentRights(role)
  if (!show) return null
  const label = compact ? ADMIN_AGENT_DRAWER_LABEL : ADMIN_AGENT_LABEL
  // Only once the role is known, so it never flashes for an Owner.
  const locked = compact && role !== null && !canFlip

  const post = async (mode: 'on' | 'off', confirmToken?: string): Promise<void> => {
    const body: Record<string, unknown> = { workspace: project.id, mode }
    if (confirmToken) body.confirmToken = confirmToken
    await daemonCliPost(scope, 'admin-agent/switch', body)
  }

  const toggle = async (): Promise<void> => {
    if (busy || !canFlip || on === null) return
    const mode = on ? 'off' : 'on'
    setBusy(true)
    setError(null)
    try {
      try {
        await post(mode)
      } catch (e) {
        const ask = adminConfirmOf(e)
        if (!ask) throw e
        // The app's "Confirm it's you" sheet, as the other switches raise it.
        const token = await presenceConfirm(scope, ask)
        // Cancelled: nothing changed, nothing to report.
        if (!token) return
        await post(mode, token)
      }
      setOn(mode === 'on')
      save.saved()
    } catch (e) {
      setError(daemonErrorText(e))
      save.reset()
    } finally {
      setBusy(false)
    }
  }

  return (
    <div data-tour={ADMIN_AGENT_TOUR} data-testid="admin-agent-row">
      <SettingSwitchRow
        compact={compact}
        control={
          <>
            <SaveNote state={save.state} />
            <Toggle
              size={compact ? 'sm' : 'md'}
              checked={on === true}
              onChange={toggle}
              aria-label={label}
              aria-describedby={locked ? lockedId : undefined}
              disabled={busy || !canFlip || on === null}
              data-settings-id={ADMIN_AGENT_ROW}
              data-testid="admin-agent-toggle"
              title={
                role === null || on === null
                  ? 'Checking this server'
                  : !canFlip
                    ? 'Only an Owner turns this on or off'
                    : on
                      ? "This agent manages your other agents' permissions"
                      : "This agent doesn't manage other agents"
              }
            />
          </>
        }
      >
        <div className={SETTING_ROW_LABEL}>{label}</div>
        <div className={compact ? 'hidden' : SETTING_ROW_HINT}>{ADMIN_AGENT_HINT}</div>
        {locked ? (
          <p id={lockedId} className="type-hint text-[var(--color-text-secondary)]" data-testid="admin-agent-locked">
            {ADMIN_AGENT_LOCKED_LINE}
          </p>
        ) : null}
        {error ? (
          <div className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="admin-agent-error">
            {error}
          </div>
        ) : null}
      </SettingSwitchRow>
    </div>
  )
}

/** The server's Kessel while the server switch is off (0.47.5): the row,
 *  off; an Owner turns it on with Kessel's setup step. Nothing for any
 *  other agent, or on a server without the step. */
function KesselAdminSetupRow({
  project,
  scope,
  compact,
}: {
  project: ProjectWithWorkspaces
  scope: ServerScope
  compact: boolean
}): React.JSX.Element | null {
  const setupStep = scope.serverSupports(ADMIN_AGENT_SETUP_FEATURE)
  const kesselId = useServerKesselId(scope, setupStep)
  const shown = adminAgentRowShown(false, setupStep, project.id, kesselId)
  const [role, setRole] = useState<Role | null>(null)
  const [on, setOn] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const save = useSaveStatus()
  const lockedId = useId()

  useEffect(() => {
    if (!shown) return
    let live = true
    void fetchViewerRole().then((r) => {
      if (live) setRole(r as Role | null)
    })
    return () => {
      live = false
    }
  }, [shown])

  if (!shown) return null
  const { show, canFlip } = adminAgentRights(role)
  if (!show) return null
  const label = compact ? ADMIN_AGENT_DRAWER_LABEL : ADMIN_AGENT_LABEL
  const locked = compact && role !== null && !canFlip

  const post = async (confirmToken?: string): Promise<void> => {
    await daemonCliPost(scope, 'admin-agent/setup', confirmToken ? { confirmToken } : {})
  }

  // On only: off is the server switch's own row once it's on.
  const turnOn = async (): Promise<void> => {
    if (busy || !canFlip || on) return
    setBusy(true)
    setError(null)
    try {
      try {
        await post()
      } catch (e) {
        const ask = adminConfirmOf(e)
        if (!ask) throw e
        const token = await presenceConfirm(scope, ask)
        if (!token) return
        await post(token)
      }
      setOn(true)
      save.saved()
    } catch (e) {
      setError(daemonErrorText(e))
      save.reset()
    } finally {
      setBusy(false)
    }
  }

  return (
    <div data-tour={ADMIN_AGENT_TOUR} data-testid="admin-agent-setup-row">
      <SettingSwitchRow
        compact={compact}
        control={
          <>
            <SaveNote state={save.state} />
            <Toggle
              size={compact ? 'sm' : 'md'}
              checked={on}
              onChange={turnOn}
              aria-label={label}
              aria-describedby={locked ? lockedId : undefined}
              disabled={busy || !canFlip || on}
              data-settings-id={ADMIN_AGENT_ROW}
              data-testid="admin-agent-setup-toggle"
              title={role === null ? 'Checking this server' : !canFlip ? 'Only an Owner turns this on or off' : on ? "This agent manages your other agents' permissions" : "This agent doesn't manage other agents"}
            />
          </>
        }
      >
        <div className={SETTING_ROW_LABEL}>{label}</div>
        <div className={compact ? 'hidden' : SETTING_ROW_HINT}>{ADMIN_AGENT_HINT}</div>
        {locked ? (
          <p id={lockedId} className="type-hint text-[var(--color-text-secondary)]" data-testid="admin-agent-locked">
            {ADMIN_AGENT_LOCKED_LINE}
          </p>
        ) : null}
        {error ? (
          <div className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="admin-agent-error">
            {error}
          </div>
        ) : null}
      </SettingSwitchRow>
    </div>
  )
}
