// The Thread's choice card (ask/choice): lettered options, a time frame,
// who answered. Shared by the desktop Thread, the Zen Thread widget and the
// Grok Bot chat view.
//
// Permission cards (0.46.3, prd-agent-settings-cards-v1 §4, §8): a choice
// whose `permission` carries the daemon's `cards=2` view routes to
// `PermissionCard` / `PermissionBatchCard`. Without a view (the fallback, an
// older daemon) it stays this card.
//
// Optimistic picks (0.46.20, Rosson 11-30): a tapped option shows as chosen
// at once ("Sending…") while `onPick`'s promise runs; it stays chosen when
// the daemon takes it, and rolls back with the daemon's words when it
// refuses. The daemon's doc stays the truth: once the card isn't pending,
// its own answer is drawn.

import { SitePinForm } from '@/components/WorkspacePanel/SitePinForm'
import type { ServerScope } from '@/kessel/server-scope'
import { useEffect, useRef, useState, type JSX } from 'react'
import { daemonErrorText } from '@/lib/daemon-error'
import { PRODUCT_NAME } from '@/lib/brand'
import { CardDismiss } from './CardDismiss'
import { CardAnswerOnServer, cardStepBlocked } from './CardAnswerOnServer'
import { cardExpiryLabel, closedCardLine, type CardClosedAs } from './overlayThread'
import { CardWordTag, PermissionBatchCard, PermissionCard } from './PermissionCard'
import type { PermissionCardActions, PermissionCardData } from './permissionCardView'
import { CHAMFER_CUT, chamferCutFor, chamferVars } from '@/components/Thread/chamfer'

const CARD_EDGE = 'var(--thread-card-border,var(--color-border))'
const CARD_ACCENT = 'var(--thread-card-accent,var(--color-accent))'

/** A, B, … Z, AA — UI letter only; the posted answer is still the option label. */
export function choiceLetter(index: number): string {
  let n = index
  let s = ''
  do {
    s = String.fromCharCode(65 + (n % 26)) + s
    n = Math.floor(n / 26) - 1
  } while (n >= 0)
  return s
}

export function ChoiceCard(props: ChoiceCardProps): JSX.Element {
  const p = props.permission
  if (p) {
    const actions = props.permissionActions ?? null
    const from = props.from ?? ''
    // Dismiss (0.46.11): for a person who may answer it, while it waits. A
    // dismiss applies nothing and is not a denial (the daemon's rule). It
    // sits in the card's last row, beside its time frame.
    const onDismiss = props.status === 'pending' && actions && p.view.viewer.canAnswer ? props.onDismiss : undefined
    const card =
      p.view.kind === 'batch' ? (
        <PermissionBatchCard view={p.view} from={from} actions={actions} nowSec={props.nowSec} onDismiss={onDismiss} adminTag={props.adminTag} />
      ) : (
        <PermissionCard
          view={p.view}
          resultMessage={p.result?.message || null}
          from={from}
          actions={actions}
          options={props.options}
          nowSec={props.nowSec}
          onDismiss={onDismiss}
          adminTag={props.adminTag}
        />
      )
    return card
  }
  return <PlainChoiceCard {...props} />
}

export interface ChoiceCardProps {
  /** The action's answer named a site whose PIN K2's own form asks for now
   *  (`action.result.openPinForm`), and the server to send it to. */
  openPinForm?: string
  pinScope?: ServerScope
  options: { label: string }[]
  allowCustom: boolean
  status: string
  answer?: string | null
  /** `cardAnswererLabel` of the card's `answeredBy` ("You", a login). */
  answeredBy?: string | null
  /** The card's time frame (unix seconds); the daemon expires it. */
  expiresAt?: number | null
  nowSec?: number
  /** 0.46.3: what a settings card's action did ("Kept as yours. Undo in
   *  Settings → Gardens → Local Data."), shown under the chosen option. */
  resultMessage?: string | null
  /** Why the last pick didn't count, in the daemon's words ("only this
   *  server's owner answers…", "Already answered: … by bixby at …"):
   *  shown on the card, never only in the console. */
  error?: string | null
  /** Answer with `label`. Return a promise to have the pick shown at once
   *  and rolled back (with its error shown) when the promise rejects. */
  onPick: (label: string) => unknown
  /** A permission card's `cards=2` view (`choice.permission`): drawn as
   *  PermissionCard / PermissionBatchCard instead. */
  permission?: PermissionCardData | null
  /** What a permission card can do (answer, note, undo, confirm). Absent:
   *  drawn read-only. */
  permissionActions?: PermissionCardActions | null
  /** The doc's sender, for a permission card without the agent's name. */
  from?: string
  /** 0.46.11: close the waiting card without answering it (a person's
   *  Dismiss, with an optional reason). Absent: no Dismiss (a view that
   *  can't, or a settings card only its owner answers). Throws the
   *  daemon's refusal. */
  onDismiss?: (reason?: string) => unknown
  /** How a `voided` card closed (`closedAs`) and why (`closeReason`). */
  closedAs?: CardClosedAs | null
  closeReason?: string | null
  /** Two kinds of card: the server lists `card-tiers-v1`, so a permission
   *  card (an admin card) wears an "Admin" tag. General cards: no tag. */
  adminTag?: boolean
  /** A QA sample an agent raised in its own room (`choice.origin ===
   *  "sample"`): a "Sample card" tag, otherwise an ordinary choice card. */
  sample?: boolean
}

