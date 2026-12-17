// Settings is about the window's server: heartbeats open in the primary
// room's tabs.
import { NO_AUTO_TEXT } from '@/lib/no-auto-text'
import { PrimaryRoom } from '@/components/Room/PrimaryRoom'
import { floatMaterial } from '@/components/ui/float-material'
import { useTabsStore } from '@/stores/tabs'
import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { invoke } from '@tauri-apps/api/core'
import { emit } from '@tauri-apps/api/event'
import { daemonCliGet, daemonCliPostQuery } from '@/lib/daemon-cli'
import { asArray } from '@/lib/as-array'
import { launchHeartbeat } from '@/lib/heartbeat-launch'
import { primaryRoom } from '@/stores/room'
import { serverSupports } from '@/lib/server-capabilities'
import { heartbeatHistoryActorLine } from '@/lib/heartbeat-actor'
import { scheduleZoneLabel } from '@/lib/heartbeat-zone'
import { subscribeToWorkspaceTabEvents } from '@/stores/session-events'
import { useToastStore } from '@/stores/toast'
import type { SettingEntry } from '../searchManifest'
import { AIFileEditor } from '@/components/AIFileEditor/AIFileEditor'
import { FileViewerPane, type FileViewerHandle } from '@/components/FileViewerPane/FileViewerPane'
import { useResolvedAgentCommand } from '@/hooks/useResolvedAgentCommand'
import { buildEditorAgentArgs } from '@/lib/editor-agent-args'
import { SettingDropdown } from '../controls/SettingControls'
import { HeartbeatSessionPicker, openHeartbeatTarget } from '@/components/common/HeartbeatSessionPicker'
import {
  applyDeliveryTarget,
  deriveDeliveryTarget,
  setHeartbeatSession,
  type HeartbeatDeliveryTarget,
} from '@/lib/heartbeat-delivery'
import { primaryScope } from '@/kessel/server-scope'
import { HeartbeatStatusLine } from '@/components/common/HeartbeatStatusLine'
import { useHeartbeatDueRefetch } from '@/hooks/useHeartbeatDueRefetch'
import { DialogCloseButton, Toggle, Tag, useDialogCancel } from '@/components/ui'
import { PRODUCT_NAME } from '@/lib/brand'
import { isMissing, whenOf } from '@/lib/heartbeat-when'
import { WakeWhenLines } from '@/components/HeartbeatsPanel/WakeWhenLines'
import { useTip } from '@/lib/tip'

// ── Types mirroring the backend agent_heartbeats table ────────────────

export interface HeartbeatRow {
  id: string
  projectId: string
  name: string
  frequency: string
  specJson: string
  /** The daemon's schedule words ("Daily 9 AM", "Every 5m"); older
   *  servers leave it out. */
  scheduleText?: string
  wakeupPath: string
  enabled: boolean
  lastFired: string | null
  createdAt: number
  // 0.37.8 — when true, this heartbeat's WAKEUP.md prompt is delivered
  // into the workspace's pinned chat session via
  // `workspace_msg::deliver_live` instead of the heartbeat's own saved
  // session. The heartbeat's own last_session_id stays in the DB
  // untouched; switching away restores legacy targeting.
  useWorkspaceSession: boolean
  // Delivery drop-down (replaces the pinned-chat checkbox) — the
  // heartbeat's saved session. `lastSessionId` is stamped by fires AND
  // by an explicit "deliver into this saved session" pick;
  // `sessionProvider` is only stamped by the explicit pick (older
  // daemons omit the key). See `lib/heartbeat-delivery.ts`.
  lastSessionId: string | null
  sessionProvider?: string | null
  // Reliability overhaul (migration 0062) — failure/error visibility.
  consecutiveFailures: number
  nextRetryAt: string | null
  // Why the system (not the user) disabled this row: 'failures'
  // (auto-disabled after repeated failed fire-attempts) or
  // 'wakeup_missing'. null = user choice / enabled.
  disabledReason: string | null
  // Human-readable reason the schedule can never fire (unparseable
  // spec). null = schedule evaluates cleanly.
  scheduleError: string | null
  // S5 — why an enabled row is waiting, decided by the daemon
  // (`wakeup_empty`, `schedule_error`). Older daemons omit both.
  waitReason?: string | null
  waitDetail?: string | null
  // Heartbeat S3/S4 (HB24): the daemon's next fire (UTC RFC3339) and
  // when the wait reason last changed. Rendered by `HeartbeatStatusLine`
  // through the shared formatter (HB31); never computed here.
  nextFireAt?: string | null
  waitSince?: string | null
  // 0.46.15: the IANA zone the schedule's times are read in (null = the
  // server's clock), and the daemon's label for it: the zone, or
  // `server clock (UTC)`. Older daemons omit one or both.
  tz?: string | null
  zoneLabel?: string | null
  /** A wake-when heartbeat's check (`frequency: "when"`), read through
   *  `whenOf`: it has no clock, so no clock editor and no zone. */
  when?: unknown
}

/** Frequencies the daemon accepts (HB34). Anything else is refused. */
export const HEARTBEAT_FREQUENCIES = ['daily', 'weekly', 'monthly', 'yearly', 'hourly'] as const

/** Why the Add/Edit form can't submit yet, or null when it can. Pure so
 *  the rules are testable without rendering the modal. D6: Add requires
 *  wakeup instructions. */
export function scheduleFormError(
  spec: { frequency: string; every_seconds?: number },
  instructions: string,
  isEdit: boolean,
): string | null {
  if (!(HEARTBEAT_FREQUENCIES as readonly string[]).includes(spec.frequency)) {
    return spec.frequency ? `Choose a frequency ('${spec.frequency}' is not one)` : 'Choose a frequency'
  }
  if (spec.frequency === 'hourly' && spec.every_seconds !== undefined) {
    const s = spec.every_seconds
    if (!Number.isInteger(s) || s < 60) return 'Every (minutes) must be a whole number, at least 1'
  }
  if (!isEdit && instructions.trim() === '') {
    return 'Add wakeup instructions: what the agent should do each time this fires'
  }
  return null
}

// Mirrors src-tauri db::schema::HeartbeatFire (camelCase via serde rename).
interface HeartbeatFire {
  id: number
  projectId: string
  agentName: string | null
  scheduleName: string | null
  firedAt: string
  mode: string
  decision: string
  reason: string | null
  inboxPriority: string | null
  inboxCount: number | null
  durationMs: number | null
  /** 0125 (AH18): who did it — `owner-token`, `user:`, `agent:`, `app:`,
   *  `app-token:`; null for scheduler rows and older servers. */
  actor?: string | null
}

interface ScheduleSpec {
  frequency: 'daily' | 'weekly' | 'monthly' | 'yearly' | 'hourly'
  time?: string
  days?: string[]           // weekly: mon|tue|...
  days_of_month?: number[]  // monthly
  months?: string[]         // yearly
  every_seconds?: number    // hourly
  // Firing window (any frequency): fires — including catch-ups for
  // missed occurrences — happen only between start and end; a due fire
  // outside the window holds until the window next opens. Hourly has
  // always carried these keys; the reliability overhaul honors them
  // for every frequency. Absent = fire any hour.
  start?: string
  end?: string
}

