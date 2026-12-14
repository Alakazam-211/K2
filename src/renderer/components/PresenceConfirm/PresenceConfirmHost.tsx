import React, { useCallback, useEffect, useRef, useState } from 'react'
import { floatMaterial } from '@/components/ui/float-material'
import { DialogCloseButton, DialogScrim, useDialogCancel } from '@/components/ui'
import { ConfirmStep } from '@/components/Settings/sections/DataSourceConfirm'
import { PRESENCE_CONFIRM_Z } from '@/lib/overlay-layers'
import { AGENT_ACCESS_CONFIRM_ACTION, setPresenceHost, type PresenceAsk } from '@/lib/presence-confirm'
import type { ServerScope } from '@/kessel/server-scope'

// The confirm sheet for turning an agent's switches on (0.46.20). Every
// write that turns one on (Settings, the Agent drawer, a hire's "turn them
// on" step) is refused by the daemon until the person confirms it's them;
// `daemonCliPost` then calls the host registered here, which shows the
// server's own confirm step (Touch ID on that Mac, else the login password
// or the vault password) and sends the write again with the token. Cancel
// sends nothing.
//
// Mount <PresenceConfirmHost /> once at the app's top level. Before it
// mounts, `daemonCliPost` falls back to Touch ID straight from the server.

/** The confirm actions this sheet asks for: an agent's switches, or
 *  turning a K5 Admin Agent on. */
function confirmActionOf(action: string): 'agent-access-on' | 'admin-agents' | 'admin-agent' {
  return action === 'admin-agents' || action === 'admin-agent' ? action : AGENT_ACCESS_CONFIRM_ACTION
}

interface Pending {
  scope: ServerScope
  ask: PresenceAsk
  resolve: (token: string | null) => void
}

function PresenceConfirmSheet({ pending, onDone }: { pending: Pending; onDone: (token: string | null) => void }): React.JSX.Element {
  const cancel = useDialogCancel(() => onDone(null), false, { secret: true })
  return (
    // Above every layer it can be raised from (Settings, Create an agent,
    // the profile panel, any dialog): PRESENCE_CONFIRM_Z. Being on top also
    // keeps presses off the scrims behind it: its own scrim is its only
    // "outside", and useDialogCancel answers Esc and presses outside only
    // for the top popup, which is this one (opened last).
    <DialogScrim zIndex={PRESENCE_CONFIRM_Z} className="flex items-center justify-center no-drag">
      <div
        role="dialog"
        aria-modal="true"
        aria-label="Confirm it's you"
        data-testid="presence-confirm-sheet"
        {...floatMaterial('dialog')}
        className="w-[420px] max-w-[calc(var(--k2-vw)*0.92)] border border-[var(--color-border)] bg-[var(--color-bg-surface)] [box-shadow:var(--shadow-5)]"
        {...cancel}
      >
        <div className="px-5 pt-5 pb-4 space-y-2">
          <div className="flex items-start justify-between gap-2">
            <h2 className="text-sm font-medium text-[var(--color-text-primary)]">Confirm with your password</h2>
            <DialogCloseButton className="-mt-3 -mr-3" onClick={() => onDone(null)} />
          </div>
          <p className="text-xs text-[var(--color-text-muted)] leading-relaxed" data-testid="presence-confirm-reason">
            {pending.ask.reason ?? 'One confirm covers this change only.'}
          </p>
          <ConfirmStep
            scope={pending.scope}
            action={confirmActionOf(pending.ask.action)}
            secretId={pending.ask.secretId}
            label="an agent's permissions"
            autoFocus
            onToken={(t) => onDone(t)}
            onCancel={() => onDone(null)}
          />
        </div>
      </div>
    </DialogScrim>
  )
}

/** Top-level host: registers the confirm sheet and shows it on demand. */
export function PresenceConfirmHost(): React.JSX.Element | null {
  const [pending, setPending] = useState<Pending | null>(null)
  const current = useRef<Pending | null>(null)

  useEffect(() => {
    setPresenceHost((scope, ask) => {
      // One sheet at a time: a second ask while one is open cancels the
      // first (its write is not sent).
      current.current?.resolve(null)
      return new Promise<string | null>((resolve) => {
        const p = { scope, ask, resolve }
        current.current = p
        setPending(p)
      })
    })
    return () => {
      setPresenceHost(null)
      current.current?.resolve(null)
      current.current = null
    }
  }, [])

  const done = useCallback((token: string | null) => {
    const p = current.current
    current.current = null
    setPending(null)
    p?.resolve(token)
  }, [])

  if (!pending) return null
  return <PresenceConfirmSheet key={pending.ask.secretId} pending={pending} onDone={done} />
}

export default PresenceConfirmHost
