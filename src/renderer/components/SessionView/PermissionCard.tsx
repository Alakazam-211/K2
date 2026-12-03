// Permission cards v1 (prd-agent-settings-cards-v1 rev 3.1 §4.3–§4.5, §8):
// the desktop Thread's `PermissionCard` and `PermissionBatchCard`, drawn
// from the daemon's `cards=2` view (`permissionCardView.ts`). ChoiceCard
// routes here; the Garden sheet (ZenPermissionSheet) draws the same card.
//
// The look is ChoiceCard's: the `--thread-card-*` tokens, the square
// Style's chamfers, 11px chips and 10px muted lines, so a permission card
// sits in the Thread like any other card in both themes.
//
// What the person sees depends only on the view the daemon wrote for them:
//   - `approve` (at the floor): K2's headline, values, what it does, how
//     long, "<agent> says:", the notes, who it was asked for, Allow / Deny
//     (Deny takes an optional reason; a confirm action says so and runs the
//     same confirm Settings does), "Already on" with Close, and after an
//     approval "Turn off again" for 7 days.
//   - `wait` (below the floor): the waiting text (you can keep working with
//     the agent) and a note box for the owner or admin. No buttons.
// Every state line is the phone contract's (§17.2.4). The daemon re-checks
// the floor and the confirm at the click; nothing here decides who may.
//
// Optimistic answers (0.46.20): a click shows the choice at
// once (its button marked, the rest locked, "Sending…"); it stays when the
// daemon takes it ("Sent", until the card's own state line replaces it) and
// rolls back with the daemon's words when it refuses.

import { SitePinForm } from '@/components/WorkspacePanel/SitePinForm'
import { GitAccessSetupForm } from './GitAccessSetupForm'
import { WorkspaceApiKeyForm } from './WorkspaceApiKeyForm'
import { JoinApproveMachines, JOIN_APPROVE_ACTION } from './JoinApproveMachines'
import type { ServerScope } from '@/kessel/server-scope'
import { useCallback, useState, type CSSProperties, type JSX, type ReactNode } from 'react'
import { ConfirmStep } from '@/components/Settings/sections/DataSourceConfirm'
import { AGENT_ACCESS_CONFIRM_ACTION } from '@/lib/presence-confirm'
import { CHAMFER_CUT, chamferCutFor, chamferVars } from '@/components/Thread/chamfer'
import { cardExpiryLabel } from './overlayThread'
import { PermissionReveal } from './PermissionReveal'
import { CardDismiss } from './CardDismiss'
import { CardAnswerOnServer, cardStepBlocked } from './CardAnswerOnServer'
import {
  CARD_CONTROL_CORNER,
  CARD_CONTROL_RADIUS,
  CARD_DANGER_TEXT,
  CARD_EDGE,
  CARD_FILL,
  CARD_LINK,
  CARD_MUTED,
  CARD_OK_TEXT,
  CARD_RADIUS,
  CARD_TEXT,
  CARD_TEXT2,
  CARD_WARN_TEXT,
  CardButton,
  CardField,
} from './cardControls'
import {
  POSTAL_PAIR_ACCEPT_ACTION,
  POSTAL_PAIR_LABEL,
  PostalPairCodeAnswer,
  PostalPairNote,
  postalPairWantsCode,
  usePostalPairFriend,
  withoutPostalNote,
  type PostalPairFriend,
} from './PostalPairCard'
import {
  allowButtonLabel,
  alwaysOptionOf,
  alwaysTurnsOnSwitch,
  APP_USERS_SWITCH_COVERS,
  approverWord,
  DENY_REASON_MAX,
  forYouSecret,
  noteProblem,
  PERMISSION_LABEL,
  permissionAgent,
  permissionErrorText,
  settingsSectionFor,
  stateLine,
  stateTone,
  waitingLine,
  type PermissionAnswer,
  type PermissionBatchView,
  type PermissionCardActions,
  type PermissionCardView,
  type PermissionItem,
  type PermissionViewer,
  type RevealedSecret,
  type RevealMode,
} from './permissionCardView'
import { PRODUCT_NAME } from '@/lib/brand'
import type { ServerScope } from '@/kessel/server-scope'
import { Tag, type TagTone } from '@/components/ui'

const EDGE = CARD_EDGE
const FILL = CARD_FILL
const TEXT = CARD_TEXT
const TEXT2 = CARD_TEXT2
const MUTED = CARD_MUTED
// Words in a colour: each its Style's text grade (4.5:1 on the card).
const WARN = CARD_WARN_TEXT
const OK = CARD_OK_TEXT
const DANGER = CARD_DANGER_TEXT
const RADIUS = CARD_RADIUS

const TONE: Record<'ok' | 'danger' | 'muted', string> = { ok: OK, danger: DANGER, muted: MUTED }

/** The card's box: ChoiceCard's frame. */
function CardFrame({ testId, children, attrs }: { testId: string; children: ReactNode; attrs: Record<string, string> }): JSX.Element {
  return (
    <div
      role="group"
      aria-label="Permission request"
      data-testid={testId}
      data-chamfer=""
      {...attrs}
      style={chamferVars({ cut: CHAMFER_CUT.surface, fill: FILL, edge: EDGE, border: 1 })}
      className={`mt-1 w-full box-border flex flex-col gap-1.5 ${RADIUS} border border-[var(--thread-card-border,var(--color-border))] bg-[var(--thread-card-bg,var(--color-bg))] px-2 py-1.5 text-[11px]`}
    >
      {children}
    </div>
  )
}

/** A card step this room can't send to its server: "Answer this on B"
 *  with Open B; Deny still goes (`thread/answer` is a room write). */