const WEEK_DAYS = ['mon', 'tue', 'wed', 'thu', 'fri', 'sat', 'sun']
const MONTHS = ['jan', 'feb', 'mar', 'apr', 'may', 'jun', 'jul', 'aug', 'sep', 'oct', 'nov', 'dec']

function parseSpec(json: string): ScheduleSpec {
  try {
    const parsed = JSON.parse(json)
    return parsed
  } catch {
    return { frequency: 'daily', time: '09:00' }
  }
}

function describeLastFired(lastFired: string | null): string {
  if (!lastFired) return 'Never'
  try {
    const dt = new Date(lastFired)
    return dt.toLocaleString()
  } catch {
    return lastFired
  }
}

// ── Schedule editor modal ────────────────────────────────────────────

interface ScheduleEditorProps {
  initial?: { name: string; spec: ScheduleSpec }
  onCancel: () => void
  /** `instructions` is the WAKEUP.md body; required on Add, unused on Edit. */
  onSave: (name: string, spec: ScheduleSpec, instructions: string) => Promise<void>
  isEdit: boolean
}

function ScheduleEditor({ initial, onCancel, onSave, isEdit }: ScheduleEditorProps): React.JSX.Element {
  const [name, setName] = useState(initial?.name ?? '')
  const [spec, setSpec] = useState<ScheduleSpec>(initial?.spec ?? { frequency: 'daily', time: '07:00' })
  const [instructions, setInstructions] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  // Esc (claimed: Settings stays open), the × and a press outside cancel;
  // held while saving.
  const cancel = useDialogCancel(onCancel, busy)

  const update = (patch: Partial<ScheduleSpec>): void =>
    setSpec((s) => ({ ...s, ...patch }))

  const toggleDay = (d: string): void => {
    const curr = spec.days ?? []
    update({ days: curr.includes(d) ? curr.filter((x) => x !== d) : [...curr, d] })
  }
  const toggleMonth = (m: string): void => {
    const curr = spec.months ?? []
    update({ months: curr.includes(m) ? curr.filter((x) => x !== m) : [...curr, m] })
  }

  // Firing window (non-hourly; hourly always shows its own start/end
  // pair). Default OFF — no keys in the spec means fire any hour.
  const windowOn = spec.start != null || spec.end != null
  const toggleWindow = (): void => {
    if (windowOn) {
      setSpec((s) => {
        const { start: _s, end: _e, ...rest } = s
        return rest as ScheduleSpec
      })
    } else {
      update({ start: '09:00', end: '17:00' })
    }
  }

  const nameValid = /^[a-z][a-z0-9-]*[a-z0-9]$/.test(name) && !['default', 'legacy'].includes(name)
  const formError = scheduleFormError(spec, instructions, isEdit)

  const handleSave = async (): Promise<void> => {
    if (!nameValid && !isEdit) {
      setError('Name must be lowercase letters, digits, and hyphens (not starting/ending with hyphen, not "default" or "legacy")')
      return
    }
    if (formError) {
      setError(formError)
      return
    }
    setBusy(true)
    setError(null)
    try {
      await onSave(name, spec, instructions)
    } catch (e) {
      setError(String(e))
      setBusy(false)
    }
  }

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/50 no-drag" role="dialog" aria-modal="true" aria-label={isEdit ? 'Edit schedule' : 'Add heartbeat'}>
      <div {...floatMaterial('dialog')} {...cancel} className="relative w-[520px] bg-[var(--color-bg-surface)] border border-[var(--color-border)] p-5 shadow-2xl">
        <DialogCloseButton placement="corner" onClick={onCancel} disabled={busy} heldReason="Can’t close while the schedule saves" />
        <div className="type-heading pr-6 text-[var(--color-text-primary)] mb-4">
          {isEdit ? `Edit schedule: ${initial?.name}` : 'Add heartbeat'}
        </div>

        {!isEdit && (
          <div className="mb-3">
            <label className="block type-section uppercase tracking-wider text-[var(--color-text-muted)] mb-1">
              Name
            </label>
            <input
              type="text"
              value={name}
              onChange={(e) => setName(e.target.value.toLowerCase())}
              placeholder="daily-brief"
              aria-label="Heartbeat name"
              {...NO_AUTO_TEXT}
              className="w-full px-2 py-1.5 type-control bg-[var(--color-bg-elevated)] border border-[var(--color-border)] text-[var(--color-text-primary)] focus:outline-none focus:border-[var(--color-accent)]"
            />
            <div className="type-hint text-[var(--color-text-muted)] mt-1">
              Lowercase, hyphens, digits. Becomes the folder name under <code>heartbeats/</code>.
            </div>
          </div>
        )}

        <div className="mb-3">
          <label className="block type-section uppercase tracking-wider text-[var(--color-text-muted)] mb-1">
            Frequency
          </label>
          <SettingDropdown
            value={spec.frequency}
            options={[
              { value: 'daily', label: 'Daily' },
              { value: 'weekly', label: 'Weekly' },
              { value: 'monthly', label: 'Monthly' },
              { value: 'yearly', label: 'Yearly' },
              { value: 'hourly', label: 'Hourly' },
            ]}
            onChange={(v) => update({ frequency: v as ScheduleSpec['frequency'] })}
          />
        </div>

        {(spec.frequency === 'daily' || spec.frequency === 'weekly' || spec.frequency === 'monthly' || spec.frequency === 'yearly') && (
          <div className="mb-3">
            <label className="block type-section uppercase tracking-wider text-[var(--color-text-muted)] mb-1">Time</label>
            <input
              type="time"
              value={spec.time ?? '07:00'}
              onChange={(e) => update({ time: e.target.value })}
              className="px-2 py-1.5 type-control bg-[var(--color-bg-elevated)] border border-[var(--color-border)] text-[var(--color-text-primary)]"
            />
          </div>
        )}

        {spec.frequency === 'weekly' && (
          <div className="mb-3">
            <label className="block type-section uppercase tracking-wider text-[var(--color-text-muted)] mb-1">Days of week</label>
            <div className="flex gap-1 flex-wrap">
              {WEEK_DAYS.map((d) => {
                const on = (spec.days ?? []).includes(d)
                return (
                  <button
                    key={d}
                    onClick={() => toggleDay(d)}
                    data-accent-picked=""
                    className={`px-2 py-1 type-control cursor-pointer no-drag ${
                      on
                        ? 'bg-[var(--color-accent-fill)] text-[var(--color-on-accent)]'
                        : 'bg-[var(--color-bg-elevated)] text-[var(--color-text-secondary)] border border-[var(--color-border)]'
                    }`}
                  >
                    {d}
                  </button>
                )
              })}
            </div>
          </div>
        )}

        {(spec.frequency === 'monthly' || spec.frequency === 'yearly') && (
          <div className="mb-3">
            <label className="block type-section uppercase tracking-wider text-[var(--color-text-muted)] mb-1">
              Day(s) of month (comma-separated 1–31)
            </label>
            <input
              type="text"
              value={(spec.days_of_month ?? []).join(',')}
              onChange={(e) =>
                update({
                  days_of_month: e.target.value
                    .split(',')
                    .map((s) => parseInt(s.trim(), 10))
                    .filter((n) => n >= 1 && n <= 31),
                })
              }
              placeholder="1, 15"
              className="w-full px-2 py-1.5 type-control bg-[var(--color-bg-elevated)] border border-[var(--color-border)] text-[var(--color-text-primary)]"
            />
          </div>
        )}

        {spec.frequency === 'yearly' && (
          <div className="mb-3">
            <label className="block type-section uppercase tracking-wider text-[var(--color-text-muted)] mb-1">Months</label>
            <div className="flex gap-1 flex-wrap">
              {MONTHS.map((m) => {
                const on = (spec.months ?? []).includes(m)
                return (
                  <button
                    key={m}
                    onClick={() => toggleMonth(m)}
                    data-accent-picked=""
                    className={`px-2 py-1 type-control cursor-pointer no-drag ${
                      on
                        ? 'bg-[var(--color-accent-fill)] text-[var(--color-on-accent)]'
                        : 'bg-[var(--color-bg-elevated)] text-[var(--color-text-secondary)] border border-[var(--color-border)]'
                    }`}
                  >
                    {m}
                  </button>
                )
              })}
            </div>
          </div>
        )}

        {spec.frequency === 'hourly' && (
          <>
            <div className="mb-3 flex gap-3">
              <div>
                <label className="block type-section uppercase tracking-wider text-[var(--color-text-muted)] mb-1">
                  Every (minutes)
                </label>
                <input
                  type="number"
                  min={1}
                  step={1}
                  value={
                    spec.every_seconds === undefined
                      ? 60
                      : Number.isFinite(spec.every_seconds)
                        ? Math.round(spec.every_seconds / 60)
                        : ''
                  }
                  onChange={(e) => {
                    // Keep what was typed (even blank) so the form can
                    // refuse it, instead of silently clamping.
                    const mins = e.target.value === '' ? NaN : Number(e.target.value)
                    update({ every_seconds: mins * 60 })
                  }}
                  className="w-24 px-2 py-1.5 type-row bg-[var(--color-bg-elevated)] border border-[var(--color-border)] text-[var(--color-text-primary)]"
                />
              </div>
              <div>
                <label className="block type-section uppercase tracking-wider text-[var(--color-text-muted)] mb-1">Start</label>
                <input
                  type="time"
                  value={spec.start ?? '09:00'}
                  onChange={(e) => update({ start: e.target.value })}
                  className="px-2 py-1.5 type-control bg-[var(--color-bg-elevated)] border border-[var(--color-border)] text-[var(--color-text-primary)]"
                />
              </div>
              <div>
                <label className="block type-section uppercase tracking-wider text-[var(--color-text-muted)] mb-1">End</label>
                <input
                  type="time"
                  value={spec.end ?? '17:00'}
                  onChange={(e) => update({ end: e.target.value })}
                  className="px-2 py-1.5 type-control bg-[var(--color-bg-elevated)] border border-[var(--color-border)] text-[var(--color-text-primary)]"
                />
              </div>
            </div>
          </>
        )}

        {spec.frequency !== 'hourly' && (
          <div className="mb-3">
            <button
              onClick={toggleWindow}
              className="flex items-center gap-1.5 type-hint text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] transition-colors no-drag cursor-pointer"
            >
              <span
                role="checkbox"
                aria-checked={windowOn}
                className={`w-3 h-3 border flex items-center justify-center flex-shrink-0 ${
                  windowOn
                    ? 'bg-[var(--color-accent)] border-[var(--color-accent)]'
                    : 'border-[var(--color-border)]'
                }`}
              >
                {windowOn && (
                  <svg className="w-2 h-2 text-[var(--color-on-accent)]" viewBox="0 0 8 8" fill="none" stroke="currentColor" strokeWidth="2">
                    <path d="M1.5 4l1.5 1.5L6.5 2" strokeLinecap="round" strokeLinejoin="round" />
                  </svg>
                )}
              </span>
              Only fire within a time window
            </button>
            {windowOn && (
              <div className="mt-2 flex gap-3 items-end">
                <div>
                  <label className="block type-section uppercase tracking-wider text-[var(--color-text-muted)] mb-1">Window start</label>
                  <input
                    type="time"
                    value={spec.start ?? '09:00'}
                    onChange={(e) => update({ start: e.target.value })}
                    className="px-2 py-1.5 type-control bg-[var(--color-bg-elevated)] border border-[var(--color-border)] text-[var(--color-text-primary)]"
                  />
                </div>
                <div>
                  <label className="block type-section uppercase tracking-wider text-[var(--color-text-muted)] mb-1">Window end</label>
                  <input
                    type="time"
                    value={spec.end ?? '17:00'}
                    onChange={(e) => update({ end: e.target.value })}
                    className="px-2 py-1.5 type-control bg-[var(--color-bg-elevated)] border border-[var(--color-border)] text-[var(--color-text-primary)]"
                  />
                </div>
              </div>
            )}
            <div className="type-hint text-[var(--color-text-muted)] mt-1">
              Fires — including catch-ups for missed occurrences — happen only inside this
              window; a fire that comes due outside it waits for the window to open.
            </div>
          </div>
        )}

        {!isEdit && (
          <div className="mb-3">
            <label
              htmlFor="heartbeat-add-instructions"
              className="block type-section uppercase tracking-wider text-[var(--color-text-muted)] mb-1"
            >
              Instructions
            </label>
            <textarea
              id="heartbeat-add-instructions"
              value={instructions}
              onChange={(e) => setInstructions(e.target.value)}
              rows={5}
              placeholder="Check the inbox and summarise anything new."
              className="w-full px-2 py-1.5 type-control rounded-[var(--radius-field-multiline)] bg-[var(--color-bg-elevated)] border border-[var(--color-border)] text-[var(--color-text-primary)] focus:outline-none focus:border-[var(--color-accent)] resize-y"
            />
            <div className="type-hint text-[var(--color-text-muted)] mt-1">
              Required. What the agent does each time this fires. Saved as the heartbeat's <code>WAKEUP.md</code>.
            </div>
          </div>
        )}

        {error && <div className="type-hint text-[var(--color-status-error-soft)] mb-3">{error}</div>}

        <div className="flex justify-end gap-2">
          <button
            data-dialog-action="cancel"
            onClick={onCancel}
            disabled={busy}
            className="px-3 py-1.5 type-control bg-[var(--color-bg-elevated)] border border-[var(--color-border)] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] cursor-pointer no-drag disabled:opacity-50"
          >
            Cancel
          </button>
          <button
            onClick={handleSave}
            disabled={busy || (!isEdit && !nameValid) || formError !== null}
            className="px-3 py-1.5 type-control bg-[var(--color-accent-fill)] text-[var(--color-on-accent)] cursor-pointer no-drag disabled:opacity-50"
          >
            {busy ? 'Saving…' : isEdit ? 'Update' : 'Add'}
          </button>
        </div>
      </div>
    </div>
  )
}

