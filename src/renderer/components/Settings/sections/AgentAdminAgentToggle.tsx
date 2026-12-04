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

import { useCallback, useEffect, useState } from 'react'
import { Toggle } from '@/components/ui'
import { fetchViewerRole } from '@/components/Presence/PresenceKickButton'
import { daemonErrorText } from '@/lib/daemon-error'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { presenceToken } from '@/lib/presence-confirm'
import { PRODUCT_NAME } from '@/lib/brand'
import type { ServerScope } from '@/kessel/server-scope'
import type { ProjectWithWorkspaces } from '@/stores/projects'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveNote, SettingSwitchRow, useSaveStatus } from '../controls/SettingControls'

/** The boot-status key the row waits for. */
export const ADMIN_AGENTS_FEATURE = 'admin-agents-v1' as const
export const ADMIN_AGENT_ROW = 'projects.admin-agent'
export const ADMIN_AGENT_LABEL = `${PRODUCT_NAME} Admin Agent`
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

  if (!listed) return null
  const { show, canFlip } = adminAgentRights(role)
  if (!show) return null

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
        const token = await presenceToken((r, b) => daemonCliPost(scope, r, b), ask)
        if (!token) throw e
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
              aria-label={ADMIN_AGENT_LABEL}
              disabled={busy || !canFlip || on === null}
              data-settings-id={ADMIN_AGENT_ROW}
              data-testid="admin-agent-toggle"
              title={
                role === null || on === null
                  ? 'Checking this server'
                  : !canFlip
                    ? "Only the server's owner turns this on or off"
                    : on
                      ? "This agent manages your other agents' permissions"
                      : "This agent doesn't manage other agents"
              }
            />
          </>
        }
      >
        <div className={SETTING_ROW_LABEL}>{ADMIN_AGENT_LABEL}</div>
        <div className={compact ? 'hidden' : SETTING_ROW_HINT}>{ADMIN_AGENT_HINT}</div>
        {error ? (
          <div className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="admin-agent-error">
            {error}
          </div>
        ) : null}
      </SettingSwitchRow>
    </div>
  )
}