function OnServerAnswer({
  scope,
  locked,
  denyLabel,
  onDeny,
  chosen,
  error,
}: {
  scope: ServerScope
  locked: boolean
  denyLabel: string
  onDeny: () => void
  chosen: Chosen | null
  error: string | null
}): JSX.Element {
  return (
    <div className="flex flex-col gap-1">
      <CardAnswerOnServer scope={scope} />
      {cardStepBlocked(scope, 'thread/answer') ? null : (
        <div className="flex flex-wrap gap-1.5">
          <CardButton label={denyLabel} testId="permission-deny" disabled={locked} onClick={onDeny} />
        </div>
      )}
      <ChosenLine chosen={chosen} />
      <ErrorLine text={error} />
    </div>
  )
}

function Muted({ children, testId, style }: { children: ReactNode; testId?: string; style?: CSSProperties }): JSX.Element {
  return (
    <div data-testid={testId} className="text-[10px]" style={{ color: MUTED, ...style }}>
      {children}
    </div>
  )
}

/** The card's last row: its time frame, and Dismiss beside it when given. */
function CardFooter({ expiry, onDismiss }: { expiry: string | null; onDismiss?: (reason?: string) => unknown }): JSX.Element | null {
  const line = expiry ? <Muted testId="permission-expiry">{expiry}</Muted> : null
  return onDismiss ? <CardDismiss onDismiss={onDismiss} aside={line} /> : line
}

/** A tag or chip's box: the control's corner (cut in the square Style). */
function chipBox(edge: string): CSSProperties {
  return { ...chamferVars({ cut: chamferCutFor(18), fill: FILL, edge, border: 1 }), border: `1px solid ${edge}` }
}

/** A tag in the card's header, as the shared Tag (as written): its ink and
 *  edge from the card's tokens (a Garden's palette too), its corner the card
 *  controls' (cut in the square Style by the Thread's chamfer), so every tag
 *  in a header has one height, size, padding and centre. */
function CardTag({ tone, ink, testId, direction, children }: { tone: TagTone; ink: string; testId: string; direction?: string; children: ReactNode }): JSX.Element {
  const edge = `color-mix(in srgb, ${ink} 45%, ${FILL})`
  const tokens = { '--k2-tag-ink': ink, '--k2-tag-edge': edge, borderRadius: CARD_CONTROL_CORNER }
  return (
    <Tag
      tone={tone}
      data-case="as-written"
      data-testid={testId}
      data-direction={direction}
      data-chamfer=""
      style={{ ...chipBox(edge), ...tokens } as CSSProperties}
    >
      {children}
    </Tag>
  )
}

/** "Loosens access" (warn) or "Tightens access" (ok). */
function DirectionTag({ direction }: { direction: 'loosen' | 'tighten' }): JSX.Element {
  const loosen = direction === 'loosen'
  return (
    <CardTag tone={loosen ? 'warn' : 'ok'} ink={loosen ? WARN : OK} testId="permission-direction" direction={direction}>
      {loosen ? 'Loosens access' : 'Tightens access'}
    </CardTag>
  )
}

/** A word tag in a card's header ("Admin", "Sample card"): neutral, so the
 *  word says it and never colour alone. */
export function CardWordTag({ label, testId }: { label: string; testId: string }): JSX.Element {
  return (
    <CardTag tone="neutral" ink={TEXT2} testId={testId}>
      {label}
    </CardTag>
  )
}

/** The request's facts: headline, setting · scope · how long, values, what it does. */
function ItemFacts({
  item,
  headline = true,
  postal,
  joinScope = null,
}: {
  item: PermissionItem
  headline?: boolean
  postal?: PostalPairFriend | null
  /** A join approval the viewer may answer: its machines can be renamed. */
  joinScope?: ServerScope | null
}): JSX.Element {
  const meta = [item.setting, item.scope, item.duration].filter(Boolean).join(' · ')
  // A compute join approval: each machine on its own rows (name, the
  // hostname it reported, what it says), not as chips.
  const isJoin = item.action === JOIN_APPROVE_ACTION
  const chips = isJoin ? item.values.filter((v) => v.key === 'workspace') : item.values
  // A Postal friend request: its note on its own line, never the raw
  // request chips (workspace, id, pairing).
  const isPostal = item.action === POSTAL_PAIR_ACCEPT_ACTION
  const consequences = isPostal && postal?.note ? withoutPostalNote(item.consequences) : item.consequences
  return (
    <>
      {headline && (
        <div data-testid="permission-headline" className="text-[12px] font-medium" style={{ color: TEXT }}>
          {item.whatChanges || item.setting}
        </div>
      )}
      {meta && <Muted testId="permission-meta">{meta}</Muted>}
      {!isPostal && chips.length > 0 && (
        <div data-testid="permission-values" className="flex flex-wrap gap-1">
          {chips.map((v) => (
            <span
              key={`${v.key}=${v.value}`}
              data-chamfer=""
              className={`px-1.5 font-mono text-[10px] ${CARD_CONTROL_RADIUS}`}
              style={{ ...chipBox(EDGE), color: TEXT2 }}
            >
              {v.key}: {v.value}
            </span>
          ))}
        </div>
      )}
      {consequences && (
        <div data-testid="permission-consequences" style={{ color: TEXT2 }}>
          {consequences}
        </div>
      )}
      {isJoin && <JoinApproveMachines item={item} scope={joinScope} />}
      {isPostal && <PostalPairNote friend={postal ?? null} />}
    </>
  )
}

/** "<agent> says: …", the agent's words, labelled as theirs. */
function WhyLine({ item }: { item: PermissionItem }): JSX.Element | null {
  if (!item.why) return null
  return (
    <div data-testid="permission-why" style={{ color: TEXT2 }}>
      <span style={{ color: MUTED }}>{item.why.by} says: </span>
      {item.why.text}
    </div>
  )
}

