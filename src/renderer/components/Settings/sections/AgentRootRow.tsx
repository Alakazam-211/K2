// An agent's root, read-only (prd-agent-toolchains-v1 §1: "No root:
// fenced" next to the fence). The daemon decides root from the workspace's
// fence at each request; this row only shows what it says:
// GET /cli/sudo/whoami?workspace=<project id> → `fenced`, `isolationMode`,
// `root` (none | installs+cards | passthrough), `helper`. A login that may
// not read it (403), an older server or an unknown workspace (404), or a
// server with no root helper and no fence shows nothing. No switch here:
// the fence is the owner's (`k2 agent isolation <ws> fence|off`).

import React, { useEffect, useState } from 'react'
import { Tag } from '@/components/ui'
import { daemonCliGet } from '@/lib/daemon-cli'
import { httpStatusOf } from '@/lib/daemon-http-error'
import type { ServerScope } from '@/kessel/server-scope'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SettingSwitchRow, SettingsGroup } from '../controls/SettingControls'

export const AGENT_ROOT_ROW = 'projects.agent-root'
export const NO_ROOT_FENCED = 'No root: fenced'

export interface AgentRootWhoami {
  fenced?: boolean
  root?: string
  isolationMode?: string
  helper?: boolean
}

/** The row's tag and line for what the server said, or null to hide it. */
export function agentRootWords(w: AgentRootWhoami): { tag: string; tone: 'warn' | 'neutral' | 'danger'; hint: string } | null {
  if (w.fenced === true) {
    return {
      tag: NO_ROOT_FENCED,
      tone: 'warn',
      hint: 'Its folder fence is on, so it runs nothing as root: no installs and no cards. Turning its fence off gives it root.',
    }
  }
  if (w.helper === false) return null
  if (w.root === 'passthrough') {
    return {
      tag: 'Full root',
      tone: 'danger',
      hint: 'Agents can use sudo without a password (Settings → General → Advanced), so it runs any command as root with no card. Each one is logged.',
    }
  }
  if (w.root === 'installs+cards') {
    return {
      tag: 'Installs',
      tone: 'neutral',
      hint: 'Package installs run with no card. Any other root command is a card for that exact command, every time.',
    }
  }
  return null
}

export function AgentRootRow({ workspaceId, scope }: { workspaceId: string; scope: ServerScope }): React.JSX.Element | null {
  const [who, setWho] = useState<AgentRootWhoami | null>(null)
  const [error, setError] = useState<string | null>(null)

  useEffect(() => {
    let live = true
    setWho(null)
    setError(null)
    daemonCliGet<AgentRootWhoami>(scope, 'sudo/whoami', { workspace: workspaceId })
      .then((w) => {
        if (live) setWho(w)
      })
      .catch((e) => {
        if (!live) return
        const st = httpStatusOf(e)
        if (st === 403 || st === 404) return
        setError(`Couldn't read this agent's root: ${e instanceof Error ? e.message : String(e)}`)
      })
    return () => {
      live = false
    }
  }, [scope, workspaceId])

  const words = who ? agentRootWords(who) : null
  if (!words && !error) return null
  return (
    <SettingsGroup title="Root (sudo)" card>
      <SettingSwitchRow
        settingId={AGENT_ROOT_ROW}
        testId="agent-root-row"
        control={words ? <Tag tone={words.tone} data-testid="agent-root-tag">{words.tag}</Tag> : null}
      >
        <div className={SETTING_ROW_LABEL}>Root on this server</div>
        {words ? <div className={SETTING_ROW_HINT}>{words.hint}</div> : null}
        {error ? (
          <p role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1">
            {error}
          </p>
        ) : null}
      </SettingSwitchRow>
    </SettingsGroup>
  )
}