// ── Wakeup editor overlay (single-file AIFileEditor + AI context) ────

interface WakeupEditorProps {
  projectPath: string
  agentName: string
  heartbeat: HeartbeatRow
  otherHeartbeats: HeartbeatRow[]
  onClose: () => void
}

export function WakeupEditor({ projectPath, agentName, heartbeat, otherHeartbeats, onClose }: WakeupEditorProps): React.JSX.Element | null {
  const wakeupAbs = `${projectPath}/${heartbeat.wakeupPath}`
  const wakeupDir = wakeupAbs.slice(0, wakeupAbs.lastIndexOf('/'))

  // Default agent resolved through the one seam (id-first, legacy-token
  // tolerant, first-enabled fallback), scoped to this project.
  const agentCommand = useResolvedAgentCommand(undefined, { projectPath, scope: 'global' })

  // AI context: persona (AGENT.md) full + summaries of OTHER heartbeats
  // so the AI can catch conflicts/duplication without ballooning prompt size.
  const [agentMd, setAgentMd] = useState<string>('')
  useEffect(() => {
    daemonCliGet<{ content: string }>(primaryScope(), 'fs/read-file', {
      path: `${projectPath}/.k2/agent/ROLE.md`,
    })
      .then((r) => setAgentMd(r.content))
      .catch(() => setAgentMd(''))
  }, [projectPath, agentName])

  const otherSummaries = useMemo(() => {
    return otherHeartbeats
      .map((h) => {
        const sched = `${h.scheduleText ?? h.frequency} ${scheduleZoneLabel(h)}`
        return `- \`${h.name}\` (${sched}) — wakeup at \`${h.wakeupPath}\``
      })
      .join('\n')
  }, [otherHeartbeats])

  const systemPrompt = useMemo(() => {
    const parts: string[] = [
      `You're editing the WAKEUP.md for the \`${heartbeat.name}\` heartbeat of agent \`${agentName}\`.`,
      ``,
      `This file is the operational directive that fires when this specific heartbeat wakes. Other heartbeats for this agent have their own WAKEUP.md files in sibling folders — keep this one focused on its own schedule's workflow.`,
      ``,
      `## Agent persona (${agentName}/AGENT.md)`,
      ``,
      agentMd || '(AGENT.md not available)',
      ``,
    ]
    if (otherSummaries) {
      parts.push('## Other heartbeats on this agent', '', otherSummaries, '')
      parts.push(
        'If you need details on another heartbeat, `cat` its WAKEUP.md directly. Avoid duplicating instructions across heartbeats.',
        '',
      )
    }
    parts.push(
      `## File to edit`,
      ``,
      `Path: \`${wakeupAbs}\``,
      ``,
      `Start by reading the current contents with Read, then ask the user what they want this heartbeat to do when it fires.`,
    )
    return parts.join('\n')
  }, [agentName, agentMd, heartbeat.name, otherSummaries, wakeupAbs])

  const terminalArgs = useMemo(() => {
    if (!agentCommand) return undefined
    return buildEditorAgentArgs({
      command: agentCommand.command,
      baseArgs: agentCommand.args,
      systemBrief: systemPrompt,
      userMessage: `Read ${wakeupAbs} and ask me what I want this heartbeat to do.`,
    })
  }, [agentCommand, systemPrompt, wakeupAbs])

  // Bridge between FileViewerPane (which owns the editor's dirty
  // buffer) and AIFileEditor (which renders the Save/Discard
  // buttons). The ref lets the parent imperatively call save/discard;
  // the dirty boolean flows up via a callback so the buttons can
  // disable themselves when there's nothing to do.
  const fileViewerRef = useRef<FileViewerHandle | null>(null)
  const [isDirty, setIsDirty] = useState(false)

  const handleSave = useCallback(async () => {
    await fileViewerRef.current?.save()
  }, [])
  const handleDiscard = useCallback(() => {
    fileViewerRef.current?.discard()
  }, [])

  if (!agentCommand) return null

  // No outer positioning wrapper — the caller (ProjectDetail) renders
  // us inside an `absolute inset-0` takeover at the Settings content
  // level, matching the pattern used by ClaudeMdEditor and
  // ProjectContextEditor. A previous version used `fixed inset-0 z-50`
  // here, which collided with the workspaces sidebar's stacking
  // context (the sidebar painted on top of the wakeup editor). The
  // takeover pattern keeps the workspaces sidebar visible alongside
  // the editor — same UX as the "Manage Knowledge" button.
  return (
    <AIFileEditor
      filePath={wakeupAbs}
      watchDir={wakeupDir}
      cwd={projectPath}
      command={agentCommand.command}
      args={terminalArgs}
      title={`Heartbeat: ${heartbeat.name}`}
      warningText={`This AI session has full system access in ${projectPath}.`}
      onClose={onClose}
      onFileChange={() => { /* preview rendered inline below */ }}
      isDirty={isDirty}
      onSaveRequested={handleSave}
      onDiscardRequested={handleDiscard}
      preview={
        <WakeupPreview
          path={wakeupAbs}
          heartbeatName={heartbeat.name}
          commandRef={fileViewerRef}
          onDirtyChange={setIsDirty}
        />
      }
    />
  )
}