/** Notes from people who wait, as approvers see them. */
function NotesList({ item }: { item: PermissionItem }): JSX.Element | null {
  if (item.notes.length === 0) return null
  return (
    <div data-testid="permission-notes" className="flex flex-col gap-0.5">
      {item.notes.map((n) => (
        <div key={`${n.by}-${n.at}`} data-testid="permission-note" style={{ color: TEXT2 }}>
          <span className="font-semibold" style={{ color: TEXT }}>
            {n.by}
          </span>{' '}
          <span style={{ color: MUTED }}>({n.role})</span>: {n.text}
        </div>
      ))}
    </div>
  )
}

/** One line for an error the daemon sent back. */
function ErrorLine({ text }: { text: string | null }): JSX.Element | null {
  if (!text) return null
  return (
    <div role="alert" data-testid="permission-error" className="text-[10px]" style={{ color: DANGER }}>
      {text}
    </div>
  )
}

/** A click shown before the daemon's doc says so (0.46.20). */
type Chosen = { answer: string; label: string; phase: 'sending' | 'sent' }

/** "Allow · Sending…", then "Allow · Sent", under a card's buttons. */
function ChosenLine({ chosen }: { chosen: Chosen | null }): JSX.Element | null {
  if (!chosen) return null
  return (
    <div data-testid="permission-chosen" data-answer={chosen.answer} data-phase={chosen.phase} className="text-[10px]" style={{ color: MUTED }}>
      {chosen.label} · {chosen.phase === 'sending' ? 'Sending…' : 'Sent'}
    </div>
  )
}

/** The note box for people below the floor (§4.3, §17.5). */
export function PermissionNoteBox({
  item,
  onNote,
}: {
  item: PermissionItem
  onNote: (text: string) => Promise<unknown>
}): JSX.Element {
  const mine = item.noteBox.mine ?? ''
  const [text, setText] = useState(mine)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [saved, setSaved] = useState(false)
  const trimmed = text.trim()
  const problem = noteProblem(trimmed, item.noteBox.max)
  const send = async (value: string): Promise<void> => {
    setBusy(true)
    setError(null)
    setSaved(false)
    try {
      await onNote(value)
      setSaved(true)
      if (value === '') setText('')
    } catch (e) {
      setError(permissionErrorText(e))
    } finally {
      setBusy(false)
    }
  }
  return (
    <div data-testid="permission-note-box" className="flex flex-col gap-1">
      <CardField
        testId="permission-note-input"
        aria-label={`Note for ${approverWord(item.approvers.floor)}`}
        value={text}
        maxLength={item.noteBox.max}
        onChange={(e) => {
          setText(e.target.value)
          setSaved(false)
        }}
        placeholder={`Leave a note for ${approverWord(item.approvers.floor)} (optional)`}
      />
      <div className="flex items-center gap-1.5">
        <CardButton
          label={mine ? 'Update note' : 'Send note'}
          testId="permission-note-send"
          disabled={busy || !trimmed || trimmed === mine || problem !== null}
          onClick={() => void send(trimmed)}
        />
        {mine && (
          <CardButton label="Remove note" testId="permission-note-remove" disabled={busy} onClick={() => void send('')} />
        )}
        {saved && <Muted testId="permission-note-saved">Sent to {approverWord(item.approvers.floor)}.</Muted>}
      </div>
      <ErrorLine text={problem && trimmed ? problem : error} />
    </div>
  )
}

type Step =
  | { kind: 'idle' }
  | { kind: 'deny' }
  | { kind: 'confirm'; answer: string }
  /** A "from now on" answer that turns a switch on: the person's presence
   *  confirm, after the card's own confirm (its token kept here) if any. */
  | { kind: 'presence'; answer: string; confirmToken?: string }
  | { kind: 'pin' }
  | { kind: 'git' }
  | { kind: 'apiKey' }

type CardConfirmAction =
  | 'app-approve'
  | 'node-admin'
  | 'vault-move'
  | 'chat-owner-handoff'
  | 'sew-rollback-data-loss'
  | 'vault-share-service'
  | 'apps-chat-key'
  | 'sew-space-governance'
  | 'sew-recording-enable'
  | 'apps-recording'
  | 'voice-recording-start-level'
  | 'voice-recording-dm'
  | 'vault-owner-confirm'
  | 'agent-access-on'
  /** 0.47.1: a `sudo.run` card (one root command, once; secretId = the request). */
  | 'sudo-run'

/** The password-reset card's Allow, by the mode the agent asked for. */
const REVEAL_ALLOW_LABEL: Record<RevealMode, string> = {
  password: 'Allow: show me a password',
  link: 'Allow: show me a link',
  email: 'Allow: email them a link',
  'join-link': 'Allow: show me the join line',
}

/** K2's card for putting a site behind a PIN (`publish_cards`). */
const PUBLISH_PIN_ACTION = 'publish.pin'

/** This server's GitHub credential for compute git access (0.46.10). */
const GIT_ACCESS_SETUP_ACTION = 'compute.git-access-setup'

/** A workspace's own Anthropic API key (0.47.1, N6). */
const WORKSPACE_API_KEY_ACTION = 'workspace.api-key'

/** The vault confirm actions a permission card may ask for (§17.4). */
function confirmActionOf(action: string | undefined): CardConfirmAction | null {
  return action === 'app-approve' ||
    action === 'node-admin' ||
    action === 'vault-move' ||
    action === 'chat-owner-handoff' ||
    action === 'sew-rollback-data-loss' ||
    action === 'vault-share-service' ||
    action === 'apps-chat-key' ||
    action === 'sew-space-governance' ||
    action === 'sew-recording-enable' ||
    action === 'apps-recording' ||
    action === 'voice-recording-start-level' ||
    action === 'voice-recording-dm' ||
    action === 'vault-owner-confirm' ||
    action === 'agent-access-on' ||
    action === 'sudo-run'
    ? action
    : null
}

