import React, { useEffect, useId, useState } from 'react'
import { floatMaterial } from '@/components/ui/float-material'
import { invoke } from '@tauri-apps/api/core'
import { Callout, DialogCloseButton, DialogScrim, Radio, useDialogCancel } from '@/components/ui'
import {
  useRemoveWorkspaceDialogStore,
  type RemoveWorkspaceMode,
  type RemoveWorkspaceResult,
} from '../../stores/remove-workspace-dialog'
import { useProjectsStore } from '../../stores/projects'
import { REMOVE_WORKSPACE_Z } from '@/lib/overlay-layers'
import { uninstallWorkspaceApps, workspaceAppIds } from '../Settings/sections/app-access-api'
import { runRemoval, type RemovalStep } from './remove-workspace-flow'
import { PRODUCT_NAME } from '@/lib/brand'

interface ModeOption {
  id: RemoveWorkspaceMode
  title: string
  description: string
}

const MODE_OPTIONS: ModeOption[] = [
  {
    id: 'deregister_only',
    title: 'Deregister only (default)',
    description:
      `Remove from ${PRODUCT_NAME}'s project list. Leave every file and symlink exactly where it is. Re-adding later picks up right where you left off.`,
  },
  {
    id: 'keep_current',
    title: 'Keep current context',
    description:
      `Freeze the current canonical SKILL.md body into each harness file as a real file. Every CLI LLM keeps working with the context this workspace built up in ${PRODUCT_NAME} — frozen at this moment in time.`,
  },
  {
    id: 'restore_original',
    title: `Restore files from before ${PRODUCT_NAME}`,
    description:
      `Replace each file ${PRODUCT_NAME} took over with its archive from .k2/migration/. Files ${PRODUCT_NAME} created fresh are removed. Your PROJECT.md / AGENT.md / archives in .k2/ stay — reconnect later and ${PRODUCT_NAME} picks up where it left off.`,
  },
]

