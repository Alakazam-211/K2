// Settings → Language Models → Subs / Tokens: the per-provider auto-rotate
// switch, next to "Use next token". On, the daemon presses that same Next by
// itself when the server default subscription reaches 99% of its limit
// (headless: the loop lives in the daemon, not here). Off by default, and a
// person's own decision (it may go against the provider's terms), so turning
// it on asks first: one line and Cancel / Turn on. The click is the
// person's decision: no password (0.47.0, Rosson 12-05). Turning it off is
// one click.

import React from 'react'
import { useState } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { AUTO_NEXT_TERMS, autoNextOff, autoNextOn, errorText, type LlmTool } from '@/stores/llm-accounts'
import { Button, Toggle } from '@/components/ui'
import { SettingRow } from '../controls/SettingControls'
import { AccessSheet, DIALOG_MUTED } from '../sections/AccessDialogs'
import { PRODUCT_NAME } from '@/lib/brand'

/** Who turned it on, in words. */
export function autoNextByText(by: string | null): string | null {
  if (!by) return null
  if (by === 'owner-token') return 'the owner'
  return by.startsWith('login:') ? by.slice('login:'.length) : by
}

export function AutoNextRow({
  scope,
  tool,
  canChange,
  changeReason,
}: {
  scope: ServerScope
  tool: LlmTool
  canChange: boolean
  changeReason: string | null
}): React.JSX.Element {
  const on = tool.autoNext?.on === true
  const [asking, setAsking] = useState(false)
  const [busy, setBusy] = useState(false)
  const [problem, setProblem] = useState<string | null>(null)

  const close = (): void => {
    setAsking(false)
    setProblem(null)
  }

  const turnOn = async (): Promise<void> => {
    setBusy(true)
    setProblem(null)
    try {
      await autoNextOn(scope, tool.tool)
      close()
    } catch (e) {
      setProblem(errorText(e))
    } finally {
      setBusy(false)
    }
  }

  const turnOff = async (): Promise<void> => {
    setBusy(true)
    setProblem(null)
    try {
      await autoNextOff(scope, tool.tool)
    } catch (e) {
      setProblem(errorText(e))
    } finally {
      setBusy(false)
    }
  }

  const by = autoNextByText(tool.autoNext?.by ?? null)
  const hint = [
    on ? `On${by ? `, turned on by ${by}` : ''}: at 99% ${PRODUCT_NAME} moves to the next ${tool.display} subscription by itself.` : `Off: ${PRODUCT_NAME} never switches on its own.`,
    tool.autoNext?.lastLine ?? null,
  ]
    .filter(Boolean)
    .join(' ')

  return (
    <>
      <SettingRow
        label="Switch automatically at the limit"
        hint={hint}
        below={!asking && problem ? <p className="type-hint text-[var(--color-status-error-soft)]">{problem}</p> : undefined}
        testId={`llm-auto-next-${tool.tool}`}
      >
        <Toggle
          checked={on}
          disabled={busy || !canChange}
          title={canChange ? undefined : (changeReason ?? undefined)}
          aria-label={`Switch ${tool.display} automatically at the limit`}
          onChange={(next) => {
            if (next) setAsking(true)
            else void turnOff()
          }}
        />
      </SettingRow>
      {asking ? (
        <AccessSheet
          title={`Switch ${tool.display} automatically?`}
          onClose={close}
          busy={busy}
          testId="llm-auto-next-confirm"
          footer={
            <>
              <Button variant="ghost" size="md" onClick={close} disabled={busy} autoFocus>
                Cancel
              </Button>
              <Button variant="accent" size="md" disabled={busy} onClick={() => void turnOn()}>
                Turn on
              </Button>
            </>
          }
        >
          <div className="space-y-3">
            <p className={DIALOG_MUTED}>{AUTO_NEXT_TERMS}</p>
            {problem ? <p className="type-hint text-[var(--color-status-error-soft)]">{problem}</p> : null}
          </div>
        </AccessSheet>
      ) : null}
    </>
  )
}
