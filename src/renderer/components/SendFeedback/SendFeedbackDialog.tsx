// Send feedback to K2 (prd-k2-product-feedback-v1 PF5–PF7, PF25–PF27).
//
// Two tabs on the WINDOW's server (PF6): Send (category, text, an opt-in
// contact email, the "what's sent" line, the diagnostics consent and its
// preview) and Sent (this person's submissions with their state, live by
// `product_feedback_status`; the owner and admins see everyone's). The
// daemon keeps, sends, retries and scrubs; this dialog only shows what it
// says and sends the person's choices.
//
// The makers' news (docs/product-feedback-replies-v1.md, 0.46.20): under
// each row, its status ("Fixed in 0.46.21") and the replies, status changes
// and answers the daemon lets this person read (the sender and the owner),
// oldest first; `https://` links only are clickable. Opening the tab marks
// the ones shown read (they stay marked new until the dialog closes). An
// open report has a reply box (the daemon sends the answer with the same
// proof as a report); a closed one has "Still happening", which starts a new
// feedback that `follows` it.
//
// Diagnostics: nothing is collected until the box is ticked (or the box
// starts ticked because this person asked K2 to remember it). The preview
// is exactly what is sent: each section can be left out and lines deleted
// (only deleted: the daemon refuses anything else), and send names the
// preview by its draft id, so the daemon never collects again.

import { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { Button, Callout, Checkbox, DialogCloseButton, DialogFrame, DialogScrim, Input, Segmented } from '@/components/ui'
import { primaryScope } from '@/kessel/server-scope'
import { isWebClient } from '@/lib/is-web'
import {
  ASK_AGENT_HINT,
  CATEGORIES,
  CONTACT_ADDRESS,
  DIAGNOSTICS_HINT,
  DIAGNOSTICS_LABEL,
  MAX_REPLY_BYTES,
  MAX_TEXT_BYTES,
  PRODUCT_FEEDBACK_FEATURE,
  PRODUCT_FEEDBACK_REPLIES_FEATURE,
  REMEMBER_LABEL,
  SEND_FEEDBACK_LABEL,
  WHATS_SENT_LINE,
  YOUR_FEEDBACK_LABEL,
  cancelSent,
  collectDiagnostics,
  feedbackAsText,
  fetchFeedbackSettings,
  fetchReplies,
  linkify,
  markRepliesRead,
  listSent,
  onlyDeletesLines,
  refusalMessage,
  retrySent,
  saveFeedbackSettings,
  sendFeedback,
  sendReply,
  stateChip,
  ticketChip,
  utf8Bytes,
  type DiagnosticsDraft,
  type FeedbackCategory,
  type FeedbackAnswer,
  type FeedbackReply,
  type FeedbackSettings,
  type ReplyTicket,
  type SentItem,
} from '@/lib/product-feedback'
import { openExternalLink } from '@/lib/open-external-link'
import { onProductFeedbackStatus } from '@/stores/session-events'
import { useFeedbackRepliesStore } from '@/stores/feedback-replies'
import { useSendFeedbackStore, type SendFeedbackTab } from '@/stores/send-feedback'
import { COMPANY_NAME, PRODUCT_NAME } from '@/lib/brand'

async function appVersion(): Promise<string | null> {
  try {
    const { getVersion } = await import('@tauri-apps/api/app')
    return await getVersion()
  } catch {
    return null
  }
}

const TONE_CLASS: Record<'muted' | 'ok' | 'warn' | 'error', string> = {
  muted: 'text-[var(--color-text-muted)] border-[var(--color-border)]',
  ok: 'text-[var(--color-status-ok-soft)] border-[color-mix(in_oklab,var(--color-status-ok)_40%,transparent)]',
  warn: 'text-[var(--color-status-warn-amber-soft)] border-[color-mix(in_oklab,var(--color-status-warn)_40%,transparent)]',
  error: 'text-[var(--color-status-error-soft)] border-[color-mix(in_oklab,var(--color-status-error)_40%,transparent)]',
}

const TEXTAREA_CLASS =
  'w-full resize-y bg-[var(--color-bg)] text-xs text-[var(--color-text-primary)] px-2 py-1.5 border border-[var(--color-border)] rounded-[var(--radius-field-multiline)] outline-none focus:border-[var(--color-accent)]'

export default function SendFeedbackDialog(): React.JSX.Element {
  const scope = useMemo(() => primaryScope(), [])
  const tab = useSendFeedbackStore((s) => s.tab)
  const setTab = useSendFeedbackStore((s) => s.setTab)
  const close = useSendFeedbackStore((s) => s.close)
  const openedFrom = useSendFeedbackStore((s) => s.openedFrom)
  const supported = scope.serverSupports(PRODUCT_FEEDBACK_FEATURE)
  const repliesOn = supported && scope.serverSupports(PRODUCT_FEEDBACK_REPLIES_FEATURE)
  const web = isWebClient()

  const [settings, setSettings] = useState<FeedbackSettings | null>(null)
  const [settingsError, setSettingsError] = useState<string | null>(null)
  const [version, setVersion] = useState<string | null>(null)

  // The form.
  const [category, setCategory] = useState<FeedbackCategory>('bug')
  const [text, setText] = useState(() => useSendFeedbackStore.getState().startText)
  const [contactOn, setContactOn] = useState(false)
  const [email, setEmail] = useState('')
  const [diagOn, setDiagOn] = useState(false)
  const [draft, setDraft] = useState<DiagnosticsDraft | null>(null)
  const [collecting, setCollecting] = useState(false)
  const [diagError, setDiagError] = useState<string | null>(null)
  const [previewOpen, setPreviewOpen] = useState(false)
  const [dropped, setDropped] = useState<Set<string>>(new Set())
  const [edited, setEdited] = useState<Record<string, string>>({})
  const [sending, setSending] = useState(false)
  const [sendError, setSendError] = useState<string | null>(null)
  const [sentNote, setSentNote] = useState<string | null>(null)
  const [copied, setCopied] = useState(false)

  // The Sent tab.
  const [items, setItems] = useState<SentItem[] | null>(null)
  const [allRows, setAllRows] = useState(false)
  const [listError, setListError] = useState<string | null>(null)

  // K2's replies, and the ones that were unread when shown (they stay
  // marked new until the dialog closes, after the server marks them read).
  const [tickets, setTickets] = useState<ReplyTicket[]>([])
  const [blockedNote, setBlockedNote] = useState<string | null>(null)
  const [fresh, setFresh] = useState<Set<string>>(new Set())
  const setUnreadBadge = useFeedbackRepliesStore((s) => s.setUnread)
  // "Still happening": the ticket the next send follows.
  const [follows, setFollows] = useState<ReplyTicket | null>(null)

  const sendingRef = useRef(false)

  useEffect(() => {
    void appVersion().then(setVersion)
  }, [])

  const loadSettings = useCallback(async () => {
    if (!supported) return
    try {
      const s = await fetchFeedbackSettings(scope)
      setSettings(s)
      setSettingsError(null)
      // PF27: start ticked only when this person asked to be remembered.
      if (s.rememberDiagnostics === true) setDiagOn(true)
    } catch (e) {
      setSettingsError(refusalMessage(e))
    }
  }, [scope, supported])

  const loadSent = useCallback(async () => {
    if (!supported) return
    try {
      const r = await listSent(scope)
      setItems(r.items)
      setAllRows(r.all)
      setListError(null)
    } catch (e) {
      setListError(refusalMessage(e))
    }
  }, [scope, supported])

  const loadReplies = useCallback(async () => {
    if (!repliesOn) return
    try {
      const r = await fetchReplies(scope)
      setTickets(r.tickets)
      setBlockedNote(r.blockedMessage)
      setUnreadBadge(r.unread)
    } catch (e) {
      setListError(refusalMessage(e))
    }
  }, [scope, repliesOn, setUnreadBadge])

  useEffect(() => {
    void loadSettings()
    void loadSent()
    void loadReplies()
    if (!supported) return
    // One subscription: a row changed, or K2 replied to one.
    const off = onProductFeedbackStatus(scope, () => {
      void loadSent()
      void loadReplies()
    })
    return off
  }, [scope, supported, loadSettings, loadSent, loadReplies])

  // Shown is read: the unread replies on the open tab are marked read.
  useEffect(() => {
    if (tab !== 'sent' || !repliesOn) return
    const ids = tickets.flatMap((t) => t.replies.filter((r) => r.unread).map((r) => r.replyId))
    if (ids.length === 0) return
    setFresh((f) => new Set([...f, ...ids]))
    markRepliesRead(scope, ids)
      .then((left) => setUnreadBadge(left))
      .then(() => loadReplies())
      .catch((e) => setListError(refusalMessage(e)))
  }, [tab, repliesOn, tickets, scope, setUnreadBadge, loadReplies])

  // Collect once the box is ticked (PF25): the daemon gathers and scrubs.
  useEffect(() => {
    // A failed collection waits for the person to tick the box again.
    if (!diagOn || draft || collecting || diagError || !supported) return
    setCollecting(true)
    setDiagError(null)
    collectDiagnostics(scope, {
      client: web ? 'web' : 'desktop',
      page: openedFrom,
      k2Version: version,
      includeClientFaults: !web && !scope.isRemote,
    })
      .then((d) => setDraft(d))
      .catch((e) => setDiagError(refusalMessage(e)))
      .finally(() => setCollecting(false))
  }, [diagOn, draft, collecting, diagError, supported, scope, web, openedFrom, version])

  const bytes = utf8Bytes(text)
  const tooLong = bytes > MAX_TEXT_BYTES
  const canSend = supported && settings?.canSend === true
  const editErrors = useMemo(() => {
    if (!draft) return {}
    const out: Record<string, boolean> = {}
    for (const s of draft.sections) {
      const e = edited[s.id]
      if (e !== undefined && !onlyDeletesLines(s.text, e)) out[s.id] = true
    }
    return out
  }, [draft, edited])
  const editBlocked = Object.keys(editErrors).length > 0
  const emailOk = !contactOn || /^[^\s@,;]+@[^\s@,;]+\.[^\s@,;]+$/.test(email.trim())
  const readyToSend =
    canSend && !sending && text.trim() !== '' && !tooLong && emailOk && (!diagOn || (draft !== null && !editBlocked))

  const unavailableLine = !supported
    ? `This server's ${PRODUCT_NAME} is older than Send feedback. Copy your text and email ${CONTACT_ADDRESS}.`
    : settings && !settings.canSend
      ? settings.message ?? `This server can't send feedback now. Copy your text and email ${CONTACT_ADDRESS}.`
      : null
  // A send that is saved and waits (0.47.6: no Connect pairing yet) says
  // why; the service's own state otherwise.
  const serviceLine =
    settings?.canSend && settings.why && settings.message
      ? settings.message
      : settings?.canSend && (settings.service.state === 'unreachable' || settings.service.state === 'paused' || settings.service.state === 'limited')
        ? settings.service.message
        : null

  const toggleRemember = async (on: boolean): Promise<void> => {
    try {
      setSettings(await saveFeedbackSettings(scope, { rememberDiagnostics: on }))
    } catch (e) {
      setDiagError(refusalMessage(e))
    }
  }

  const copyAsText = async (): Promise<void> => {
    try {
      await navigator.clipboard.writeText(feedbackAsText({ category, text, k2Version: version }))
      setCopied(true)
    } catch {
      setSendError(`Couldn't copy. Select your text and copy it, then email ${CONTACT_ADDRESS}.`)
    }
  }

  const submit = async (): Promise<void> => {
    if (!readyToSend) return
    sendingRef.current = true
    setSending(true)
    setSendError(null)
    try {
      const drop = draft ? draft.sections.filter((s) => dropped.has(s.id)).map((s) => s.id) : []
      const keptEdits: Record<string, string> = {}
      for (const [id, t] of Object.entries(edited)) if (!dropped.has(id)) keptEdits[id] = t
      const saved = await sendFeedback(scope, {
        category,
        text,
        contactEmail: contactOn ? email.trim() : null,
        client: web ? 'web' : 'desktop',
        k2Version: version,
        locale: typeof navigator !== 'undefined' ? navigator.language : null,
        diagnostics: diagOn && draft ? { draftId: draft.draftId, drop, edited: keptEdits } : null,
        follows: repliesOn && follows ? follows.ticketId : null,
      })
      setFollows(null)
      setText('')
      setDraft(null)
      setDropped(new Set())
      setEdited({})
      setPreviewOpen(false)
      setDiagOn(settings?.rememberDiagnostics === true)
      // Held (no Connect pairing yet): the daemon's own line says why it waits.
      setSentNote(
        saved.held && saved.message
          ? `Thank you. ${saved.message}`
          : `Thank you. Your feedback is saved on this server and sends to ${COMPANY_NAME} as soon as it can.`,
      )
      void loadSent()
      setTab('sent')
    } catch (e) {
      setSendError(refusalMessage(e))
    } finally {
      sendingRef.current = false
      setSending(false)
    }
  }

  const dismiss = (): void => {
    if (!sendingRef.current) close()
  }

  return (
    <>
      <DialogScrim data-testid="send-feedback-scrim" />
      {/* Esc, the × and a press outside dismiss it (not while sending). */}
      <DialogFrame
        asked
        data-testid="send-feedback-dialog"
        role="dialog"
        aria-label={SEND_FEEDBACK_LABEL}
        onCancel={dismiss}
        closeButton="inline"
        style={{
          width: 560,
          // In the window at any app zoom (globals.css --k2-vw / --k2-vh).
          maxWidth: 'calc(var(--k2-vw) - 48px)',
          maxHeight: 'calc(var(--k2-vh) - 96px)',
          display: 'flex',
          flexDirection: 'column',
        }}
      >
        <div className="flex items-center gap-3 px-4 py-3 border-b border-[var(--color-border)]">
          <div className="text-sm font-semibold text-[var(--color-text-primary)] truncate">{SEND_FEEDBACK_LABEL}</div>
          <Segmented<SendFeedbackTab>
            aria-label={`Send or ${YOUR_FEEDBACK_LABEL}`}
            data-testid="send-feedback-tabs"
            value={tab}
            onChange={setTab}
            options={[
              { value: 'send', label: 'Send' },
              { value: 'sent', label: unreadCount(tickets) > 0 ? `${YOUR_FEEDBACK_LABEL} (${unreadCount(tickets)})` : YOUR_FEEDBACK_LABEL },
            ]}
          />
          <DialogCloseButton className="ml-auto -mr-2" onClick={dismiss} />
        </div>

        {tab === 'send' ? (
          <div className="px-4 py-3 flex flex-col gap-3 min-h-0 overflow-y-auto" data-testid="send-feedback-form">
            {settings?.agents === true ? (
              <p className="type-hint text-[var(--color-text-muted)]" data-testid="send-feedback-ask-agent">
                {ASK_AGENT_HINT}
              </p>
            ) : null}
            {unavailableLine ? (
              <Callout tone="warn" data-testid="send-feedback-unavailable">
                <div>{unavailableLine}</div>
                <div className="mt-2 flex items-center gap-2">
                  <Button size="sm" onClick={() => void copyAsText()} disabled={text.trim() === ''} data-testid="send-feedback-copy">
                    {copied ? 'Copied' : 'Copy as text'}
                  </Button>
                  <span className="select-all font-mono">{CONTACT_ADDRESS}</span>
                </div>
              </Callout>
            ) : null}
            {settingsError ? (
              <Callout tone="error" role="alert">
                {settingsError}
              </Callout>
            ) : null}
            {sentNote ? (
              <Callout tone="ok" data-testid="send-feedback-thanks">
                {sentNote}
              </Callout>
            ) : null}
            {follows ? (
              <Callout tone="info" data-testid="send-feedback-follows">
                <div>
                  This follows up on your earlier feedback, which {COMPANY_NAME} closed (
                  {(follows.statusLine ?? 'closed').toLowerCase()}). Say what still happens.
                </div>
                <div className="mt-2">
                  <Button size="sm" variant="ghost" onClick={() => setFollows(null)} data-testid="send-feedback-follows-clear">
                    Send it as new feedback instead
                  </Button>
                </div>
              </Callout>
            ) : null}

            <Segmented<FeedbackCategory>
              aria-label="Category"
              data-testid="send-feedback-category"
              className="self-start"
              value={category}
              onChange={setCategory}
              options={CATEGORIES.map((c) => ({ value: c.value, label: c.label }))}
            />

            <div className="flex flex-col gap-1">
              <textarea
                autoFocus
                data-testid="send-feedback-text"
                aria-label="Your feedback"
                value={text}
                disabled={sending}
                onChange={(e) => {
                  setText(e.target.value)
                  setSentNote(null)
                  setCopied(false)
                }}
                placeholder={`What happened, or what would make ${PRODUCT_NAME} better?`}
                className={`${TEXTAREA_CLASS} min-h-[120px]`}
              />
              {bytes > MAX_TEXT_BYTES * 0.9 ? (
                <div className={`type-hint ${tooLong ? 'text-[var(--color-status-error-soft)]' : 'text-[var(--color-text-muted)]'}`}>
                  {bytes.toLocaleString()} of {MAX_TEXT_BYTES.toLocaleString()} bytes
                </div>
              ) : null}
            </div>

            <p className="type-hint text-[var(--color-text-muted)]" data-testid="send-feedback-whats-sent">
              {WHATS_SENT_LINE}
            </p>

            <div className="flex flex-col gap-1.5">
              <label className="flex items-center gap-2 text-[12px] text-[var(--color-text-secondary)] cursor-pointer select-none">
                <Checkbox
                  data-testid="send-feedback-contact"
                  checked={contactOn}
                  disabled={sending}
                  onChange={(e) => setContactOn(e.target.checked)}
                />
                Alakazam may email me about this
              </label>
              {contactOn ? (
                <div className="pl-[calc(var(--control-check)+0.5rem)]">
                  <Input
                    data-testid="send-feedback-email"
                    type="email"
                    value={email}
                    onChange={(e) => setEmail(e.target.value)}
                    placeholder="you@example.com"
                    aria-invalid={!emailOk}
                  />
                </div>
              ) : null}
            </div>

            <div className="flex flex-col gap-1.5">
              <label className="flex items-start gap-2 text-[12px] text-[var(--color-text-secondary)] cursor-pointer select-none">
                <Checkbox
                  data-testid="send-feedback-diagnostics"
                  checked={diagOn}
                  disabled={sending || !supported}
                  onChange={(e) => {
                    setDiagOn(e.target.checked)
                    if (!e.target.checked) {
                      setPreviewOpen(false)
                      setDiagError(null)
                    }
                  }}
                />
                <span className="flex flex-col gap-0.5">
                  <span className="text-[var(--color-text-primary)]">{DIAGNOSTICS_LABEL}</span>
                  <span className="type-hint text-[var(--color-text-muted)]">{DIAGNOSTICS_HINT}</span>
                </span>
              </label>
              {diagOn ? (
                <div className="flex flex-col gap-1.5 pl-[calc(var(--control-check)+0.5rem)]">
                  <div className="flex items-center gap-2">
                    <Button
                      size="sm"
                      variant="quiet"
                      data-testid="send-feedback-preview-toggle"
                      disabled={!draft}
                      onClick={() => setPreviewOpen((o) => !o)}
                    >
                      {collecting ? 'Collecting…' : previewOpen ? 'Hide what’s included' : 'Read what’s included'}
                    </Button>
                    {draft ? (
                      <span className="type-hint text-[var(--color-text-muted)]">
                        {draft.sections.length - dropped.size} of {draft.sections.length} sections
                      </span>
                    ) : null}
                  </div>
                  {settings?.rememberDiagnostics !== null && settings ? (
                    <label className="flex items-center gap-2 text-[12px] text-[var(--color-text-secondary)] cursor-pointer select-none">
                      <Checkbox
                        data-testid="send-feedback-remember"
                        checked={settings.rememberDiagnostics === true}
                        onChange={(e) => void toggleRemember(e.target.checked)}
                      />
                      {REMEMBER_LABEL}
                    </label>
                  ) : null}
                  {diagError ? (
                    <Callout tone="error" role="alert">
                      {diagError}
                    </Callout>
                  ) : null}
                </div>
              ) : null}
            </div>

            {diagOn && previewOpen && draft ? (
              <div className="flex flex-col gap-2" data-testid="send-feedback-preview">
                {draft.sections.map((s) => {
                  const out = dropped.has(s.id)
                  return (
                    <div key={s.id} className="flex flex-col gap-1" data-section={s.id}>
                      <div className="flex items-center gap-2">
                        <span className={`text-[12px] font-medium ${out ? 'text-[var(--color-text-muted)] line-through' : 'text-[var(--color-text-primary)]'}`}>
                          {s.title}
                        </span>
                        <Button
                          size="sm"
                          variant="ghost"
                          className="ml-auto"
                          data-testid={`send-feedback-leave-out-${s.id}`}
                          onClick={() =>
                            setDropped((d) => {
                              const n = new Set(d)
                              if (n.has(s.id)) n.delete(s.id)
                              else n.add(s.id)
                              return n
                            })
                          }
                        >
                          {out ? 'Include' : 'Leave out'}
                        </Button>
                      </div>
                      {out ? null : (
                        <>
                          <textarea
                            aria-label={`${s.title}: delete any lines you don't want to send`}
                            spellCheck={false}
                            value={edited[s.id] ?? s.text}
                            onChange={(e) => setEdited((m) => ({ ...m, [s.id]: e.target.value }))}
                            className={`${TEXTAREA_CLASS} font-mono min-h-[64px] max-h-[220px]`}
                          />
                          {editErrors[s.id] ? (
                            <div className="type-hint text-[var(--color-status-error-soft)]" role="alert">
                              You can only delete lines here, not add or change them.
                            </div>
                          ) : null}
                        </>
                      )}
                    </div>
                  )
                })}
              </div>
            ) : null}

            {serviceLine ? (
              <Callout tone="info" data-testid="send-feedback-service">
                {serviceLine}
              </Callout>
            ) : null}
            {sendError ? (
              <Callout tone="error" role="alert" data-testid="send-feedback-error">
                {sendError}
              </Callout>
            ) : null}
          </div>
        ) : (
          <SentList
            items={items}
            all={allRows}
            error={listError}
            supported={supported}
            tickets={tickets}
            blockedNote={blockedNote}
            fresh={fresh}
            onStillHappening={(t) => {
              setFollows(t)
              setSentNote(null)
              setTab('send')
            }}
            onReply={async (t, text) => {
              await sendReply(scope, t.clientId, text)
              void loadReplies()
            }}
            onRetry={async (id) => {
              try {
                await retrySent(scope, id)
              } catch (e) {
                setListError(refusalMessage(e))
              }
              void loadSent()
            }}
            onCancel={async (id) => {
              try {
                await cancelSent(scope, id)
              } catch (e) {
                setListError(refusalMessage(e))
              }
              void loadSent()
            }}
          />
        )}

        <div className="px-4 py-3 border-t border-[var(--color-border)] flex items-center gap-2">
          <span className="type-hint text-[var(--color-text-muted)] mr-auto truncate" data-testid="send-feedback-through">
            Sent through {scope.label}
          </span>
          {tab === 'send' ? (
            <>
              <Button size="md" variant="ghost" onClick={dismiss} disabled={sending}>
                Cancel
              </Button>
              <Button size="md" variant="accent" onClick={() => void submit()} disabled={!readyToSend} data-testid="send-feedback-send">
                {sending ? 'Sending…' : 'Send'}
              </Button>
            </>
          ) : (
            <Button size="md" variant="ghost" onClick={dismiss}>
              Close
            </Button>
          )}
        </div>
      </DialogFrame>
    </>
  )
}

function unreadCount(tickets: readonly ReplyTicket[]): number {
  return tickets.reduce((n, t) => n + t.unread, 0)
}

/** A reply's text: `https://` links clickable (only those), the rest as written. */
function ReplyText({ text }: { text: string }): React.JSX.Element {
  return (
    <div className="text-[12px] text-[var(--color-text-primary)] whitespace-pre-wrap break-words" data-testid="send-feedback-reply-text">
      {linkify(text).map((part, i) =>
        part.kind === 'link' ? (
          <a
            key={i}
            href={part.href}
            target="_blank"
            rel="noopener noreferrer"
            className="text-[var(--color-accent)] underline"
            onClick={(e) => {
              e.preventDefault()
              openExternalLink(part.href)
            }}
          >
            {part.text}
          </a>
        ) : (
          <span key={i}>{part.text}</span>
        ),
      )}
    </div>
  )
}

/** The words for an answer's state. */
function answerState(a: FeedbackAnswer): string {
  switch (a.state) {
    case 'sent':
      return 'sent'
    case 'refused':
      return a.errorMessage ? `not taken: ${a.errorMessage}` : 'not taken'
    case 'failed':
      return 'not sent'
    default:
      return a.errorMessage ? `waiting: ${a.errorMessage}` : 'sending'
  }
}

/** The reply box under an open report: the daemon keeps the answer and
 *  sends it with the same proof and limits as a report. */
function ReplyBox({ ticket, onReply }: { ticket: ReplyTicket; onReply: (t: ReplyTicket, text: string) => Promise<void> }): React.JSX.Element {
  const [text, setText] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const bytes = utf8Bytes(text)
  const ready = text.trim() !== '' && bytes <= MAX_REPLY_BYTES && !busy
  const submit = async (): Promise<void> => {
    if (!ready) return
    setBusy(true)
    setError(null)
    try {
      await onReply(ticket, text)
      setText('')
    } catch (e) {
      setError(refusalMessage(e))
    } finally {
      setBusy(false)
    }
  }
  return (
    <div className="flex flex-col gap-1" data-testid="send-feedback-reply-box">
      <textarea
        aria-label={`Answer ${COMPANY_NAME}`}
        data-testid="send-feedback-reply-input"
        className={`${TEXTAREA_CLASS} min-h-[48px]`}
        placeholder={ticket.status === 'need_more_info' ? `Answer ${COMPANY_NAME}'s question` : `Add something for ${COMPANY_NAME}`}
        value={text}
        onChange={(e) => setText(e.target.value)}
        disabled={busy}
      />
      <div className="flex items-center gap-2">
        {bytes > MAX_REPLY_BYTES ? (
          <span className="type-hint text-[var(--color-status-error-soft)]">
            {bytes} of {MAX_REPLY_BYTES} bytes
          </span>
        ) : null}
        <Button size="sm" className="ml-auto" onClick={() => void submit()} disabled={!ready} data-testid="send-feedback-reply-send">
          {busy ? 'Sending…' : 'Send answer'}
        </Button>
      </div>
      {error ? (
        <Callout tone="error" role="alert" data-testid="send-feedback-reply-error">
          {error}
        </Callout>
      ) : null}
    </div>
  )
}

/** One report's news, oldest first: the makers' messages, status changes
 *  and this server's answers; then the reply box (open) or "Still
 *  happening" (closed). */
function TicketReplies({
  ticket,
  fresh,
  onStillHappening,
  onReply,
}: {
  ticket: ReplyTicket
  fresh: Set<string>
  onStillHappening: (t: ReplyTicket) => void
  onReply: (t: ReplyTicket, text: string) => Promise<void>
}): React.JSX.Element {
  const chip = ticketChip(ticket)
  const timeline = [
    ...ticket.replies.map((r) => ({ at: r.createdAt, key: r.replyId, reply: r, answer: null as FeedbackAnswer | null })),
    ...ticket.answers.map((a) => ({ at: a.createdAt, key: a.messageId, reply: null as FeedbackReply | null, answer: a })),
  ].sort((x, y) => x.at - y.at)
  return (
    <div className="flex flex-col gap-1.5 pl-3 border-l-2 border-[var(--color-border)]" data-testid="send-feedback-replies" data-ticket={ticket.ticketId}>
      <div className="flex items-center gap-2 text-[11px]">
        <span className="text-[var(--color-text-muted)]">From {COMPANY_NAME}</span>
        <span className={`border rounded-[var(--radius-field)] px-1.5 py-px ${TONE_CLASS[chip.tone]}`} data-testid="send-feedback-ticket-status">
          {chip.label}
        </span>
      </div>
      {timeline.map(({ key, reply: r, answer: a }) => {
        if (a) {
          return (
            <div key={key} className="flex flex-col gap-0.5" data-testid="send-feedback-answer" data-state={a.state}>
              <div className="flex items-center gap-2 text-[11px] text-[var(--color-text-muted)]">
                <span className="text-[var(--color-text-secondary)]">Your answer</span>
                <span>{new Date(a.createdAt).toLocaleString()}</span>
                <span>{answerState(a)}</span>
              </div>
              <div className="text-[12px] text-[var(--color-text-primary)] whitespace-pre-wrap break-words">{a.text}</div>
            </div>
          )
        }
        const reply = r as FeedbackReply
        const isNew = reply.unread || fresh.has(reply.replyId)
        if (reply.kind === 'status') {
          return (
            <div
              key={key}
              className="flex items-center gap-2 text-[11px] text-[var(--color-text-muted)]"
              data-testid="send-feedback-status-change"
              data-new={isNew ? 'true' : 'false'}
            >
              <span>Status: {reply.statusLine}</span>
              <span>{new Date(reply.createdAt).toLocaleString()}</span>
              {isNew ? <span className="text-[var(--color-accent)]">New</span> : null}
            </div>
          )
        }
        return (
          <div key={key} className="flex flex-col gap-0.5" data-testid="send-feedback-reply" data-new={isNew ? 'true' : 'false'}>
            <div className="flex items-center gap-2 text-[11px] text-[var(--color-text-muted)]">
              <span className="text-[var(--color-text-secondary)]">{reply.author}</span>
              <span>{new Date(reply.createdAt).toLocaleString()}</span>
              {isNew ? <span className="text-[var(--color-accent)]">New</span> : null}
            </div>
            <ReplyText text={reply.text} />
          </div>
        )
      })}
      {ticket.canReply ? <ReplyBox ticket={ticket} onReply={onReply} /> : null}
      {ticket.closed ? (
        <div>
          <Button size="sm" onClick={() => onStillHappening(ticket)} data-testid="send-feedback-still-happening">
            Still happening
          </Button>
        </div>
      ) : null}
    </div>
  )
}

function SentList({
  items,
  all,
  error,
  supported,
  tickets,
  blockedNote,
  fresh,
  onStillHappening,
  onReply,
  onRetry,
  onCancel,
}: {
  items: SentItem[] | null
  all: boolean
  error: string | null
  supported: boolean
  tickets: ReplyTicket[]
  blockedNote: string | null
  fresh: Set<string>
  onStillHappening: (t: ReplyTicket) => void
  onReply: (t: ReplyTicket, text: string) => Promise<void>
  onRetry: (id: string) => Promise<void>
  onCancel: (id: string) => Promise<void>
}): React.JSX.Element {
  const byClient = new Map(tickets.map((t) => [t.clientId, t]))
  const rowIds = new Set((items ?? []).map((i) => i.id))
  // Replies whose feedback this server no longer lists (the outbox forgets
  // rows 90 days after sending): shown on their own, after the rows.
  const loose = tickets.filter((t) => !rowIds.has(t.clientId))
  return (
    <div className="px-4 py-3 flex flex-col gap-2 min-h-[160px] overflow-y-auto" data-testid="send-feedback-sent">
      {blockedNote ? (
        <Callout tone="warn" data-testid="send-feedback-blocked">
          {blockedNote}
        </Callout>
      ) : null}
      {all ? (
        <p className="type-hint text-[var(--color-text-muted)]">Everyone's on this server, agents' included.</p>
      ) : null}
      {error ? (
        <Callout tone="error" role="alert">
          {error}
        </Callout>
      ) : null}
      {!supported ? (
        <p className="text-[12px] text-[var(--color-text-muted)]">This server's {PRODUCT_NAME} is older than Send feedback.</p>
      ) : items === null ? (
        <p className="text-[12px] text-[var(--color-text-muted)]">Loading…</p>
      ) : items.length === 0 && loose.length === 0 ? (
        <p className="text-[12px] text-[var(--color-text-muted)]">Nothing sent from here yet.</p>
      ) : (
        items.map((it) => {
          const chip = stateChip(it.state)
          return (
            <div key={it.id} data-testid="send-feedback-row" data-state={it.state} className="flex flex-col gap-1 border-b border-[var(--color-border)] pb-2">
              <div className="flex items-center gap-2 text-[12px]">
                <span className={`border rounded-[var(--radius-field)] px-1.5 py-px text-[11px] ${TONE_CLASS[chip.tone]}`}>{chip.label}</span>
                <span className="text-[var(--color-text-secondary)] capitalize">{it.category}</span>
                <span className="text-[var(--color-text-muted)]">{new Date(it.createdAt).toLocaleString()}</span>
                {!it.mine ? <span className="text-[var(--color-text-muted)] truncate">· {it.sender}</span> : null}
                {it.hasDiagnostics ? <span className="text-[var(--color-text-muted)]">· {PRODUCT_NAME} details</span> : null}
                <span className="ml-auto flex gap-1">
                  {it.state === 'failed' ? (
                    <Button size="sm" onClick={() => void onRetry(it.id)}>
                      Retry
                    </Button>
                  ) : null}
                  {it.state === 'queued' ? (
                    <Button size="sm" variant="ghost" onClick={() => void onCancel(it.id)}>
                      Cancel
                    </Button>
                  ) : null}
                </span>
              </div>
              <div className="text-[12px] text-[var(--color-text-primary)] whitespace-pre-wrap break-words line-clamp-3">{it.text}</div>
              {it.errorMessage && it.state !== 'sent' && it.state !== 'cancelled' ? (
                <div className="type-hint text-[var(--color-text-muted)]">
                  {it.state === 'refused' ? `Refused: ${it.errorMessage}` : it.errorMessage}
                </div>
              ) : null}
              {byClient.has(it.id) ? (
                <TicketReplies ticket={byClient.get(it.id) as ReplyTicket} fresh={fresh} onStillHappening={onStillHappening} onReply={onReply} />
              ) : null}
            </div>
          )
        }).concat(
          loose.map((t) => (
            <div key={t.ticketId} data-testid="send-feedback-ticket" className="flex flex-col gap-1 border-b border-[var(--color-border)] pb-2">
              {t.feedback?.text ? (
                <div className="text-[12px] text-[var(--color-text-primary)] whitespace-pre-wrap break-words line-clamp-3">{t.feedback.text}</div>
              ) : (
                <div className="type-hint text-[var(--color-text-muted)]">Feedback sent from this server earlier</div>
              )}
              <TicketReplies ticket={t} fresh={fresh} onStillHappening={onStillHappening} onReply={onReply} />
            </div>
          )),
        )
      )}
    </div>
  )
}