/** Allow / Deny (with its optional reason) / the confirm step, for one
 *  request: a whole card, or one batch item (`item` set). */
function AnswerControls({
  item,
  actions,
  batchItem,
  always,
  denyOnly = false,
  onReveal,
  postal,
}: {
  item: PermissionItem
  actions: PermissionCardActions
  batchItem: boolean
  /** A Postal friend request's friend row (PostalPairCard). */
  postal?: PostalPairFriend | null
  /** The "from now on" answer the daemon offers on this card, if any. */
  always?: string
  /** The daemon offers only Deny: there is nothing to allow. */
  denyOnly?: boolean
  /** A card that shows its approver a secret: hand it to the card. */
  onReveal?: (r: RevealedSecret) => void
}): JSX.Element {
  const [step, setStep] = useState<Step>({ kind: 'idle' })
  const [reason, setReason] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [chosen, setChosen] = useState<Chosen | null>(null)
  // In flight or taken: every button waits for the daemon's doc.
  const locked = busy || chosen !== null
  const confirm = item.proof.kind === 'confirm'
  const confirmAction = confirmActionOf(item.proof.action)
  // A Postal friend request reads in the Postal tab's words.
  const isPostal = item.action === POSTAL_PAIR_ACCEPT_ACTION
  const denyLabel = isPostal ? POSTAL_PAIR_LABEL.deny : PERMISSION_LABEL.deny
  const allowLabel = isPostal ? POSTAL_PAIR_LABEL.allow : allowButtonLabel(item.action, always)
  const send = async (a: PermissionAnswer): Promise<void> => {
    if (chosen) return
    const label = a.answer === PERMISSION_LABEL.allow ? allowLabel : a.answer === PERMISSION_LABEL.deny ? denyLabel : a.answer
    setBusy(true)
    setError(null)
    setChosen({ answer: a.answer, label, phase: 'sending' })
    try {
      const r = await actions.answer(batchItem ? { ...a, item: item.requestId } : a)
      const secret = forYouSecret(r)
      if (secret && onReveal) onReveal(secret)
      setStep({ kind: 'idle' })
      setChosen({ answer: a.answer, label, phase: 'sent' })
    } catch (e) {
      setChosen(null)
      setError(permissionErrorText(e))
    } finally {
      setBusy(false)
    }
  }
  const isChosen = (answer: string): boolean => chosen?.answer === answer
  if (step.kind === 'confirm' && actions.confirmScope && confirmAction && item.proof.secretId) {
    return (
      <div data-testid="permission-confirm-sheet" className="flex flex-col gap-1">
        <div style={{ color: TEXT2 }}>Confirm it’s you to allow this. It’s the same confirm Settings asks for.</div>
        {step.answer === PERMISSION_LABEL.always && (
          <div data-testid="permission-always-covers" style={{ color: TEXT2 }}>
            This also turns on “Let this agent manage its Apps’ users”: {APP_USERS_SWITCH_COVERS}
          </div>
        )}
        {step.answer === PERMISSION_LABEL.alwaysVaultSend && (
          <div data-testid="permission-always-covers" style={{ color: TEXT2 }}>
            This also lets it send these secrets to that agent itself from now on, without a card. Any other secret or agent
            still asks. Revoke it in Settings → Workspaces → this agent → Permissions → Secrets it may send to other servers.
          </div>
        )}
        <ConfirmStep
          scope={actions.confirmScope}
          action={confirmAction}
          secretId={item.proof.secretId}
          label={item.setting || item.action}
          onToken={(token) =>
            alwaysTurnsOnSwitch(step.answer)
              ? setStep({ kind: 'presence', answer: step.answer, confirmToken: token })
              : void send({ answer: step.answer, confirmToken: token })
          }
          onCancel={() => setStep({ kind: 'idle' })}
        />
        <ChosenLine chosen={chosen} />
        <ErrorLine text={error} />
      </div>
    )
  }
  if (step.kind === 'presence' && actions.confirmScope) {
    const first = step.confirmToken
    return (
      <div data-testid="permission-presence-sheet" className="flex flex-col gap-1">
        <div style={{ color: TEXT2 }}>
          Confirm it’s you to turn this switch on for the agent. It’s the same confirm Settings asks for.
        </div>
        <ConfirmStep
          scope={actions.confirmScope}
          action={AGENT_ACCESS_CONFIRM_ACTION}
          secretId={item.requestId}
          label={item.setting || item.action}
          onToken={(token) => void send({ answer: step.answer, ...(first ? { confirmToken: first } : {}), alwaysConfirmToken: token })}
          onCancel={() => setStep({ kind: 'idle' })}
        />
        <ChosenLine chosen={chosen} />
        <ErrorLine text={error} />
      </div>
    )
  }
  if (step.kind === 'deny') {
    return (
      <div data-testid="permission-deny-box" className="flex flex-col gap-1">
        <CardField
          testId="permission-deny-reason"
          aria-label="Why (optional)"
          value={reason}
          maxLength={DENY_REASON_MAX}
          onChange={(e) => setReason(e.target.value.replace(/[\r\n]+/g, ' '))}
          placeholder="Why? (optional; the agent sees it)"
        />
        <div className="flex gap-1.5">
          <CardButton
            label={denyLabel}
            testId="permission-deny-send"
            danger
            chosen={isChosen(PERMISSION_LABEL.deny)}
            disabled={locked}
            onClick={() => void send({ answer: PERMISSION_LABEL.deny, ...(reason.trim() ? { reason: reason.trim() } : {}) })}
          />
          <CardButton label="Back" testId="permission-deny-back" disabled={locked} onClick={() => setStep({ kind: 'idle' })} />
        </div>
        <ChosenLine chosen={chosen} />
        <ErrorLine text={error} />
      </div>
    )
  }
  const canConfirmHere = !!actions.confirmScope && !!confirmAction && !!item.proof.secretId
  const alwaysPresence = alwaysTurnsOnSwitch(always)
  // `publish.pin` (PV-7): Allow opens K2's own form. The PIN goes straight to
  // the route as this person; only then does the card close, so it never
  // passes through the card, the Thread or the agent.
  if (item.action === PUBLISH_PIN_ACTION && actions.confirmScope) {
    const site = item.values.find((v) => v.key === 'label')?.value ?? ''
    // A Home room on another server doesn't send a site's visibility
    // (server management): the PIN is set on that server itself.
    if (cardStepBlocked(actions.confirmScope, 'publish/visibility')) {
      return (
        <OnServerAnswer scope={actions.confirmScope} locked={locked} denyLabel={denyLabel} onDeny={() => setStep({ kind: 'deny' })} chosen={chosen} error={error} />
      )
    }
    if (step.kind === 'pin') {
      return (
        <div className="flex flex-col gap-1">
          <SitePinForm
            scope={actions.confirmScope}
            label={site}
            onDone={() => void send({ answer: PERMISSION_LABEL.allow })}
            onCancel={() => setStep({ kind: 'idle' })}
          />
          <ChosenLine chosen={chosen} />
        <ErrorLine text={error} />
        </div>
      )
    }
    return (
      <div className="flex flex-col gap-1">
        <div className="flex flex-wrap gap-1.5">
          <CardButton label="Set a PIN" testId="permission-allow" primary disabled={locked} onClick={() => setStep({ kind: 'pin' })} />
          <CardButton label={PERMISSION_LABEL.deny} testId="permission-deny" disabled={locked} onClick={() => setStep({ kind: 'deny' })} />
        </div>
        <Muted testId="permission-pin-note">You type the PIN into {PRODUCT_NAME}'s form. The agent never sees it.</Muted>
        <ChosenLine chosen={chosen} />
        <ErrorLine text={error} />
      </div>
    )
  }
  // `compute.git-access-setup` (0.46.10): the same pattern for this server's
  // GitHub credential. "Set up GitHub access" opens K2's own form, which
  // posts the App key or token straight to the setup route as this person
  // (into the vault); only then is Allow sent, so the value never passes
  // through the card, the Thread or the agent.
  if (item.action === GIT_ACCESS_SETUP_ACTION && actions.confirmScope) {
    // The credential goes into that server's vault: set up on that server.
    if (cardStepBlocked(actions.confirmScope, 'compute/git-access/setup')) {
      return (
        <OnServerAnswer scope={actions.confirmScope} locked={locked} denyLabel={denyLabel} onDeny={() => setStep({ kind: 'deny' })} chosen={chosen} error={error} />
      )
    }
    if (step.kind === 'git') {
      return (
        <div className="flex flex-col gap-1">
          <GitAccessSetupForm
            scope={actions.confirmScope}
            onDone={() => void send({ answer: PERMISSION_LABEL.allow })}
            onCancel={() => setStep({ kind: 'idle' })}
          />
          <ChosenLine chosen={chosen} />
        <ErrorLine text={error} />
        </div>
      )
    }
    return (
      <div className="flex flex-col gap-1">
        <div className="flex flex-wrap gap-1.5">
          <CardButton label="Set up GitHub access" testId="permission-allow" primary disabled={locked} onClick={() => setStep({ kind: 'git' })} />
          <CardButton label={PERMISSION_LABEL.deny} testId="permission-deny" disabled={locked} onClick={() => setStep({ kind: 'deny' })} />
        </div>
        <Muted testId="permission-git-note">You enter the key or token in {PRODUCT_NAME}'s form. The agent never sees it.</Muted>
        <ChosenLine chosen={chosen} />
        <ErrorLine text={error} />
      </div>
    )
  }
  // `workspace.api-key` (0.47.1, N6): the same for the asking workspace's
  // Anthropic key. "Set the key" opens K2's own form, which posts it to the
  // key route as this person (into the vault); only then is Allow sent.
  if (item.action === WORKSPACE_API_KEY_ACTION && actions.confirmScope) {
    if (cardStepBlocked(actions.confirmScope, 'workspace/api-key')) {
      return (
        <OnServerAnswer scope={actions.confirmScope} locked={locked} denyLabel={denyLabel} onDeny={() => setStep({ kind: 'deny' })} chosen={chosen} error={error} />
      )
    }
    const workspace = item.values.find((v) => v.key === 'workspace')?.value ?? ''
    if (step.kind === 'apiKey') {
      return (
        <div className="flex flex-col gap-1">
          <WorkspaceApiKeyForm
            scope={actions.confirmScope}
            workspace={workspace}
            onDone={() => void send({ answer: PERMISSION_LABEL.allow })}
            onCancel={() => setStep({ kind: 'idle' })}
          />
          <ChosenLine chosen={chosen} />
          <ErrorLine text={error} />
        </div>
      )
    }
    return (
      <div className="flex flex-col gap-1">
        <div className="flex flex-wrap gap-1.5">
          <CardButton label="Set the key" testId="permission-allow" primary disabled={locked} onClick={() => setStep({ kind: 'apiKey' })} />
          <CardButton label={PERMISSION_LABEL.deny} testId="permission-deny" disabled={locked} onClick={() => setStep({ kind: 'deny' })} />
        </div>
        <Muted testId="permission-api-key-note">You type the key into {PRODUCT_NAME}'s form. The agent never sees it.</Muted>
        <ChosenLine chosen={chosen} />
        <ErrorLine text={error} />
      </div>
    )
  }
  // `postal.pair.accept` with a pairing code (0.46.16): "Type their code"
  // opens K2's own form (PostalPairCard); only once the daemon took the code
  // is Allow sent. Neither code passes through the card, the Thread or the
  // agent.
  if (postalPairWantsCode(item) && actions.confirmScope) {
    // A room sends `postal/decide` (0.47.0); a view-only room doesn't.
    if (cardStepBlocked(actions.confirmScope, 'postal/decide')) {
      return (
        <OnServerAnswer scope={actions.confirmScope} locked={locked} denyLabel={denyLabel} onDeny={() => setStep({ kind: 'deny' })} chosen={chosen} error={error} />
      )
    }
    return (
      <div className="flex flex-col gap-1">
        <PostalPairCodeAnswer
          item={item}
          scope={actions.confirmScope}
          friend={postal ?? null}
          busy={locked}
          onAllow={() => void send({ answer: PERMISSION_LABEL.allow })}
          onDeny={() => setStep({ kind: 'deny' })}
        />
        <ChosenLine chosen={chosen} />
        <ErrorLine text={error} />
      </div>
    )
  }
  if (item.reveal && onReveal) {
    const mode = item.reveal.mode
    // Only a client that shows the secret says `reveal`; email needs none.
    const allowWith = (m: RevealMode): PermissionAnswer =>
      m === 'email' ? { answer: PERMISSION_LABEL.allow, mode: m } : { answer: PERMISSION_LABEL.allow, mode: m, reveal: true }
    return (
      <div className="flex flex-col gap-1">
        <div className="flex flex-wrap gap-1.5">
          <CardButton label={REVEAL_ALLOW_LABEL[mode]} testId="permission-allow" primary disabled={locked} onClick={() => void send(allowWith(mode))} />
          {item.reveal.emailOffered && mode !== 'email' && (
            <CardButton label="Email them a link instead" testId="permission-allow-email" disabled={locked} onClick={() => void send(allowWith('email'))} />
          )}
          <CardButton label={PERMISSION_LABEL.deny} testId="permission-deny" disabled={locked} onClick={() => setStep({ kind: 'deny' })} />
        </div>
        {mode !== 'email' && <Muted testId="permission-reveal-note">Shown here once, only to you. The agent never sees it.</Muted>}
        <ChosenLine chosen={chosen} />
        <ErrorLine text={error} />
      </div>
    )
  }
  return (
    <div className="flex flex-col gap-1">
      <div className="flex flex-wrap gap-1.5">
        {!denyOnly && (
          <CardButton
            label={confirm ? 'Allow (needs your confirm)' : allowLabel}
            testId="permission-allow"
            primary
            chosen={isChosen(PERMISSION_LABEL.allow)}
            disabled={locked || (confirm && !canConfirmHere)}
            onClick={() =>
              confirm ? setStep({ kind: 'confirm', answer: PERMISSION_LABEL.allow }) : void send({ answer: PERMISSION_LABEL.allow })
            }
          />
        )}
        {always && (
          <CardButton
            label={confirm || alwaysPresence ? `${always} (needs your confirm)` : always}
            testId="permission-always"
            chosen={isChosen(always)}
            disabled={locked || (confirm && !canConfirmHere) || (alwaysPresence && !actions.confirmScope)}
            onClick={() =>
              confirm
                ? setStep({ kind: 'confirm', answer: always })
                : alwaysPresence
                  ? setStep({ kind: 'presence', answer: always })
                  : void send({ answer: always })
            }
          />
        )}
        <CardButton label={denyLabel} testId="permission-deny" chosen={isChosen(PERMISSION_LABEL.deny)} disabled={locked} onClick={() => setStep({ kind: 'deny' })} />
      </div>
      {((confirm && !canConfirmHere) || (alwaysPresence && !actions.confirmScope)) && (
        <Muted testId="permission-confirm-elsewhere">Open the agent’s Thread to confirm this, or answer it on your phone.</Muted>
      )}
      <ChosenLine chosen={chosen} />
        <ErrorLine text={error} />
    </div>
  )
}

