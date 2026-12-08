// K2's own form for a workspace's Anthropic API key (0.47.1, N6, the card
// `workspace.api-key`). It opens from the permission card's "Set the key"
// and posts straight to `POST /cli/workspace/api-key` as this person (the
// route `k2 workspace api-key` uses), so the key goes into this server's
// vault there. It never goes through the card, the Thread or the agent; the
// card's Allow follows only once the route said yes.
//
// The secret-card rule (SecretCard.tsx): the key is an uncontrolled field,
// read from the DOM once, on Save, never put in React state, a store or a
// log, and emptied after a successful save.

import { useRef, useState, type JSX } from 'react'
import { daemonCliPost } from '@/lib/daemon-cli'
import { daemonErrorText } from '@/lib/daemon-error'
import type { ServerScope } from '@/kessel/server-scope'
import { PRODUCT_NAME } from '@/lib/brand'

/** The key route, relative to `/cli/`. */
export const WORKSPACE_API_KEY_ROUTE = 'workspace/api-key'

/** What the route answers: never the key, only whether one is set. */
export interface WorkspaceApiKeyAnswer {
  success: boolean
  keySet: boolean
}

const fieldCls =
  'w-full px-2 py-1 text-[11px] bg-[var(--color-bg-elevated)] border border-[var(--color-border)] text-[var(--color-text-primary)] no-drag'
const buttonCls =
  'px-2 py-1 text-[11px] border border-[var(--color-border)] text-[var(--color-text-primary)] hover:bg-[var(--color-bg-elevated)] cursor-pointer disabled:opacity-50 no-drag'
const mutedCls = 'text-[10px] text-[var(--color-text-muted)]'

/** Why this value can't be sent yet, or null (the daemon checks again). */
export function apiKeyProblem(key: string): string | null {
  if (!key.trim()) return 'Paste the API key (sk-ant-…).'
  return null
}

export function WorkspaceApiKeyForm({
  scope,
  workspace,
  onDone,
  onCancel,
}: {
  scope: ServerScope
  /** The asking workspace's handle (the card's `workspace` value). */
  workspace: string
  onDone: () => void
  onCancel: () => void
}): JSX.Element {
  const [error, setError] = useState<string | null>(null)
  const [busy, setBusy] = useState(false)
  const keyRef = useRef<HTMLInputElement>(null)

  const submit = async (): Promise<void> => {
    const key = keyRef.current?.value ?? ''
    const problem = apiKeyProblem(key)
    if (problem) {
      setError(problem)
      return
    }
    setBusy(true)
    setError(null)
    try {
      const r = await daemonCliPost<WorkspaceApiKeyAnswer>(scope, WORKSPACE_API_KEY_ROUTE, { workspace, key: key.trim() })
      if (keyRef.current) keyRef.current.value = ''
      if (!r.keySet) {
        setError(`${PRODUCT_NAME} didn't keep the key. Try again.`)
        return
      }
      onDone()
    } catch (e) {
      setError(daemonErrorText(e))
    } finally {
      setBusy(false)
    }
  }

  return (
    <form
      data-testid="api-key-form"
      className="flex flex-col gap-1.5"
      onSubmit={(e) => {
        e.preventDefault()
        void submit()
      }}
    >
      <div className="text-[11px] text-[var(--color-text-primary)]">Set {workspace}&apos;s Anthropic API key</div>
      <input
        ref={keyRef}
        data-testid="api-key-value"
        aria-label="Anthropic API key"
        type="password"
        autoComplete="new-password"
        placeholder="sk-ant-…"
        className={fieldCls}
      />
      {error ? (
        <div data-testid="api-key-error" className="text-[10px] text-[var(--color-status-error-text)]">
          {error}
        </div>
      ) : null}
      <div className={mutedCls}>It goes straight into this server&apos;s vault. The agent never sees it, only whether one is set.</div>
      <div className="flex gap-1.5">
        <button type="submit" data-testid="api-key-save" disabled={busy} className={buttonCls}>
          Save
        </button>
        <button type="button" data-testid="api-key-cancel" disabled={busy} onClick={onCancel} className={buttonCls}>
          Cancel
        </button>
      </div>
    </form>
  )
}