function PlainChoiceCard({
  options,
  allowCustom,
  status,
  answer,
  answeredBy,
  expiresAt,
  nowSec,
  resultMessage,
  error,
  openPinForm,
  pinScope,
  onPick,
  onDismiss,
  closedAs,
  closeReason,
  from,
  sample,
}: ChoiceCardProps): JSX.Element {
  const pending = status === 'pending'
  // The pick shown before the daemon's doc says so (sending, then sent).
  const [picked, setPicked] = useState<{ label: string; phase: 'sending' | 'sent' } | null>(null)
  const [pickError, setPickError] = useState<string | null>(null)
  const mounted = useRef(true)
  useEffect(() => {
    mounted.current = true
    return () => {
      mounted.current = false
    }
  }, [])
  const optimistic = pending ? picked : null
  const shownAnswer = optimistic ? optimistic.label : answer
  const pick = (label: string): void => {
    if (!pending || picked) return
    setPickError(null)
    setPicked({ label, phase: 'sending' })
    const rollback = (err: unknown): void => {
      if (!mounted.current) return
      setPicked(null)
      setPickError(daemonErrorText(err) || `${PRODUCT_NAME} couldn’t record that answer.`)
    }
    let sent: unknown
    try {
      sent = onPick(label)
    } catch (err) {
      rollback(err)
      return
    }
    Promise.resolve(sent).then(() => {
      if (mounted.current) setPicked((p) => (p && p.label === label ? { label, phase: 'sent' } : p))
    }, rollback)
  }
  const shownError = error ?? pickError
  // "Dismissed by You" / "Withdrawn by sales", then ": why" when given.
  const closedHead = status === 'voided' && closedAs ? closedCardLine(closedAs, answeredBy ?? null, from ?? '') : null
  const closedWhy = closeReason?.trim() || null
  const [pinClosed, setPinClosed] = useState(false)
  const expiry =
    status === 'expired'
      ? 'expired'
      : pending
        ? cardExpiryLabel(expiresAt, nowSec ?? Math.floor(Date.now() / 1000))
        : null
  const [custom, setCustom] = useState('')
  const expiryLine = expiry ? (
    <div data-testid="thread-choice-expiry" className="text-[10px] text-[var(--thread-card-muted,var(--color-text-muted))]">
      {expiry}
    </div>
  ) : null
  return (
    <div
      data-testid="thread-choice-card"
      // K2's square Style (desktop Thread): chamfered, card and options.
      data-chamfer=""
      style={chamferVars({ cut: CHAMFER_CUT.surface, fill: 'var(--thread-card-bg,var(--color-bg))', edge: CARD_EDGE, border: 1 })}
      className="mt-1 w-full box-border flex flex-col gap-1.5 rounded-[var(--thread-card-radius,0px)] border border-[var(--thread-card-border,var(--color-border))] bg-[var(--thread-card-bg,var(--color-bg))] px-2 py-1.5"
    >
      {/* A sample's tag sits on a header line beside the card's kind, as
          Admin sits beside Permission, so it never reads as an option. */}
      {sample && (
        <div data-testid="thread-choice-header" className="flex items-center gap-1.5">
          <span className="text-[10px] font-semibold uppercase tracking-wide text-[var(--thread-card-muted,var(--color-text-muted))]">
            Choice
          </span>
          <CardWordTag label="Sample card" testId="thread-choice-sample-tag" />
        </div>
      )}
      {options.map((opt, i) => {
          const selected = shownAnswer === opt.label
          const letter = choiceLetter(i)
          const result = selected && status === 'answered' && resultMessage ? resultMessage : null
          const chip = (
            <button
              key={`${opt.label}-${i}`}
              type="button"
              data-testid="thread-choice-chip"
              data-selected={selected ? 'true' : undefined}
              data-chamfer=""
              style={chamferVars({
                cut: chamferCutFor(26),
                fill: selected ? `color-mix(in srgb, ${CARD_ACCENT} 15%, transparent)` : 'transparent',
                edge: selected ? CARD_ACCENT : CARD_EDGE,
                border: 1,
              })}
              data-label={opt.label}
              data-letter={letter}
              data-primary={i === 0 ? 'true' : 'false'}
              data-optimistic={selected && optimistic ? optimistic.phase : undefined}
              disabled={!pending || optimistic !== null}
              onClick={() => pick(opt.label)}
              className={`flex w-full items-center gap-2 box-border rounded-[var(--thread-card-radius,0px)] px-2 py-1.5 text-left text-[11px] font-medium border transition-colors ${
                selected
                  ? 'border-[var(--thread-card-accent,var(--color-accent))] bg-[var(--thread-card-accent,var(--color-accent))]/15 text-[var(--thread-card-text,var(--color-text-primary))]'
                  : pending
                    ? 'border-[var(--thread-card-border,var(--color-border))] text-[var(--thread-card-text-secondary,var(--color-text-secondary))] hover:border-[var(--thread-card-accent,var(--color-accent))] hover:text-[var(--thread-card-text,var(--color-text-primary))] cursor-pointer'
                    : 'border-[var(--thread-card-border,var(--color-border))] text-[var(--thread-card-muted,var(--color-text-muted))] opacity-50'
              } disabled:cursor-not-allowed`}
            >
              <span
                className={`w-4 shrink-0 text-[10px] font-semibold ${
                  selected
                    ? 'text-[var(--thread-card-accent,var(--color-accent))]'
                    : 'text-[var(--thread-card-muted,var(--color-text-muted))]'
                }`}
              >
                {letter}
              </span>
              <span className="min-w-0 flex-1">{opt.label}</span>
            </button>
          )
          if (!result) return chip
          return (
            <div key={`${opt.label}-${i}`} className="flex flex-col gap-0.5">
              {chip}
              <div
                data-testid="thread-choice-result"
                className="pl-6 text-[10px] text-[var(--thread-card-muted,var(--color-text-muted))]"
              >
                {result}
              </div>
            </div>
          )
      })}
      {openPinForm && pinScope && !pinClosed && (
        // A Home room doesn't send a site's visibility to its server
        // (server management): the PIN is set on that server itself.
        cardStepBlocked(pinScope, 'publish/visibility') ? (
          <CardAnswerOnServer scope={pinScope} />
        ) : (
          <SitePinForm scope={pinScope} label={openPinForm} onDone={() => setPinClosed(true)} onCancel={() => setPinClosed(true)} />
        )
      )}
      {optimistic && !options.some((o) => o.label === optimistic.label) ? (
        // A custom answer: no chip to mark, so the words show here.
        <div data-testid="thread-choice-picked-custom" className="text-[11px] text-[var(--thread-card-text,var(--color-text-primary))]">
          “{optimistic.label}”
        </div>
      ) : null}
      {optimistic ? (
        <div
          data-testid="thread-choice-sending"
          data-phase={optimistic.phase}
          className="text-[10px] text-[var(--thread-card-muted,var(--color-text-muted))]"
        >
          {optimistic.phase === 'sending' ? 'Sending…' : 'Sent'}
        </div>
      ) : null}
      {shownError ? (
        <div
          data-testid="thread-choice-error"
          role="alert"
          className="text-[10px] text-[var(--color-danger,#c33)] leading-relaxed"
        >
          {shownError}
        </div>
      ) : null}
      {closedHead && (
        // Closed, not waiting: the question and options are dimmed, and
        // this muted line sits under a hairline, who closed it set apart
        // by weight.
        <div
          data-testid="thread-choice-closed"
          data-closed-as={closedAs}
          className="border-t border-[var(--thread-card-border,var(--color-border))] pt-1.5 text-[10px] leading-relaxed text-[var(--thread-card-muted,var(--color-text-muted))]"
        >
          <span className="font-medium">{closedHead}</span>
          {closedWhy ? `: ${closedWhy}` : null}
        </div>
      )}
      {status === 'answered' && answeredBy && (
        <div
          data-testid="thread-choice-answered-by"
          className="text-[10px] text-[var(--thread-card-muted,var(--color-text-muted))]"
        >
          answered by {answeredBy}
        </div>
      )}
      {allowCustom && pending && !optimistic && (
        <div className="mt-0.5 flex gap-2">
          <input
            data-testid="thread-choice-custom"
            value={custom}
            onChange={(e) => setCustom(e.target.value)}
            placeholder="Custom…"
            className="flex-1 bg-transparent text-[12px] text-[var(--thread-card-text,var(--color-text-primary))] outline-none border border-[var(--thread-card-border,var(--color-border))] px-2 py-1"
          />
          <button
            type="button"
            data-testid="thread-choice-custom-submit"
            disabled={!custom.trim()}
            onClick={() => pick(custom.trim())}
            className="px-2 py-1 text-[11px] border border-[var(--thread-card-border,var(--color-border))]"
          >
            Send
          </button>
        </div>
      )}
      {pending && onDismiss && !optimistic ? (
        <CardDismiss onDismiss={onDismiss} aside={expiryLine} />
      ) : (
        expiryLine
      )}
    </div>
  )
}