export default function RemoveWorkspaceDialog(): React.JSX.Element | null {
  const isOpen = useRemoveWorkspaceDialogStore((s) => s.isOpen)
  const isPending = useRemoveWorkspaceDialogStore((s) => s.isPending)
  const projectId = useRemoveWorkspaceDialogStore((s) => s.projectId)
  const projectName = useRemoveWorkspaceDialogStore((s) => s.projectName)
  const projectPath = useRemoveWorkspaceDialogStore((s) => s.projectPath)
  const results = useRemoveWorkspaceDialogStore((s) => s.results)
  const error = useRemoveWorkspaceDialogStore((s) => s.error)
  const close = useRemoveWorkspaceDialogStore((s) => s.close)
  const setIsPending = useRemoveWorkspaceDialogStore((s) => s.setIsPending)
  const setResults = useRemoveWorkspaceDialogStore((s) => s.setResults)
  const setError = useRemoveWorkspaceDialogStore((s) => s.setError)
  const removeProject = useProjectsStore((s) => s.removeProject)

  const titleId = useId()
  const [mode, setMode] = useState<RemoveWorkspaceMode>('deregister_only')
  // 0.46.7: a workspace that maintains Apps. "apps": which ones (uninstall
  // them first?); "loss": what people would lose (remove anyway?).
  const [step, setStep] = useState<Exclude<RemovalStep, { kind: 'done' }> | null>(null)

  // Reset mode when dialog reopens
  useEffect(() => {
    if (isOpen) {
      setMode('deregister_only')
      setStep(null)
    }
  }, [isOpen])

  // Esc, the × and a press outside close it (nothing is removed); held
  // while removing.
  const cancel = useDialogCancel(isOpen ? close : undefined, isOpen && isPending)

  const handleConfirm = async (uninstallApps = false, dropAccess = false): Promise<void> => {
    if (!projectId || !projectPath) return
    setIsPending(true)
    try {
      const outcome = await runRemoval(
        projectId,
        { uninstallApps, dropAccess },
        {
          appIds: workspaceAppIds,
          uninstallApps: uninstallWorkspaceApps,
          teardown: async () => {
            if (mode === 'deregister_only') return
            const teardownResults = await invoke<RemoveWorkspaceResult[]>('k2_agents_teardown_workspace', {
              projectPath,
              mode,
            })
            setResults(teardownResults)
          },
          remove: removeProject,
        },
      )
      if (outcome.kind !== 'done') {
        // Nothing was removed: show the Apps (or what they'd lose) and ask.
        setStep(outcome)
        setIsPending(false)
        return
      }
      setStep(null)
      // If we showed results (keep_current / restore_original), leave them on screen briefly.
      // For deregister-only, close immediately since there's nothing to report.
      if (mode === 'deregister_only') {
        close()
      } else {
        // Switch to "results shown" state — user reads and dismisses.
        setIsPending(false)
      }
    } catch (err: unknown) {
      setError(err instanceof Error ? err.message : String(err))
    }
  }

  if (!isOpen || !projectId || !projectName) return null

  const showingResults = results.length > 0

  return (
    <DialogScrim
      zIndex={REMOVE_WORKSPACE_Z}
      className="flex items-center justify-center no-drag"
    >
      <div
        {...floatMaterial('dialog')} className="w-[560px] max-h-[calc(var(--k2-vh)*0.85)] flex flex-col border border-[var(--color-border)] bg-[var(--color-bg-surface)] shadow-2xl"
        {...cancel}
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
      >
        {/* Header */}
        <div className="px-5 pt-5 pb-2">
          <div className="flex items-start justify-between gap-2">
            <h2 id={titleId} className="text-sm font-medium text-[var(--color-text-primary)]">
              {showingResults ? 'Workspace disconnected' : 'Remove Workspace'}
            </h2>
            <DialogCloseButton className="-mt-3 -mr-3" onClick={close} disabled={isPending} heldReason="Can’t close while the workspace is being removed" />
          </div>
          <p className="text-[11px] text-[var(--color-text-secondary)] mt-1">
            <span className="text-[var(--color-text-primary)] font-medium">{projectName}</span>
          </p>
          {projectPath ? (
            <p className="text-[10px] text-[var(--color-text-muted)] mt-0.5 break-all font-mono">
              {projectPath}
            </p>
          ) : null}
        </div>

        {/* 0.46.7: the workspace maintains Apps — nothing has changed yet. */}
        {step ? (
          <div className="flex-1 overflow-y-auto px-5 pb-3" data-testid="remove-workspace-apps-step">
            {step.kind === 'apps' ? (
              <Callout tone="warn">
                <p>
                  This workspace maintains {step.apps.length === 1 ? 'an App' : `${step.apps.length} Apps`}:{' '}
                  <span className="font-mono">{step.apps.join(', ')}</span>. A workspace is never removed while its Apps
                  are still running under it.
                </p>
                <p className="mt-1">
                  Remove it by uninstalling {step.apps.length === 1 ? 'that App' : 'those Apps'} first (each App's data
                  stays on this server). To give them to another agent or park them instead, use Settings → Apps.
                </p>
              </Callout>
            ) : (
              <Callout tone="warn">
                <p>Nothing has been removed yet. Uninstalling these Apps would take away:</p>
                <ul className="list-disc pl-4 my-1">
                  {step.loss.map((l) => (
                    <li key={l.app}>
                      <span className="font-mono">{l.app}</span>: {l.parts.join(', ')}
                    </li>
                  ))}
                </ul>
                <p>A reinstall is a new App and gets none of this back.</p>
              </Callout>
            )}
          </div>
        ) : null}

        {/* Mode picker (only before the teardown runs) */}
        {step ? null : !showingResults ? (
          <div className="flex-1 overflow-y-auto px-5 pb-3">
            <div className="text-[10px] uppercase tracking-wider text-[var(--color-text-muted)] mb-2">
              What should {PRODUCT_NAME} do with the files?
            </div>
            <div className="flex flex-col gap-2">
              {MODE_OPTIONS.map((opt) => (
                <label
                  key={opt.id}
                  className={`flex gap-2.5 p-2.5 border cursor-pointer transition-colors ${
                    mode === opt.id
                      ? 'border-[var(--color-accent)] bg-[var(--color-accent)]/10'
                      : 'border-[var(--color-border)] bg-[var(--color-bg)]/30 hover:bg-[var(--color-bg)]/50'
                  }`}
                >
                  <Radio
                    name="teardown-mode"
                    value={opt.id}
                    checked={mode === opt.id}
                    onChange={() => setMode(opt.id)}
                    disabled={isPending}
                    className="mt-0.5"
                  />
                  <div className="flex-1 min-w-0">
                    <div className="text-[11px] font-medium text-[var(--color-text-primary)]">
                      {opt.title}
                    </div>
                    <div className="text-[10px] text-[var(--color-text-muted)] leading-snug mt-0.5">
                      {opt.description}
                    </div>
                  </div>
                </label>
              ))}
            </div>
            <div className="mt-3 text-[10px] text-[var(--color-text-muted)] leading-snug">
              <span className="text-[var(--color-text-secondary)]">Nothing is destroyed.</span>{' '}
              <span className="font-mono">.k2/</span> (including archives) is always preserved, so you can
              reconnect later and resume where you left off.
            </div>
          </div>
        ) : (
          <div className="flex-1 overflow-y-auto px-5 pb-3">
            <div className="text-[10px] uppercase tracking-wider text-[var(--color-text-muted)] mb-1.5">
              What {PRODUCT_NAME} did
            </div>
            <div className="flex flex-col gap-1">
              {results.map((r) => (
                <div
                  key={`${r.action}-${r.path}`}
                  className="flex items-start gap-2 py-1.5 px-2 border border-[var(--color-border)] bg-[var(--color-bg)]/30"
                >
                  <div className="px-1.5 py-0.5 text-[9px] uppercase tracking-wider border border-[color-mix(in_srgb,var(--color-accent-text)_30%,transparent)] bg-[color-mix(in_srgb,var(--color-accent-text)_10%,transparent)] text-[var(--color-accent-text)] whitespace-nowrap">
                    {r.action}
                  </div>
                  <div className="flex-1 min-w-0">
                    <div className="text-[11px] font-mono text-[var(--color-text-primary)] truncate">
                      {r.path}
                    </div>
                    <div className="text-[10px] text-[var(--color-text-muted)] leading-snug">
                      {r.note}
                    </div>
                  </div>
                </div>
              ))}
            </div>
          </div>
        )}

        {/* Error */}
        {error ? (
          <div className="px-5 pb-4">
            <Callout tone="error">
              <p className="whitespace-pre-wrap">{error}</p>
            </Callout>
          </div>
        ) : null}

        {/* Actions */}
        <div className="px-5 pb-5 flex gap-2 justify-end border-t border-[var(--color-border)] pt-3">
          {step ? (
            <>
              <button
                data-dialog-action="cancel"
                className="px-3 py-1.5 text-xs text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] disabled:opacity-40"
                onClick={close}
                disabled={isPending}
              >
                Cancel
              </button>
              <button
                data-dialog-action="danger"
                className="px-3 py-1.5 text-xs font-medium text-[var(--color-bg)] bg-[var(--color-status-error)] hover:opacity-90 disabled:opacity-40"
                onClick={() => void handleConfirm(true, step.kind === 'loss')}
                disabled={isPending}
              >
                {isPending ? 'Working…' : step.kind === 'apps' ? 'Uninstall its Apps and remove' : 'Remove anyway'}
              </button>
            </>
          ) : !showingResults ? (
            <>
              <button
                data-dialog-action="cancel"
                className="px-3 py-1.5 text-xs text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] disabled:opacity-40"
                onClick={close}
                disabled={isPending}
              >
                Cancel
              </button>
              <button
                data-dialog-action="main"
                className="px-3 py-1.5 text-xs font-medium text-[var(--color-bg)] bg-[var(--color-text-primary)] hover:bg-[var(--color-text-secondary)] disabled:opacity-40"
                onClick={() => void handleConfirm()}
                disabled={isPending}
              >
                {isPending
                  ? 'Working…'
                  : mode === 'deregister_only'
                    ? 'Remove workspace'
                    : mode === 'keep_current'
                      ? 'Freeze context & remove'
                      : 'Restore originals & remove'}
              </button>
            </>
          ) : (
            <button
              data-dialog-action="main"
              className="px-3 py-1.5 text-xs font-medium text-[var(--color-bg)] bg-[var(--color-text-primary)] hover:bg-[var(--color-text-secondary)]"
              onClick={close}
            >
              Done
            </button>
          )}
        </div>
      </div>
    </DialogScrim>
  )
}