/** "Turn off again" on an approved standing grant (7 days, §4.4). */
function UndoButton({ label, onUndo }: { label: string; onUndo: () => Promise<unknown> }): JSX.Element {
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  return (
    <div className="flex flex-col gap-1">
      <div>
        <CardButton
          label={label}
          testId="permission-undo"
          disabled={busy}
          onClick={() => {
            setBusy(true)
            setError(null)
            onUndo()
              .catch((e: unknown) => setError(permissionErrorText(e)))
              .finally(() => setBusy(false))
          }}
        />
      </div>
      <ErrorLine text={error} />
    </div>
  )
}

/** "Close" on an "Already on" card: answers it as a no-op. */
function CloseButton({ onClose }: { onClose: () => Promise<unknown> }): JSX.Element {
  const [chosen, setChosen] = useState<Chosen | null>(null)
  const [error, setError] = useState<string | null>(null)
  const close = PERMISSION_LABEL.close
  return (
    <div className="flex flex-col gap-1">
      <div>
        <CardButton
          label={close}
          testId="permission-close"
          chosen={chosen !== null}
          disabled={chosen !== null}
          onClick={() => {
            setError(null)
            setChosen({ answer: close, label: close, phase: 'sending' })
            onClose().then(
              () => setChosen({ answer: close, label: close, phase: 'sent' }),
              (e: unknown) => {
                setChosen(null)
                setError(permissionErrorText(e))
              },
            )
          }}
        />
      </div>
      <ChosenLine chosen={chosen} />
      <ErrorLine text={error} />
    </div>
  )
}