/**
 * Right-side preview pane for the heartbeat's WAKEUP.md inside the
 * AIFileEditor takeover. Reuses the project's standard markdown
 * file viewer (FileViewerPane) so users get the same Preview/Edit
 * toggle, syntax highlighting, scroll persistence, search, and
 * autosave they get when opening a .md file as a regular tab.
 *
 * The synthetic paneId/tabId scope FileViewerPane's scroll-position
 * persistence to this specific heartbeat — switching between
 * heartbeats keeps each one's scroll separate without colliding
 * with real workspace tabs.
 */
function WakeupPreview({
  path,
  heartbeatName,
  commandRef,
  onDirtyChange,
}: {
  path: string
  heartbeatName: string
  commandRef?: React.RefObject<FileViewerHandle | null>
  onDirtyChange?: (dirty: boolean) => void
}): React.JSX.Element {
  const scopeId = `heartbeat-wakeup:${heartbeatName}:${path}`
  return (
    <div className="h-full overflow-hidden">
      <PrimaryRoom>
        <FileViewerPane
          filePath={path}
          paneId={scopeId}
          tabId={scopeId}
          commandRef={commandRef}
          onDirtyChange={onDirtyChange}
        />
      </PrimaryRoom>
    </div>
  )
}

// ── History panel (per-workspace fire audit) ─────────────────────────

