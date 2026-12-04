import { useCallback, useState } from 'react'
import { emit } from '@tauri-apps/api/event'
import { daemonCliPost } from '@/lib/daemon-cli'
import { useProjectsStore } from '@/stores/projects'
import { useSettingsStore } from '@/stores/settings'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { useRoom } from '@/components/Room/RoomContext'
import { BellIcon, BellOffIcon } from '@/components/common/BellIcons'
import { Toggle } from '@/components/ui'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SettingSwitchRow } from '@/components/Settings/controls/SettingControls'
import { floatProps, type FloatButtonLook } from '@/components/SessionView/threadFloats'
import { useTip } from '@/lib/tip'

type SoundProject = { id: string; path: string; completionSoundEnabled?: number }

async function writeWorkspaceCompletionSound(
  scope: ServerScope,
  project: SoundProject,
  next: boolean,
): Promise<void> {
  await daemonCliPost(scope, 'workspace/set', {
    project: project.path,
    fields: { completion_sound_enabled: next ? '1' : '0' },
  })
  // The window's projects store mirrors only the window's server.
  if (scope.isPrimary) {
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, completionSoundEnabled: next ? 1 : 0 } : p,
      ),
    }))
  }
  // `sync:projects` is this computer's local broadcast (MS67): not about a
  // room on another server.
  if (scope.isPrimary || !scope.isRemote) void emit('sync:projects').catch(() => {})
}

/** Settings → workspace Agent tab: per-workspace completion chime. */
export function WorkspaceCompletionSoundToggle({
  project,
}: {
  project: SoundProject
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const enabled = (project.completionSoundEnabled ?? 1) !== 0
  const globalOn = useSettingsStore((s) => s.completionSoundEnabled)

  const toggle = useCallback(async (): Promise<void> => {
    if (busy) return
    const next = !enabled
    setBusy(true)
    try {
      await writeWorkspaceCompletionSound(primaryScope(), project, next)
    } catch (err) {
      console.error('[completion-sound] write failed', err)
    } finally {
      setBusy(false)
    }
  }, [busy, enabled, project.id, project.path])

  return (
    <SettingSwitchRow
      control={
        <Toggle
          checked={enabled}
          onChange={() => void toggle()}
          disabled={busy}
          aria-label="Completion sound"
          data-settings-id="projects.completion-sound"
          title={
            enabled
              ? 'Chime when an agent in this workspace finishes unwatched'
              : 'Muted — this workspace will not chime'
          }
        />
      }
    >
      <div className={SETTING_ROW_LABEL}>Completion sound</div>
      <div className={SETTING_ROW_HINT}>Chime when an agent in this workspace finishes unwatched.</div>
      {!globalOn && (
        <div className={SETTING_ROW_HINT}>Turned off globally in Settings → General.</div>
      )}
    </SettingSwitchRow>
  )
}

/** Drawer header bell: accent = workspace on, muted grey + slash = off.
 *  Thread view shows the same bell as one of its floating objects; an agent
 *  tile's bar (Projects) draws it as the bar's own button (`bar`). */
export function WorkspaceCompletionSoundBell({
  project,
  floating = false,
  bar,
  label,
  offLabel,
}: {
  project: SoundProject
  floating?: boolean
  /** The host bar's button look, in place of the drawer's or the float's. */
  bar?: FloatButtonLook
  /** The switch's own name (an agent tile's "Ring when sales finishes"):
   *  on or off is its state, and the tooltip says which. */
  label?: string
  /** The tooltip while it's off, in words ("Won't ring when sales
   *  finishes"); default: the label with "(off)". */
  offLabel?: string
}): React.JSX.Element {
  const tip = useTip()
  // Home M4: the drawer's room's server; a view-only room writes nothing.
  const room = useRoom()
  const [busy, setBusy] = useState(false)
  const enabled = (project.completionSoundEnabled ?? 1) !== 0

  const toggle = useCallback(async (): Promise<void> => {
    if (busy || room.readOnly) return
    const next = !enabled
    setBusy(true)
    try {
      await writeWorkspaceCompletionSound(room.scope, project, next)
    } catch (err) {
      console.error('[completion-sound] write failed', err)
    } finally {
      setBusy(false)
    }
  }, [busy, enabled, project.id, project.path])

  return (
    <button
      type="button"
      onClick={() => void toggle()}
      role="switch"
      aria-checked={enabled}
      disabled={busy}
      data-testid="workspace-completion-bell"
      {...(bar ?? {
        ...floatProps(floating, 'round'),
        className: 'flex-shrink-0 p-0.5 no-drag cursor-pointer disabled:opacity-50 text-[var(--color-text-primary)]',
      })}
      data-bell-off={enabled ? undefined : ''}
      title={
        tip(label
          ? enabled
            ? label
            : (offLabel ?? `${label} (off)`)
          : enabled
            ? 'Completion sound on — click to mute this workspace'
            : 'Completion sound muted for this workspace')
      }
      aria-label={
        label ??
        (enabled ? 'Mute completion sound for this workspace' : 'Unmute completion sound for this workspace')
      }
    >
      {enabled ? <BellIcon /> : <BellOffIcon />}
    </button>
  )
}