/** The state line, coloured by its tone. */
function StateLine({ text, item }: { text: string; item: PermissionItem }): JSX.Element {
  return (
    <div data-testid="permission-state-line" className="font-medium" style={{ color: TONE[stateTone(item.state)] }}>
      {text}
    </div>
  )
}

/** Everything under the facts for one request: the buttons, the waiting
 *  text and note box, or the closed state with its result and undo. */
function ItemOutcome({
  item,
  viewer,
  agent,
  actions,
  resultMessage,
  nowSec,
  batchItem,
  offered = true,
  always,
  denyOnly = false,
  onReveal,
  postal,
}: {
  always?: string
  denyOnly?: boolean
  onReveal?: (r: RevealedSecret) => void
  postal?: PostalPairFriend | null
  item: PermissionItem
  viewer: PermissionViewer
  agent: string
  actions: PermissionCardActions | null
  resultMessage: string | null
  nowSec: number
  batchItem: boolean
  /** The daemon offers this viewer a label now (`choice.options`). */
  offered?: boolean
}): JSX.Element | null {
  const approver = viewer.mode === 'approve' && viewer.canAnswer
  const open = item.state === 'pending' || (item.state === 'already_done' && !item.answer)
  // A batch item's note and undo name the item (A2's routes take `item`).
  const forItem = batchItem ? item.requestId : undefined
  const note = actions?.note
  const undoFn = actions?.undo
  if (item.state === 'pending') {
    if (!approver) {
      return (
        <>
          <div data-testid="permission-waiting" style={{ color: TEXT2 }}>
            {waitingLine(item, viewer, agent)}
          </div>
          {!batchItem && <Muted testId="permission-approvers">Who can answer: {item.approvers.label}</Muted>}
          {item.noteBox.allowed && note && <PermissionNoteBox item={item} onNote={(text) => (forItem ? note(text, forItem) : note(text))} />}
        </>
      )
    }
    if (!offered) return null
    return actions ? (
      <AnswerControls item={item} actions={actions} batchItem={batchItem} always={always} denyOnly={denyOnly} onReveal={onReveal} postal={postal} />
    ) : (
      <Muted testId="permission-answer-elsewhere">Answer this in the agent’s Thread.</Muted>
    )
  }
  const line = stateLine(item, viewer, agent, resultMessage)
  const undo = item.undo && item.undo.until > nowSec && approver ? item.undo : null
  return (
    <>
      {line && <StateLine text={line} item={item} />}
      {item.state === 'denied' && item.answer?.reason && (
        <div data-testid="permission-deny-reason-shown" style={{ color: TEXT2 }}>
          “{item.answer.reason}”
        </div>
      )}
      {item.state === 'approved' && resultMessage && <Muted testId="permission-result">{resultMessage}</Muted>}
      {open && item.state === 'already_done' && approver && actions && offered && (
        <CloseButton onClose={() => actions.answer(batchItem ? { answer: PERMISSION_LABEL.close, item: item.requestId } : { answer: PERMISSION_LABEL.close })} />
      )}
      {undo && undoFn && <UndoButton label={undo.label} onUndo={() => (forItem ? undoFn(forItem) : undoFn())} />}
    </>
  )
}