function decisionColor(decision: string): string {
  if (decision === 'fired') return 'text-[var(--color-status-ok-soft)]'
  // Catch-up fires are still successes — amber so a recovered miss is
  // visible at a glance without reading the reason.
  if (decision === 'fired_catchup') return 'text-[var(--color-status-warn-text)]'
  if (
    decision === 'error' ||
    decision === 'wakeup_file_missing' ||
    decision === 'schedule_invalid' ||
    decision === 'auto_disabled' ||
    decision === 'auto_disabled_failing' ||
    decision === 'tick_gap'
  )
    return 'text-[var(--color-status-error-soft)]'
  if (decision.startsWith('skipped_')) return 'text-[var(--color-text-muted)]'
  if (decision === 'no_work') return 'text-[var(--color-text-muted)]'
  return 'text-[var(--color-text-secondary)]'
}

function shortDecision(decision: string): string {
  if (decision.startsWith('skipped_')) return 'skipped'
  return decision
}

function fmtTime(iso: string): string {
  try {
    const d = new Date(iso)
    const h12 = d.getHours() % 12 || 12
    const ap = d.getHours() >= 12 ? 'PM' : 'AM'
    const mm = String(d.getMinutes()).padStart(2, '0')
    return `${h12}:${mm} ${ap}`
  } catch {
    return iso.slice(11, 16)
  }
}

function fmtDateHeader(iso: string): string {
  try {
    const d = new Date(iso)
    const today = new Date()
    const yest = new Date()
    yest.setDate(yest.getDate() - 1)
    const sameDay = (a: Date, b: Date): boolean =>
      a.getFullYear() === b.getFullYear() && a.getMonth() === b.getMonth() && a.getDate() === b.getDate()
    if (sameDay(d, today)) return 'Today'
    if (sameDay(d, yest)) return 'Yesterday'
    return d.toLocaleDateString(undefined, { weekday: 'short', month: 'short', day: 'numeric' })
  } catch {
    return iso.slice(0, 10)
  }
}

interface HistoryPanelProps {
  projectPath: string
  /** Emits true while the workspace has zero recorded fires. Used by the
   *  parent to collapse the right column when agentMode is 'off' AND no
   *  historical audit rows exist. */
  onEmptyChange?: (empty: boolean) => void
  /** When true, fill parent height and scroll the list independently
   *  (Heartbeats tab two-column layout). */
  fillHeight?: boolean
}

export function HistoryPanel({
  projectPath,
  onEmptyChange,
  fillHeight = false,
}: HistoryPanelProps): React.JSX.Element {
  const tip = useTip()
  const [fires, setFires] = useState<HeartbeatFire[]>([])
  const [loading, setLoading] = useState(true)

  const refresh = useCallback(async () => {
    try {
      // 0.40.48 host-aware fix: same story as the roster — the fires audit
      // log must come from the ACTIVE host, not this Mac's in-process
      // k2_core. Same route the k2 CLI uses.
      const list = asArray<HeartbeatFire>(
        await daemonCliGet<unknown>(primaryScope(), 'heartbeat/fires-list', {
          project: projectPath,
          limit: 50,
        }),
      )
      setFires(list)
      onEmptyChange?.(list.length === 0)
    } catch (e) {
      console.error('[heartbeats-history] list failed', e)
    } finally {
      setLoading(false)
    }
  }, [projectPath, onEmptyChange])

  useEffect(() => {
    refresh()
    const t = setInterval(refresh, 15000)
    return () => clearInterval(t)
  }, [refresh])

  // Group by date header (Today / Yesterday / Mon Apr 14)
  const groups = useMemo(() => {
    const map = new Map<string, HeartbeatFire[]>()
    for (const f of fires) {
      const key = fmtDateHeader(f.firedAt)
      const arr = map.get(key) ?? []
      arr.push(f)
      map.set(key, arr)
    }
    return Array.from(map.entries())
  }, [fires])

  return (
    <div className={fillHeight ? 'flex flex-col h-full min-h-0' : undefined}>
      <div className={`flex items-center justify-between mb-2 ${fillHeight ? 'flex-shrink-0' : ''}`}>
        <div>
          <h3 className="type-heading text-[var(--color-text-primary)]">Run history</h3>
          <p className="type-hint text-[var(--color-text-muted)] mt-0.5">
            Last 50 heartbeat fires. Refreshes every 15s.
          </p>
        </div>
        <button
          onClick={refresh}
          aria-label="Refresh history"
          title={tip('Refresh history')}
          className="w-6 h-6 flex items-center justify-center text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] cursor-pointer no-drag"
        >
          <svg width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
            <polyline points="23 4 23 10 17 10" />
            <path d="M20.49 15a9 9 0 1 1-2.12-9.36L23 10" />
          </svg>
        </button>
      </div>

      <div
        className={
          fillHeight
            ? 'flex-1 min-h-0 overflow-y-auto border border-[var(--color-border)] [scrollbar-gutter:stable]'
            : 'border border-[var(--color-border)] max-h-[420px] overflow-y-auto'
        }
      >
        {loading ? (
          <div className="px-3 py-2 type-hint text-[var(--color-text-muted)]">Loading…</div>
        ) : fires.length === 0 ? (
          <div className="px-3 py-2 type-hint text-[var(--color-text-muted)]">No fires recorded yet.</div>
        ) : (
          groups.map(([label, entries]) => (
            <div key={label}>
              <div className="px-3 py-1 bg-[var(--color-bg-elevated)] type-section uppercase tracking-wider text-[var(--color-text-muted)] border-b border-[var(--color-border)] sticky top-0">
                {label}
              </div>
              {entries.map((f) => {
                const inbox = f.inboxCount != null ? `${f.inboxCount}${f.inboxPriority ? ` ${f.inboxPriority}` : ''}` : null
                return (
                  <div
                    key={f.id}
                    className="px-3 py-1.5 border-b border-[var(--color-border)] last:border-b-0 type-hint"
                    title={tip(f.reason ?? '')}
                  >
                    <div className="flex items-center gap-2">
                      <span className="text-[var(--color-text-muted)] font-mono tabular-nums">{fmtTime(f.firedAt)}</span>
                      {/* Show agent and schedule_name when both are present —
                          scheduleName tells you WHICH heartbeat fired
                          (daily-brief vs end-of-day) on that agent. For
                          legacy fires without a schedule we fall back to
                          the agent alone, and for workspace-level decisions
                          neither is set. */}
                      <span className="font-mono truncate">
                        {f.agentName && f.scheduleName ? (
                          <>
                            <span className="text-[var(--color-text-primary)]">{f.agentName}</span>
                            <span className="text-[var(--color-text-muted)]"> / </span>
                            <span className="text-[var(--color-text-primary)]">{f.scheduleName}</span>
                          </>
                        ) : (
                          <span className="text-[var(--color-text-primary)]">
                            {f.scheduleName ?? f.agentName ?? '(workspace)'}
                          </span>
                        )}
                      </span>
                      <span className={`ml-auto ${decisionColor(f.decision)}`}>{shortDecision(f.decision)}</span>
                    </div>
                    {f.decision === 'changed' ? (
                      <div className="type-hint text-[var(--color-text-muted)] truncate">
                        {heartbeatHistoryActorLine(f)}
                      </div>
                    ) : (
                      <>
                        {f.reason && (
                          <div className="type-hint text-[var(--color-text-muted)] truncate">{f.reason}</div>
                        )}
                        {heartbeatHistoryActorLine(f) && (
                          <div className="type-hint text-[var(--color-text-muted)] truncate">
                            {heartbeatHistoryActorLine(f)}
                          </div>
                        )}
                      </>
                    )}
                    {(inbox || f.durationMs != null) && (
                      <div className="type-hint text-[var(--color-text-muted)] flex gap-2">
                        {inbox && <span>inbox: {inbox}</span>}
                        {f.durationMs != null && <span>{f.durationMs}ms</span>}
                      </div>
                    )}
                  </div>
                )
              })}
            </div>
          ))
        )}
      </div>
    </div>
  )
}

