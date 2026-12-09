// After the switch from K2 on a Mac (12-09 field finding): the root-owned
// /usr/local/bin/k2 still runs K2.app's command, which the switch can't
// change without an admin. One card, once: "Point it at K5" asks macOS for
// an administrator's password and repoints it; "No thanks" (or closing the
// card) shows the one command to run yourself, once. Either answer is
// recorded by the app's own side, so the card never comes back.
//
// OS integration only (the link is this Mac's): the Tauri side decides
// whether to ask and does the change; this shows its answers.

import React, { useEffect, useRef, useState } from 'react'
import { Button } from '@/components/ui'
import { PRODUCT_NAME } from '@/lib/brand'
import { AccessSheet, DIALOG_MUTED } from '@/components/Settings/sections/AccessDialogs'
import { answerCliLinkOffer, fetchCliLinkOffer, type CliLinkAnswer, type CliLinkOffer } from './system-cli-link-api'

type Phase = 'ask' | 'busy' | 'manual' | 'closed'

export function SystemCliLinkOffer({ brandId }: { brandId?: string } = {}): React.JSX.Element | null {
  const [offer, setOffer] = useState<CliLinkOffer | null>(null)
  const [phase, setPhase] = useState<Phase>('ask')
  const [answer, setAnswer] = useState<CliLinkAnswer | null>(null)
  const [error, setError] = useState<string | null>(null)
  const mounted = useRef(true)

  useEffect(() => {
    mounted.current = true
    fetchCliLinkOffer(brandId)
      .then((o) => {
        if (mounted.current) setOffer(o)
      })
      // Not the desktop app (the web client), or an app without the call: no card.
      .catch((e: unknown) => console.debug('[cli-link] offer:', e))
    return () => {
      mounted.current = false
    }
  }, [brandId])

  if (!offer || phase === 'closed') return null

  const reply = async (repoint: boolean): Promise<void> => {
    setPhase('busy')
    setError(null)
    try {
      const a = await answerCliLinkOffer(repoint)
      if (!mounted.current) return
      setAnswer(a)
      setPhase(a.outcome === 'declined' || a.outcome === 'failed' ? 'manual' : 'closed')
    } catch (e: unknown) {
      if (!mounted.current) return
      setError(e instanceof Error ? e.message : String(e))
      setPhase('ask')
    }
  }

  const names = offer.links.join(' and ')
  if (phase === 'manual' && answer) {
    return (
      <AccessSheet
        title={answer.outcome === 'failed' ? 'The command wasn’t changed' : 'Nothing was changed'}
        onClose={() => setPhase('closed')}
        testId="cli-link-manual"
        footer={
          <Button variant="accent" size="md" onClick={() => setPhase('closed')}>
            Done
          </Button>
        }
      >
        {answer.outcome === 'failed' && answer.detail ? (
          <p className={DIALOG_MUTED} role="alert" data-testid="cli-link-failed">
            {answer.detail}
          </p>
        ) : null}
        <p className={DIALOG_MUTED}>
          {names} still runs K2’s command. To point it at {PRODUCT_NAME} yourself, run this in Terminal (it asks for an administrator’s password):
        </p>
        <pre className="whitespace-pre-wrap break-all type-hint font-mono text-[var(--color-text-primary)] select-text" data-testid="cli-link-command">
          {answer.manualCommand}
        </pre>
      </AccessSheet>
    )
  }

  const busy = phase === 'busy'
  return (
    <AccessSheet
      title={`Point the command at ${PRODUCT_NAME}?`}
      onClose={() => void reply(false)}
      busy={busy}
      testId="cli-link-offer"
      footer={
        <>
          <Button size="md" disabled={busy} onClick={() => void reply(false)}>
            No thanks
          </Button>
          <Button variant="accent" size="md" disabled={busy} onClick={() => void reply(true)} data-testid="cli-link-repoint">
            Point it at {PRODUCT_NAME}
          </Button>
        </>
      }
    >
      <p className={DIALOG_MUTED} data-testid="cli-link-line">
        {names} still runs K2’s command, so Terminal runs K2 instead of {PRODUCT_NAME}. {PRODUCT_NAME} can point it at its own command. macOS asks for an administrator’s password once.
      </p>
      {busy ? (
        <p className={DIALOG_MUTED} role="status">
          Waiting for macOS…
        </p>
      ) : null}
      {error ? (
        <p className={DIALOG_MUTED} role="alert" data-testid="cli-link-error">
          {error}
        </p>
      ) : null}
    </AccessSheet>
  )
}

export default SystemCliLinkOffer