function expiryOf(state: string, expiresAt: number | null, nowSec: number): string | null {
  if (state !== 'pending' && state !== 'already_done') return null
  return cardExpiryLabel(expiresAt, nowSec)
}

/** The "Open in Settings" link (approvers only). */
function SettingsLink({ item, actions }: { item: PermissionItem; actions: PermissionCardActions | null }): JSX.Element | null {
  const section = settingsSectionFor(item.settingsPage)
  if (!section || !actions?.openSettings) return null
  const open = actions.openSettings
  return (
    <button
      type="button"
      data-testid="permission-open-settings"
      onClick={() => open(section)}
      className="self-start text-[10px] underline-offset-2 hover:underline cursor-pointer"
      style={{ color: CARD_LINK, background: 'transparent', border: 0, padding: 0 }}
    >
      Open in Settings
    </button>
  )
}

export interface PermissionCardProps {
  view: PermissionCardView
  /** `action.result.message` once closed. */
  resultMessage: string | null
  /** The doc's sender (the agent's address), when `why` has no name. */
  from: string
  /** Absent: drawn read-only ("Answer this in the agent's Thread"). */
  actions: PermissionCardActions | null
  /** `choice.options`: the labels the daemon offers THIS viewer now (A3).
   *  Empty (a wait viewer, "applying"): no buttons, whatever the view says. */
  options?: { label: string }[]
  nowSec?: number
  /** 0.46.11: the card's Dismiss (ChoiceCard gives it to a person who may
   *  answer, while the card waits); drawn in the card's last row. */
  onDismiss?: (reason?: string) => unknown
  /** Two kinds of card (`card-tiers-v1`): an "Admin" tag in the header. */
  adminTag?: boolean
}