// ── Reusable panel ───────────────────────────────────────────────────
// Rendered inline per-workspace inside ProjectsSection. The wrapper
// HeartbeatsSection (below) is kept as a thin shim for the Settings
// router in case we ever want a top-level view again.

interface HeartbeatsPanelProps {
  projectPath: string
  agentName: string | null
  /** Workspace agent mode (manager / agent / custom / coordinator / pod). Used
      to derive a friendly display label for the header — e.g. "Workspace
      Manager" instead of the raw dir name (`pod-leader` or whatever the
      manager's agent folder is named). Pre-0.39.0f Phase 2.1 this also had
      to hide the `__lead__` routing sentinel; the sentinel is now gone, so
      the only reason left is the "Workspace Manager" friendliness. Optional
      for backwards compatibility. */
  agentMode?: string | null
  /** Open the WakeupEditor for a heartbeat row. The Settings page lifts
   *  this state to ProjectDetail so the editor can render inside the
   *  same `absolute inset-0` takeover that ClaudeMdEditor and the
   *  agent-persona editor use — keeping the workspaces sidebar visible
   *  alongside the editor instead of letting a fixed overlay collide
   *  with the sidebar's stacking context. */
  onConfigureWakeup?: (row: HeartbeatRow) => void
}

function agentModeLabel(mode: string | null | undefined, fallbackName: string | null): string {
  switch (mode) {
    case 'manager':
    case 'coordinator':
    case 'pod':
      return 'Workspace Manager'
    case 'agent':
      return `${PRODUCT_NAME} Agent`
    case 'custom':
      // Custom agents have a meaningful display name — show it.
      return fallbackName ?? 'Custom Agent'
    default:
      return fallbackName ?? '(no agent)'
  }
}

