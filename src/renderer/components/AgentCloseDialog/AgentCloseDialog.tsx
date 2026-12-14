import { useId } from 'react'
import { DialogCloseButton, DialogScrim, useDialogCancel } from '@/components/ui'
import { floatMaterial } from '@/components/ui/float-material'
import type { ActiveAgent } from '@/stores/active-agents'

interface AgentCloseDialogProps {
  agents: ActiveAgent[]
  mode: 'tab' | 'app'
  onConfirm: () => void
  onCancel: () => void
}

export default function AgentCloseDialog({
  agents,
  mode,
  onConfirm,
  onCancel
}: AgentCloseDialogProps): React.JSX.Element {
  // Esc, the × and a press outside cancel (nothing closes).
  // Closing a tab or quitting is always asked for; the window's own close
  // button gives the page no press to know it by.
  const cancel = useDialogCancel(onCancel, false, { asked: true })
  const titleId = useId()

  const isSingle = agents.length === 1
  const title = mode === 'app'
    ? 'Active Agents Running'
    : isSingle
      ? `${agents[0].command} is Running`
      : 'Active Agents Running'

  return (
    <DialogScrim
      zIndex={1000}
      className="flex items-center justify-center"
    >
      <div
        {...cancel}
        role="alertdialog"
        aria-modal="true"
        aria-labelledby={titleId}
        {...floatMaterial('dialog')}
        className="max-w-md w-full mx-4 border border-[var(--color-border)] bg-[var(--color-bg-stripe)]"
      >
        {/* Header */}
        <div className="px-5 pt-5 pb-3 flex items-start justify-between gap-2">
          <h3 id={titleId} className="text-sm font-medium text-[var(--color-text-primary)]">
            {title}
          </h3>
          <DialogCloseButton className="-mt-3 -mr-3" onClick={onCancel} />
        </div>

        {/* Body */}
        <div className="px-5 pb-4">
          {mode === 'tab' && isSingle && (
            <p className="text-xs text-[var(--color-text-muted)] leading-relaxed">
              <span className="text-[var(--color-text-secondary)] font-medium">{agents[0].command}</span> is actively running in this terminal.
              Closing will terminate the session.
            </p>
          )}

          {(mode === 'app' || !isSingle) && (
            <>
              <p className="text-xs text-[var(--color-text-muted)] mb-3 leading-relaxed">
                {mode === 'app'
                  ? 'The following agents are still running. Quitting will terminate all of them.'
                  : 'The following agents are running in this tab. Closing will terminate them.'}
              </p>
              <div
                className="space-y-1 max-h-40 overflow-y-auto"
                style={{
                  backgroundColor: 'var(--color-bg)',
                  border: '1px solid var(--color-border)',
                  padding: '8px 12px',
                }}
              >
                {agents.map((agent) => (
                  <div key={agent.terminalId} className="flex items-center gap-2 text-xs">
                    <span className="flex-shrink-0 rounded-[var(--radius-badge)]" style={{ width: 6, height: 6, backgroundColor: 'var(--color-status-ok)' }} />
                    <span className="text-[var(--color-text-secondary)] font-medium">{agent.command}</span>
                    <span className="text-[var(--color-text-muted)]">in</span>
                    <span className="text-[var(--color-text-secondary)] truncate">{agent.tabTitle}</span>
                  </div>
                ))}
              </div>
            </>
          )}
        </div>

        {/* Actions */}
        <div className="px-5 pb-5 flex items-center justify-end gap-3">
          <button
            data-dialog-action="cancel"
            onClick={onCancel}
            className="px-4 py-1.5 text-xs text-[var(--color-text-muted)] border border-[var(--color-border)] hover:bg-[var(--color-bg-elevated)] hover:text-[var(--color-text-primary)] transition-colors no-drag cursor-pointer"
          >
            Cancel
          </button>
          <button
            onClick={onConfirm}
            className="px-[15px] py-[5px] text-xs text-[var(--color-on-danger)] bg-[var(--color-danger)] border border-[var(--color-danger)] hover:bg-[var(--color-danger-active)] hover:border-[var(--color-danger-active)] transition-colors no-drag cursor-pointer"
          >
            {mode === 'app' ? 'Quit Anyway' : 'Close Anyway'}
          </button>
        </div>
      </div>
    </DialogScrim>
  )
}