/** One permission request (`action.id = "permission"`). */
export function PermissionCard({ view, resultMessage, from, actions, options, nowSec, onDismiss, adminTag }: PermissionCardProps): JSX.Element {
  // The daemon draws the options per viewer; no label offered, no button.
  const offered = options === undefined || options.length > 0
  const now = nowSec ?? Math.floor(Date.now() / 1000)
  const agent = permissionAgent(view, from)
  const approver = view.viewer.mode === 'approve' && view.viewer.canAnswer
  // Open = still waiting on someone (an "Already on" card until its Close).
  const expiry = expiryOf(view.answer ? 'answered' : view.state, view.expiresAt, now)
  // A password or link this person allowed: in this card's state only.
  const [revealed, setRevealed] = useState<RevealedSecret | null>(null)
  const forget = useCallback(() => setRevealed(null), [])
  // A Postal friend request: its friend row, read as the person who answers.
  const postal = usePostalPairFriend(view, approver ? actions?.confirmScope : null)
  return (
    <CardFrame testId="permission-card" attrs={{ 'data-state': view.state, 'data-mode': view.viewer.mode }}>
      <div className="flex items-center gap-1.5">
        <span className="text-[10px] font-semibold uppercase tracking-wide" style={{ color: MUTED }}>
          Permission
        </span>
        {adminTag && <CardWordTag label="Admin" testId="permission-admin-tag" />}
        <DirectionTag direction={view.direction} />
        {view.state === 'already_done' && (
          <span data-testid="permission-already-on" className="text-[10px] font-medium" style={{ color: OK }}>
            Already on
          </span>
        )}
      </div>
      <ItemFacts item={view} postal={postal} joinScope={approver && view.state === 'pending' ? actions?.confirmScope ?? null : null} />
      <WhyLine item={view} />
      {approver && <NotesList item={view} />}
      {approver && view.askedFor && <Muted testId="permission-asked-for">Asked while working with {view.askedFor}</Muted>}
      <ItemOutcome
        item={view}
        viewer={view.viewer}
        agent={agent}
        actions={actions}
        resultMessage={resultMessage}
        nowSec={now}
        batchItem={false}
        offered={offered}
        always={alwaysOptionOf((options ?? []).map((o) => o.label))}
        denyOnly={options !== undefined && options.length > 0 && !options.some((o) => o.label === PERMISSION_LABEL.allow)}
        onReveal={view.reveal ? setRevealed : undefined}
        postal={postal}
      />
      {revealed && <PermissionReveal secret={revealed} onGone={forget} />}
      {approver && <SettingsLink item={view} actions={actions} />}
      <CardFooter expiry={expiry} onDismiss={onDismiss} />
    </CardFrame>
  )
}

export interface PermissionBatchCardProps {
  view: PermissionBatchView
  from: string
  actions: PermissionCardActions | null
  nowSec?: number
  /** 0.46.11: the card's Dismiss (ChoiceCard gives it to a person who may
   *  answer, while the card waits); drawn in the card's last row. */
  onDismiss?: (reason?: string) => unknown
  /** Two kinds of card (`card-tiers-v1`): an "Admin" tag in the header. */
  adminTag?: boolean
}

/** Several requests from one agent at once (`permission.batch`, §4.5). */
export function PermissionBatchCard({ view, from, actions, nowSec, onDismiss, adminTag }: PermissionBatchCardProps): JSX.Element {
  const now = nowSec ?? Math.floor(Date.now() / 1000)
  const [chosen, setChosen] = useState<Chosen | null>(null)
  const [error, setError] = useState<string | null>(null)
  const agent = view.items.find((i) => i.why)?.why?.by || from || 'The agent'
  const approver = view.viewer.mode === 'approve' && view.viewer.canAnswer
  const pending = view.items.filter((i) => i.state === 'pending')
  const busy = chosen !== null
  const all = async (answer: string): Promise<void> => {
    if (!actions || chosen) return
    setError(null)
    setChosen({ answer, label: answer, phase: 'sending' })
    try {
      await actions.answer({ answer })
      setChosen({ answer, label: answer, phase: 'sent' })
    } catch (e) {
      setChosen(null)
      setError(permissionErrorText(e))
    }
  }
  const expiry = expiryOf(view.state === 'pending' ? 'pending' : 'done', view.expiresAt, now)
  return (
    <CardFrame testId="permission-batch-card" attrs={{ 'data-state': view.state, 'data-mode': view.viewer.mode }}>
      <div className="flex items-center gap-1.5">
        <span className="text-[10px] font-semibold uppercase tracking-wide" style={{ color: MUTED }}>
          Permissions
        </span>
        {adminTag && <CardWordTag label="Admin" testId="permission-admin-tag" />}
      </div>
      <div data-testid="permission-batch-headline" className="text-[12px] font-medium" style={{ color: TEXT }}>
        {agent} asks for {view.items.length} permissions.
      </div>
      {approver && pending.length > 0 && actions && (
        <div className="flex flex-wrap gap-1.5">
          {view.viewer.canAnswerAll && (
            <CardButton
              label={`${PERMISSION_LABEL.allowAll} (${pending.length})`}
              testId="permission-allow-all"
              primary
              chosen={chosen?.answer === PERMISSION_LABEL.allowAll}
              disabled={busy}
              onClick={() => void all(PERMISSION_LABEL.allowAll)}
            />
          )}
          <CardButton
            label={PERMISSION_LABEL.denyAll}
            testId="permission-deny-all"
            chosen={chosen?.answer === PERMISSION_LABEL.denyAll}
            disabled={busy}
            onClick={() => void all(PERMISSION_LABEL.denyAll)}
          />
        </div>
      )}
      <ChosenLine chosen={chosen} />
      <ErrorLine text={error} />
      <div className="flex flex-col gap-1.5">
        {view.items.map((item) => (
          <div
            key={item.requestId}
            data-testid="permission-batch-item"
            data-request={item.requestId}
            data-state={item.state}
            className="flex flex-col gap-1 pt-1.5"
            style={{ borderTop: `1px solid ${EDGE}` }}
          >
            <div className="flex items-center gap-1.5">
              <DirectionTag direction={item.direction} />
              {item.proof.kind === 'confirm' && item.state === 'pending' && approver && (
                <Muted testId="permission-batch-confirm">needs your confirm</Muted>
              )}
            </div>
            <ItemFacts item={item} />
            <WhyLine item={item} />
            {approver && <NotesList item={item} />}
            <ItemOutcome
              item={item}
              viewer={view.viewer}
              agent={agent}
              actions={actions}
              resultMessage={null}
              nowSec={now}
              batchItem
            />
          </div>
        ))}
      </div>
      {!approver && <Muted testId="permission-approvers">Who can answer: {view.approvers.label}</Muted>}
      <CardFooter expiry={expiry} onDismiss={onDismiss} />
    </CardFrame>
  )
}