export function HeartbeatsPanel({
  projectPath,
  agentName: agentNameProp,
  agentMode,
  onConfigureWakeup,
}: HeartbeatsPanelProps): React.JSX.Element {
  const tip = useTip()
  // Shape compat: the old section component took no props and resolved
  // project from the active-project store. The panel version takes
  // explicit props so it can be embedded anywhere and still work.
  const project = useMemo(() => ({ path: projectPath } as { path: string }), [projectPath])

  const [rows, setRows] = useState<HeartbeatRow[]>([])
  const agentName = agentNameProp
  const [showAdd, setShowAdd] = useState(false)
  const [editing, setEditing] = useState<HeartbeatRow | null>(null)
  // Inline rename: id of the row currently being edited and the draft value.
  const [renamingId, setRenamingId] = useState<string | null>(null)
  const [renameDraft, setRenameDraft] = useState('')
  const [renameError, setRenameError] = useState<string | null>(null)
  const [launchingName, setLaunchingName] = useState<string | null>(null)
  const toast = useToastStore.getState()

  const refresh = useCallback(async () => {
    try {
      // 0.40.48 host-aware fix: the Tauri command reads THIS Mac's k2_core
      // in-process, so connected to a remote host the page audited the
      // wrong machine's heartbeats. Load from the ACTIVE host's route
      // instead — the same one this section's mutations (add/edit/archive/
      // enable/rename) already use.
      // asArray: an object body (error envelope, odd server) would crash
      // the `[...rows]` sort in render.
      const list = asArray<HeartbeatRow>(
        await daemonCliGet<unknown>(primaryScope(), 'heartbeat/list', {
          project: project.path,
        }),
      )
      setRows(list)
    } catch (e) {
      console.error('[heartbeats] list failed', e)
    }
  }, [project.path])

  // Initial load + live updates. `heartbeat_roster_changed` follows CRUD
  // from any source. `heartbeat_state_changed` follows a scheduled fire
  // (the event has no session id — refetch `heartbeat/list`; do not patch
  // the row from `live`). The socket is already scoped to this project
  // path. Against an older daemon without the broadcast we keep
  // load-on-mount only (this panel's own mutations already call refresh()).
  useEffect(() => {
    void refresh()
    if (!serverSupports('daemon-broadcasts')) return
    return subscribeToWorkspaceTabEvents(primaryScope(), project.path, {
      onHeartbeatRosterChanged: () => void refresh(),
      onHeartbeatStateChanged: () => void refresh(),
    })
  }, [refresh, project.path])

  // Heartbeat S4: the window's server sends `nextFireAt` / `waitReason`
  // (Settings stays window-server only). One-shot refetch when a row's
  // fire time + 120 s passes (HB29).
  const nextFire = primaryScope().serverSupports('heartbeat-next-fire')
  useHeartbeatDueRefetch(rows, () => void refresh(), nextFire)

  const handleAdd = async (name: string, spec: ScheduleSpec, instructions: string): Promise<void> => {
    if (!project) return
    // D6: Add requires instructions; the editor already refuses blank.
    // The daemon writes them as the WAKEUP.md body (HB32).
    await daemonCliPostQuery(primaryScope(), 'heartbeat/add', {
      project: project.path,
      name,
      frequency: spec.frequency,
      spec: JSON.stringify(spec),
      instructions,
    })
    toast.addToast(`Added heartbeat "${name}"`, 'success', 3000)
    setShowAdd(false)
    await refresh()
  }

  const handleEdit = async (name: string, spec: ScheduleSpec): Promise<void> => {
    if (!project) return
    await daemonCliPostQuery(primaryScope(), 'heartbeat/edit', {
      project: project.path,
      name,
      frequency: spec.frequency,
      spec: JSON.stringify(spec),
    })
    toast.addToast(`Updated heartbeat "${name}"`, 'success', 3000)
    setEditing(null)
    await refresh()
  }

  const handleArchive = async (name: string): Promise<void> => {
    if (!project) return
    if (!confirm(
      `Archive heartbeat "${name}"?\n\n` +
      `It will stop firing on its schedule and disappear from this list.\n` +
      `The chat history stays available in the sidebar's Archived section.`
    )) return
    await daemonCliPostQuery(primaryScope(), 'heartbeat/archive', { project: project.path, name })
    toast.addToast(`Archived heartbeat "${name}"`, 'info', 3000)
    await refresh()
    // Archiving changes the workspace's heartbeat aggregate (archived
    // heartbeats don't count), so refresh the projects store → Active-bar
    // EKG badge updates live without an app relaunch.
    void emit('sync:projects').catch(() => {})
  }

  const handleToggle = async (row: HeartbeatRow): Promise<void> => {
    if (!project) return
    await daemonCliPostQuery(primaryScope(), 'heartbeat/enable', {
      project: project.path,
      name: row.name,
      enabled: !row.enabled,
    })
    await refresh()
    // Enabling/disabling flips the workspace's `heartbeat_enabled` aggregate.
    // Emit sync:projects so the projects store refetches and the Active-bar
    // EKG badge reflects the change immediately (no relaunch needed).
    void emit('sync:projects').catch(() => {})
  }

  const handleLaunch = async (row: HeartbeatRow): Promise<void> => {
    if (!project || launchingName) return
    setLaunchingName(row.name)
    try {
      // Settings is about the window's server: its primary room.
      await launchHeartbeat(primaryRoom(), project.path, row.name)
      await refresh()
    } finally {
      setLaunchingName(null)
    }
  }

  // Delivery drop-down (replaces the 0.37.8 pinned-chat checkbox) —
  // persist where this heartbeat's wakeup goes. Optimistic: the row's
  // local state flips immediately and reverts on daemon rejection.
  const handleSetDelivery = async (row: HeartbeatRow, next: HeartbeatDeliveryTarget): Promise<void> => {
    if (!project) return
    setRows((rs) => rs.map((r) => (r.id === row.id ? applyDeliveryTarget(r, next) : r)))
    try {
      await setHeartbeatSession(project.path, row.name, next)
    } catch (e) {
      setRows((rs) => rs.map((r) => (r.id === row.id ? row : r)))
      toast.addToast(
        `Failed to change wakeup delivery: ${e instanceof Error ? e.message : String(e)}`,
        'error',
        4000,
      )
    }
  }

  const startRename = (row: HeartbeatRow): void => {
    setRenamingId(row.id)
    setRenameDraft(row.name)
    setRenameError(null)
  }

  const cancelRename = (): void => {
    setRenamingId(null)
    setRenameDraft('')
    setRenameError(null)
  }

  const commitRename = async (row: HeartbeatRow): Promise<void> => {
    const newName = renameDraft.trim().toLowerCase()
    if (!newName || newName === row.name) {
      cancelRename()
      return
    }
    if (!/^[a-z][a-z0-9-]*[a-z0-9]$/.test(newName) || ['default', 'legacy'].includes(newName)) {
      setRenameError('Lowercase letters, digits, and hyphens only. Not "default" or "legacy".')
      return
    }
    try {
      await daemonCliPostQuery(primaryScope(), 'heartbeat/rename', {
        project: project.path,
        from: row.name,
        to: newName,
      })
      toast.addToast(`Renamed "${row.name}" → "${newName}"`, 'success', 3000)
      cancelRename()
      await refresh()
    } catch (e) {
      setRenameError(String(e))
    }
  }

  return (
    <div data-settings-id="heartbeats">
      <div className="flex items-center justify-between mb-2">
        <div>
          <h3 className="type-heading text-[var(--color-text-primary)]">Heartbeats</h3>
          <p className="type-hint text-[var(--color-text-muted)] mt-0.5">
            Scheduled wakeups for <span className="text-[var(--color-text-secondary)]">{agentModeLabel(agentMode, agentName)}</span>. Each fires on its own cadence with its own <span className="font-mono">WAKEUP.md</span>.
          </p>
        </div>
        <button
          onClick={() => setShowAdd(true)}
          aria-label="Add heartbeat"
          title={tip('Add heartbeat')}
          className="w-6 h-6 flex items-center justify-center type-control leading-none bg-[var(--color-accent-fill)] text-[var(--color-on-accent)] cursor-pointer no-drag"
        >
          +
        </button>
      </div>

      {rows.length === 0 ? (
        <div className="p-3 border border-dashed border-[var(--color-border)] type-hint text-[var(--color-text-muted)]">
          No heartbeats yet. Click <strong>+ Add heartbeat</strong>.
        </div>
      ) : (
        <div className="border border-[var(--color-border)]">
          <div className="grid grid-cols-[1.2fr_2fr_auto_auto] gap-3 px-3 py-1.5 bg-[var(--color-bg-elevated)] type-section uppercase tracking-wider text-[var(--color-text-muted)] border-b border-[var(--color-border)]">
            <div>Heartbeat Name</div>
            <div>Schedule (click to edit)</div>
            <div className="text-right pr-[28px]">Wakeup</div>
            <div></div>
          </div>
          {/* Disabled rows pinned to the bottom — they don't fire,
              so the user's eye should land on the active ones first.
              Stable sort preserves the existing alphabetical order
              within each group. */}
          {[...rows]
            .sort((a, b) => Number(b.enabled) - Number(a.enabled))
            .map((r) => {
            const isRenaming = renamingId === r.id
            const when = whenOf(r)
            return (
              <div
                key={r.id}
                className="px-3 py-2 border-b border-[var(--color-border)] last:border-b-0 type-row"
              >
                <div className="grid grid-cols-[1.2fr_2fr_auto_auto] gap-3 items-center">
                {/* Col 1 — name (click-to-edit) + last-fired hint */}
                <div className="flex flex-col min-w-0">
                  {isRenaming ? (
                    <input
                      autoFocus
                      type="text"
                      value={renameDraft}
                      onChange={(e) => setRenameDraft(e.target.value.toLowerCase())}
                      onBlur={() => { void commitRename(r) }}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter') { e.preventDefault(); void commitRename(r) }
                        else if (e.key === 'Escape') { e.preventDefault(); cancelRename() }
                      }}
                      className="font-mono type-control px-1 py-0.5 bg-[var(--color-bg-elevated)] border border-[var(--color-accent)] text-[var(--color-text-primary)] focus:outline-none"
                    />
                  ) : (
                    <span
                      onClick={() => startRename(r)}
                      title={tip('Click to rename')}
                      className={`font-mono truncate cursor-text no-drag hover:text-[var(--color-accent)] ${r.enabled ? 'text-[var(--color-text-primary)]' : 'text-[var(--color-text-muted)] line-through'}`}
                    >
                      {r.name}
                    </span>
                  )}
                  {isRenaming && renameError ? (
                    <span className="type-hint text-[var(--color-status-error-soft)] truncate">{renameError}</span>
                  ) : (
                    <span className="type-hint text-[var(--color-text-muted)] truncate">
                      Last fired: {describeLastFired(r.lastFired)}
                    </span>
                  )}
                  {/* Reliability overhaul: surface system-flagged error
                      states (auto-disabled after failures / missing
                      WAKEUP.md / unparseable schedule) instead of a
                      silently-flipped toggle. Re-enabling clears the
                      failure state. */}
                  {/* Heartbeat S4 (HB27/HB31): next fire or the daemon's
                      wait / disabled reason, through the one formatter
                      the drawer uses. */}
                  {/* A wake-when row's own line (under its schedule) speaks
                      for it while it's on. */}
                  {!(when && (r.enabled || isMissing(when))) && (
                    <HeartbeatStatusLine
                      row={r}
                      nextFire={nextFire}
                      nextPrefix="Next: "
                      className="type-hint truncate"
                    />
                  )}
                  {/* Delivery drop-down (replaces the 0.37.8 checkbox) —
                      pinned chat / own session / a trained saved
                      session — plus an open-target button that jumps to
                      the heartbeat's chat (drawer-row-click flow). */}
                  <div className="flex items-center gap-0.5 mt-0.5 min-w-0">
                    <HeartbeatSessionPicker
                      projectPath={project.path}
                      projectId={r.projectId}
                      value={deriveDeliveryTarget(r)}
                      onSelect={(next) => { void handleSetDelivery(r, next) }}
                    />
                    <button
                      type="button"
                      onClick={() => { void openHeartbeatTarget(useTabsStore, project.path, r.name, deriveDeliveryTarget(r).mode) }}
                      title={
                        tip(deriveDeliveryTarget(r).mode === 'pinned'
                          ? 'Open the workspace’s Primary tab'
                          : 'Open this heartbeat’s chat session')
                      }
                      aria-label="Open this heartbeat's wakeup destination"
                      className="inline-flex items-center justify-center h-4 w-4 rounded-[var(--radius-field)] text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] hover:bg-[var(--color-bg-hover)] transition-colors no-drag cursor-pointer flex-shrink-0"
                    >
                      <svg width="10" height="10" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                        <path d="M15 3h6v6" />
                        <path d="M10 14L21 3" />
                        <path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
                      </svg>
                    </button>
                  </div>
                </div>

                {/* Col 2 — schedule (click to edit). A wake-when row has no
                    clock: its check's schedule, then the When line and the
                    check's status. */}
                {when ? (
                  <div className="min-w-0 self-start text-[var(--color-text-secondary)]" data-heartbeat-when-schedule="">
                    {!isMissing(when) && <span>{when.scheduleText}</span>}
                    <WakeWhenLines
                      when={when}
                      heartbeat={r.name}
                      enabled={r.enabled}
                      size="settings"
                      onEditInstructions={onConfigureWakeup ? () => onConfigureWakeup(r) : undefined}
                    />
                  </div>
                ) : (
                <button
                  onClick={() => setEditing(r)}
                  className="text-left text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] cursor-pointer no-drag truncate"
                  title={tip('Click to edit schedule')}
                >
                  <span className="type-section uppercase tracking-wider text-[var(--color-text-muted)] mr-2">{r.frequency}</span>
                  {r.scheduleText ?? r.frequency}
                  {/* 0.46.15: the zone those times are read in, as stored. */}
                  <span className="ml-1.5 text-[var(--color-text-muted)]" data-testid="heartbeat-zone">
                    {scheduleZoneLabel(r)}
                  </span>
                </button>
                )}

                {/* Col 3 — Configure Wakeup button. Hands the row to the
                    parent (ProjectDetail), which renders the WakeupEditor
                    inside the Settings content takeover so the workspaces
                    sidebar stays visible alongside the editor. */}
                <button
                  onClick={() => onConfigureWakeup?.(r)}
                  disabled={!onConfigureWakeup}
                  className="px-2 py-1 type-control bg-[var(--color-accent-fill)] text-[var(--color-on-accent)] cursor-pointer no-drag justify-self-end disabled:opacity-50"
                >
                  Configure Wakeup
                </button>

                {/* Col 4 — Remove (same x as Connected Workspaces) */}
                <button
                  onClick={() => handleArchive(r.name)}
                  className="w-5 h-5 flex items-center justify-center text-[var(--color-text-muted)] hover:text-[var(--color-status-error-soft)] transition-colors no-drag cursor-pointer flex-shrink-0"
                  aria-label="Archive heartbeat"
                  title={tip('Archive heartbeat')}
                >
                  <svg width="8" height="8" viewBox="0 0 8 8" fill="none" stroke="currentColor" strokeWidth="1.5">
                    <line x1="1" y1="1" x2="7" y2="7" />
                    <line x1="7" y1="1" x2="1" y2="7" />
                  </svg>
                </button>
                </div>
                <div className="flex items-center justify-between gap-2 pt-2">
                  <Toggle size="sm"
                    checked={r.enabled}
                    onChange={() => handleToggle(r)}
                    aria-label={r.enabled ? 'Enabled — click to disable' : 'Disabled — click to enable'}
                    title={r.enabled ? 'Enabled — click to disable' : 'Disabled — click to enable'}
                  />
                  <button
                    type="button"
                    onClick={() => { void handleLaunch(r) }}
                    disabled={launchingName === r.name}
                    title={
                      tip(r.enabled
                        ? 'Fire this heartbeat now'
                        : 'Fire now to test — stays off the schedule until you enable it')
                    }
                    className="px-2 py-0.5 type-control text-[var(--color-on-accent)] bg-[var(--color-accent-fill)] hover:opacity-90 transition-opacity no-drag cursor-pointer disabled:opacity-40 disabled:cursor-not-allowed"
                  >
                    {launchingName === r.name ? '…' : 'Launch'}
                  </button>
                </div>
              </div>
            )
          })}
        </div>
      )}

      {showAdd && (
        <ScheduleEditor
          isEdit={false}
          onCancel={() => setShowAdd(false)}
          onSave={handleAdd}
        />
      )}

      {editing && (
        <ScheduleEditor
          isEdit
          initial={{ name: editing.name, spec: parseSpec(editing.specJson) }}
          onCancel={() => setEditing(null)}
          onSave={(_, spec) => handleEdit(editing.name, spec)}
        />
      )}

      {/* WakeupEditor is rendered by the parent (ProjectDetail) so it
          fills the Settings content area without colliding with the
          workspaces sidebar's stacking context. We just notify via
          onConfigureWakeup above. */}
    </div>
  )
}

// Backwards-compat alias — the old Settings router imported
// HeartbeatsSection. We removed the top-level nav entry and now
// render the panel inline inside ProjectsSection, so this is
// effectively unused, but the export avoids breaking any stale
// imports during transition.
export function HeartbeatsSection(): React.JSX.Element {
  return (
    <div className="p-6 type-hint text-[var(--color-text-muted)]">
      Heartbeats are managed inline per-workspace in the Workspaces section.
    </div>
  )
}

// ── Search manifest ──────────────────────────────────────────────────
// Empty — heartbeats are inline in the Workspaces section, and
// PROJECTS_MANIFEST already has a 'Heartbeat Schedule' entry that
// jumps users to the right place. A separate entry would land on
// a section id that no longer exists.

export const HEARTBEATS_MANIFEST: SettingEntry[] = []
