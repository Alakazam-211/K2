import { lazy, memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties, type JSX } from 'react'
import { FileLinkProvider, scopeFileLinkTransport, type FileLinkOpen } from '@/components/common/file-links'
import { ThreadRefProvider, type ThreadRefProbe } from '@/components/common/thread-refs'
import { ThreadJumpContext, useThreadFocusSeq } from '@/components/Thread/threadFocus'
import { daemonCliGet } from '@/lib/daemon-cli'
import { findThreadAttachment, openThreadAttachment, openThreadFileLink } from '@/lib/thread-file-link-open'
import { ThreadFileActionsProvider, type ThreadFileActions } from '@/components/Thread/ThreadFileObjects'
import { ThreadAttachmentSourceProvider, type ThreadAttachmentSource } from '@/components/Thread/ThreadImageObjects'
import { useIsTabVisible } from '@/contexts/TabVisibilityContext'
import { formatRelativeTime } from '@/lib/format-relative-time'
import { isEffectivelyHidden } from '@/lib/workspace-switch-focus'
import { useSettingsStore } from '@/stores/settings'
import { useOverlayThread } from './useOverlayThread'
import { useThreadSearchPane } from './useThreadSearchPane'
import { useRoom } from '@/components/Room/RoomContext'
import { displayThreadAddress } from '@/lib/thread-address-bus'
import { wasPendingBubble } from './threadOutbox'
import {
  discardThreadPost,
  isVoidedHitl,
  retryThreadPost,
  sameThreadItem,
  threadItemsFromSnapshot,
  type OverlayDoc,
  type OverlayThreadItem,
  type ThreadAnswerPayload,
  type ThreadTurn,
} from './overlayThread'
import {
  isOwnThreadPost,
  isPersonThreadPost,
  OWNER_VIEWER,
  useThreadViewer,
  type ThreadViewer,
} from '@/lib/thread-viewer'
import { useTourChatAgent } from '@/lib/tours/anchor-scope'
import { useToursOn } from '@/lib/tours/switch'
import { noteWatchedThread } from '@/lib/tours/thread-watch'
import {
  THREAD_LIST_GAP,
  THREAD_LIST_PADDING,
  THREAD_ZEN_DESKTOP_TOKENS,
  THREAD_ZEN_SCOPE_ATTR,
  ThreadBubble,
  ThreadLoadOlder,
  ThreadWindowSpacer,
  ThreadZenStyles,
  zenEmptyThreadText,
} from '@/components/Thread/ThreadZenKit'
import { ThreadMessageColumn } from '@/components/Thread/ThreadColumn'
import { threadTextColumnStyle } from './threadTextWidth'
import { THREAD_JUMP_BOTTOM_PX, ThreadJumpPill } from '@/components/Thread/ThreadJumpPill'
import { useRenderWindow } from '@/components/Thread/useRenderWindow'
import { createFoldHost, FoldContext, type FoldHost } from '@/components/Thread/MessageFold'
import { usePrependHold } from '@/components/Thread/usePrependHold'
import { useCallTileListInset } from '@/components/Voice/useCallTileListInset'
import { THREAD_LIST_FOOT_VAR, threadListFootPx } from './threadListFoot'
import {
  ThreadSenderAvatarContext,
  sameSenderSlot,
  threadSender,
  threadSenderSlots,
  threadSendersShown,
  useStickyOn,
  useThreadSenderAnchor,
  type ThreadSenderSlot,
} from '@/components/Thread/threadSenders'
import { threadRunEnds, threadRunStarts } from '@/components/Thread/threadRuns'
import { isSystemNoticeItem } from '@/components/Thread/systemNotice'
import { threadReceiptFor, threadReceiptRow, type ThreadReceipt } from '@/components/Thread/threadReceipt'
import { THREAD_LINE_ACTION } from '@/components/Thread/ThreadDeliveryLine'
import { deliveryLines, deliveryOf, deliverySpoken, sameDelivery, type ThreadDelivery } from '@/components/Thread/threadDelivery'
import { useTurnWaits } from '@/components/Thread/useTurnWaits'
import { useReducedMotion } from '@/hooks/useReducedMotion'
import { ZenActivityDrawer } from '@/components/Zen/widgets/ZenActivityDrawer'
import { handoffApi, type HandoffDecideBody, type HandoffDecideResult } from '@/components/Settings/sections/handoff-api'
import { scopeMayWrite } from '@/kessel/server-scope'

// The choice card lives in its own file; Zen and Grok Bots import it from here.
import { CloneProposalsBanner } from '@/components/CloneToDialog/CloneProposalsBanner'
import { useThreadComposeExtras } from './threadComposeExtras'
import { markSwitchStageOnPaint, switchInFlight } from '@/lib/switch-timing'
import { perfCount } from '@/lib/perf/perf-count'
import { Button } from '@/components/ui/Button'
import { Spinner } from '@/components/ui/Spinner'
import {
  THREAD_LOADING,
  THREAD_LOADING_DELAY_MS,
  THREAD_READ_FAILED,
  THREAD_READ_WORDS,
  THREAD_TRY_AGAIN,
  type ThreadLead,
  type ThreadReason,
} from './threadReason'
import { LeadEmptyIntro } from './LeadEmptyIntro'
import { useTip } from '@/lib/tip'
export { ChoiceCard, choiceLetter } from './ChoiceCard'

// Sender pictures read the projects, presence and Home avatar stores: loaded
// on first use, so the pane's own module graph stays as it was.
const ThreadSenderPicture = lazy(() =>
  import('@/components/Thread/ThreadSenderAvatars').then((m) => ({ default: m.ThreadSenderPicture })),
)

// 2026-10-16 (the thread UI in K2 matches
// mobile and the Zen garden): the desktop Thread draws the Zen Thread widget's
// pieces (`components/Thread/ThreadZenKit`): text bubbles, the cards inside, "Earlier messages", the empty line, and the
// activity drawer (`ZenActivityDrawer`) in place of the old working strip,
// with the strip's Stop kept. Colours come from the app's Style
// (`THREAD_ZEN_DESKTOP_TOKENS`); the shapes are Zen's.
//
// 2026-11-09 (as on mobile, answers from others go at the top of
// the message and your delivery details at the bottom): the
// details sit where the phone puts them, by run (threadRuns): another
// sender's "name • time" over the first bubble of their run, and under the
// last of yours one status line (the time, Sending…, Not sent, or the
// Thread's "Delivered" / "Read", threadReceipt). Thread view and Split
// draw this one pane, so they always agree (the sender pictures too).

/** Who a drawn row is, for runs and the sender column. */
function paneRow(
  it: OverlayThreadItem,
  viewer: ThreadViewer | null,
  currentAddr?: string,
  pastAddresses?: readonly string[],
): { id: string; sender: ReturnType<typeof threadSender>; mine: boolean; at: number | undefined; deleted: boolean } {
  return {
    id: it.id,
    sender: threadSender(it.doc, currentAddr, pastAddresses),
    // A pending bubble is always this window's own send (as ThreadItemRow).
    mine: it.pending ? true : threadAuthorLabel(it.doc, viewer, currentAddr, pastAddresses).mine,
    at: it.doc.created_at,
    // thread-message-delete-v1: its "Message deleted" line stands alone,
    // and so does a K2 notice's row (the agent's run ends before it).
    deleted: it.doc.deleted === true || isSystemNoticeItem(it),
  }
}

/** The drawn rows' runs and sender column (rows `lo`..`hi` of `visible`):
 *  the bubbles that start a run (the name line) and end one (the tail,
 *  their picture, your status line). The rows just outside the window count,
 *  so a run going on past either edge isn't cut there. */
export function threadPaneRuns(
  visible: readonly OverlayThreadItem[],
  o: {
    lo: number
    hi: number
    viewer: ThreadViewer | null
    currentAddr?: string
    pastAddresses?: readonly string[]
    motion: boolean
    host: string | null
    /** The pictures are on (`threadPanePictures`, kept on); absent: by the
     *  drawn rows. */
    pictures?: boolean
  },
): { senders: ReturnType<typeof threadSenderSlots>; tails: Set<string>; starts: Set<string> } {
  const row = (it: OverlayThreadItem) => paneRow(it, o.viewer, o.currentAddr, o.pastAddresses)
  const run = (r: ReturnType<typeof row>) => ({ mine: r.mine, from: r.sender.key, at: r.at, deleted: r.deleted })
  const rows = visible.slice(o.lo, o.hi).map(row)
  const before = o.lo > 0 && o.lo <= visible.length ? row(visible[o.lo - 1]) : null
  const after = o.hi < visible.length ? row(visible[o.hi]) : null
  const ends = threadRunEnds(rows.map(run), after ? run(after) : null)
  const starts = threadRunStarts(rows.map(run), before ? run(before) : null)
  return {
    // The picture goes on a run's last bubble; a deleted message or a
    // notice ends a run but draws no bubble, so no picture either.
    senders: threadSenderSlots(rows, { motion: o.motion, host: o.host, ends: ends.map((e, i) => e && !rows[i].deleted), on: o.pictures }),
    tails: new Set(rows.filter((_, i) => ends[i]).map((r) => r.id)),
    starts: new Set(rows.filter((_, i) => starts[i]).map((r) => r.id)),
  }
}

/** Sender pictures for a Thread (threadSenders): two or more other senders
 *  among every message it has loaded (all pages, sends in progress), not
 *  just the drawn rows. The pane keeps it on once on (`useStickyOn`). */
export function threadPanePictures(
  visible: readonly OverlayThreadItem[],
  o: { viewer: ThreadViewer | null; currentAddr?: string; pastAddresses?: readonly string[] },
): boolean {
  return threadSendersShown(visible.map((it) => paneRow(it, o.viewer, o.currentAddr, o.pastAddresses)))
}

/** The Thread's one receipt (threadReceipt): the row it sits on and what
 *  it says, over every message in memory (not just the drawn ones). */
export function threadPaneReceipt(
  visible: readonly OverlayThreadItem[],
  o: { viewer: ThreadViewer | null; currentAddr?: string; pastAddresses?: readonly string[]; turn?: ThreadTurn | null },
): { id: string; state: ThreadReceipt } | null {
  const rows = visible.map((it) => ({
    mine: it.pending ? true : threadAuthorLabel(it.doc, o.viewer, o.currentAddr, o.pastAddresses).mine,
    // A message the agent hasn't got (threadDelivery) is neither read nor
    // delivered: the one before it keeps the receipt, as with a send on
    // its way.
    confirmed: !it.pending && !deliveryOf(it.doc),
    // A K2 notice (say, "didn't take the message") is not the agent reading it.
    agent: !it.pending && !isPersonPost(it.doc) && !isSystemNoticeItem(it),
    at: it.doc.created_at,
    // thread-message-delete-v1: a deleted message never carries it.
    deleted: it.doc.deleted === true,
  }))
  const i = threadReceiptRow(rows)
  const state = i >= 0 ? threadReceiptFor(rows, i, o.turn) : null
  return state ? { id: visible[i].id, state } : null
}

/** Which messages say the agent hasn't got them (threadDelivery), over
 *  every message in memory but the `early` ones (useTurnWaits), and the
 *  words of your newest one (read aloud once by a screen reader; other
 *  people's aren't). */
export function threadPaneDeliveries(
  visible: readonly OverlayThreadItem[],
  o: { viewer: ThreadViewer | null; currentAddr?: string; pastAddresses?: readonly string[]; early?: ReadonlySet<string> },
): { lines: Map<string, ThreadDelivery>; spoken: string } {
  const waits = visible.some((it) => it.doc.delivery != null)
  if (!waits) return NO_DELIVERIES
  const rows = visible.map((it) => ({
    id: it.id,
    from: paneRow(it, o.viewer, o.currentAddr, o.pastAddresses).sender.key,
    delivery: it.pending || o.early?.has(it.id) ? null : deliveryOf(it.doc),
  }))
  const lines = deliveryLines(rows)
  const mine = visible.findLast((it) => lines.has(it.id) && threadAuthorLabel(it.doc, o.viewer, o.currentAddr, o.pastAddresses).mine)
  return { lines, spoken: mine ? deliverySpoken(lines.get(mine.id)!) : '' }
}
const NO_DELIVERIES: { lines: Map<string, ThreadDelivery>; spoken: string } = { lines: new Map(), spoken: '' }

/** The `--zen-*` tokens + the scope attribute for a desktop Thread box. */
export function threadZenScopeProps(fontSize?: number): Record<string, unknown> & { style: CSSProperties } {
  return {
    [THREAD_ZEN_SCOPE_ATTR]: '',
    style: { ...THREAD_ZEN_DESKTOP_TOKENS, ...(fontSize ? { fontSize } : {}) },
  }
}

// The vault secret card lives in its own file; Zen imports it from here.
export { SecretCard } from './SecretCard'

/** Who a secret card names in its K2-drawn header. */
export interface SecretCardContext {
  workspace?: string
  server?: string
}

interface ThreadOverlayPaneProps {
  addr: string
  conversationId: string | null
  /** Pause GET/WS and the relative-time interval when the pane is hidden. */
  active?: boolean
  /** Agent display name for the empty state. Falls back to "the agent". */
  agentName?: string
  /** The working strip's Stop (Esc to the agent's PTY). Absent: no Stop. */
  onStop?: () => void
  /** Set by a column with a message box: the activity drawer goes on that
   *  box's top edge (the column hands it the live turn). Absent: the pane
   *  draws the drawer itself, under the list. */
  onTurn?: (turn: ThreadTurn | null) => void
  /** Height (px) of a message box floating over the list's bottom: the
   *  list pads by it, so messages scroll under the box (Companion's footer
   *  fade) and the newest still rests right above it. */
  bottomInset?: number
  /** Thread view's text limit (px): the column caps and centres, the list
   *  and its scrollbar stay full width. Omitted or null: full width. */
  textCapPx?: number | null
  /** Told whether the Thread is still loading, loaded and empty, or has
   *  messages (sends in progress count), before paint. */
  onFill?: (fill: ThreadFill) => void
  /** Draw the empty line over an empty list. Off while the column draws
   *  its own start (ThreadEmptyStart). */
  emptyLine?: boolean
  /** thread-reasons-v1: told when the Thread can't be read (and why), and
   *  null again once it is; the column turns its message box off meanwhile. */
  onReadFailed?: (reason: ThreadReason | null) => void
  /** The lead agent's empty conversation: told when the read says this is
   *  the lead's Thread (the column draws its intro in the empty start). */
  onLead?: (lead: ThreadLead | null) => void
}

/** True once `on` has held for `ms` (false again as soon as it doesn't): a
 *  wait shows its loading state only when it is a real wait. */
export function useAfterDelay(on: boolean, ms: number): boolean {
  const [late, setLate] = useState(false)
  useEffect(() => {
    if (!on) {
      setLate(false)
      return
    }
    const t = setTimeout(() => setLate(true), ms)
    return () => clearTimeout(t)
  }, [on, ms])
  return on && late
}

/** A Thread that couldn't be read: why, and Try again. `over`: drawn over an
 *  empty list, centred; otherwise a line above the messages still shown. */
export function ThreadReadFailed({ reason, onRetry, over }: { reason: ThreadReason; onRetry: () => void; over: boolean }): JSX.Element {
  return (
    <div
      data-testid="thread-read-failed"
      data-reason={reason}
      role="alert"
      className={
        over
          ? 'absolute inset-0 flex flex-col items-center justify-center gap-2 px-6 text-center'
          : 'flex flex-col items-center gap-2 px-6 py-2 text-center'
      }
      style={{ color: 'var(--zen-text-muted)' }}
    >
      <p className="max-w-[44ch]">
        {THREAD_READ_FAILED} <span data-testid="thread-read-failed-reason">{THREAD_READ_WORDS[reason]}</span>
      </p>
      <Button variant="quiet" onClick={onRetry} data-testid="thread-read-retry">
        {THREAD_TRY_AGAIN}
      </Button>
    </div>
  )
}

/** What a Thread holds, for the column's empty start: `loading` until the
 *  first read answers (or while it shows an error), then `empty` or `some`. */
export type ThreadFill = 'loading' | 'empty' | 'some'

/** Overlay log only — Message-the-agent compose stays on TerminalPane. */
export const ThreadOverlayPane = memo(function ThreadOverlayPane({
  addr,
  conversationId,
  active = true,
  agentName,
  onStop,
  onTurn,
  bottomInset = 0,
  textCapPx = null,
  onFill,
  emptyLine = true,
  onReadFailed,
  onLead,
}: ThreadOverlayPaneProps): JSX.Element {
  const room = useRoom()
  const roomScope = room.scope
  // Thread file links: the room's own server decides which printed paths
  // are files in this Thread's workspace; a click opens them in this room.
  const fileLinkTransport = useMemo(() => scopeFileLinkTransport(roomScope), [roomScope])
  // A Thread that isn't an agent's chat (a ticket's) may redraw its rows,
  // and keep its newest message further from the box.
  const composeExtras = useThreadComposeExtras()
  const mapItem = composeExtras?.mapItem
  const restGap = composeExtras?.restGapPx ?? 0
  const openFileLink = useCallback<FileLinkOpen>(
    (link, line, col, opts) => openThreadFileLink(room, link, line, col, opts),
    [room],
  )
  // Thread file objects (thread-attachments-v1): the same opener, through
  // the same server resolve; a moved file searches the Files drawer.
  const fileActions = useMemo<ThreadFileActions>(
    () => ({
      open: (file, opts) => {
        void openThreadAttachment(room, fileLinkTransport, addr, file, opts).catch((err: unknown) =>
          console.warn('[thread] open attachment failed:', err),
        )
      },
      find: (file) => findThreadAttachment(room, file),
    }),
    [room, fileLinkTransport, addr],
  )
  // Image attachments (thread-images-v1) read their pictures from the
  // room's own server, by this Thread's address.
  const attachmentSource = useMemo<ThreadAttachmentSource>(() => ({ scope: roomScope, addr }), [roomScope, addr])
  // A Thread is shared: "You" only on this viewer's own posts.
  // One object per viewer (the guess before the server answers is a new
  // object each read; the memoized rows compare it by identity).
  const viewerNow = useThreadViewer(roomScope)
  const viewerKey = JSON.stringify(viewerNow)
  // eslint-disable-next-line react-hooks/exhaustive-deps
  const viewer = useMemo(() => viewerNow, [viewerKey])
  const isTabVisible = useIsTabVisible()
  const { items, outbox, error, readFailed, retry, lead, starting, answer, voidCard, hasMore, loadOlder, loadAll, loadBack, loadingOlder, loaded, fromCache, turn, currentAddr, pastAddresses } = useOverlayThread({
    // Home M4: the room's server (B's thread in B's room).
    scope: roomScope,
    addr,
    conversationId,
    enabled: active,
    // Thread push §6.4: shown here (and the window looked at) = quiet pushes.
    viewing: active && isTabVisible,
    // A project's chat reads on the project's cursor.
    ...(composeExtras?.readAs ? { readAs: composeExtras.readAs } : {}),
  })

  // The pinned Chat on screen: a guided tour that waits for the agent's
  // answer reads this list and turn (lib/tours/thread-watch).
  const tourAgent = useTourChatAgent()
  const toursOn = useToursOn()
  useEffect(() => {
    if (!tourAgent || !toursOn || !active || !isTabVisible) return
    return noteWatchedThread({
      agentId: tourAgent,
      items,
      turn,
      read: loaded && !fromCache && !error,
      mine: (it) => isOwnThreadPost(it.doc, viewer),
    })
  }, [tourAgent, toursOn, active, isTabVisible, items, turn, loaded, fromCache, error, viewer])

  // This window's unconfirmed sends draw last, as pending bubbles (Fix 3).
  const visible = useMemo(() => {
    const kept = items.filter((it) => !isVoidedHitl(it.doc))
    const shown = mapItem ? kept.map(mapItem) : kept
    return outbox.length > 0 ? [...shown, ...outbox] : shown
  }, [items, outbox, mapItem])
  const keys = useMemo(() => visible.map((it) => it.id), [visible])
  // A send shows at once (the outbox), so the first message counts before
  // the daemon confirms it. Layout effect: the column places its message box
  // before the first paint, so the empty start never flashes.
  const fill: ThreadFill = visible.length > 0 ? 'some' : loaded && !error ? 'empty' : 'loading'
  useLayoutEffect(() => {
    onFill?.(fill)
  }, [onFill, fill])
  // thread-reasons-v1: the column's message box is off while this is set.
  const failedReason = readFailed ?? null
  // While the agent's chat starts the box is off too (it still loads).
  const boxOff: ThreadReason | null = failedReason ?? (starting ? 'starting' : null)
  useLayoutEffect(() => {
    onReadFailed?.(boxOff)
  }, [onReadFailed, boxOff])
  const leadNow = lead ?? null
  const leadKey = leadNow ? (leadNow.helloPending ? 'pending' : 'lead') : ''
  useLayoutEffect(() => {
    onLead?.(leadNow)
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [onLead, leadKey])
  // Loading: shown only when the read takes a while, never for a fast one.
  const showLoading = useAfterDelay(fill === 'loading' && failedReason === null && active, THREAD_LOADING_DELAY_MS)
  // Switch timing (lib/switch-timing.ts): the first frame this Thread drew
  // its messages (or its empty start) after a switch, from the cached copy
  // or the server's read.
  useEffect(() => {
    if (!active || !isTabVisible || fill === 'loading' || !switchInFlight()) return
    markSwitchStageOnPaint('thread_paint', `${fill} ${visible.length}`)
  }, [active, isTabVisible, fill, visible.length])
  // Rows get stable callbacks (the memoized rows compare them by identity):
  // the latest hook functions through refs.
  const answerRef = useRef(answer)
  answerRef.current = answer
  const voidRef = useRef(voidCard)
  voidRef.current = voidCard
  const answerById = useCallback((id: string, payload: ThreadAnswerPayload) => answerRef.current(id, payload), [])
  const voidById = useCallback((id: string, reason?: string) => voidRef.current(id, reason), [])
  const workspaceName = addr.split('/')[0]
  const cardContext = useMemo<SecretCardContext>(
    () => ({ workspace: workspaceName, server: roomScope.label }),
    [workspaceName, roomScope.label],
  )
  const handoffDecide = useCallback((body: HandoffDecideBody) => handoffApi.decide(body, roomScope), [roomScope])
  // A usable remote room decides on its own server (0.46.6, accept cards
  // from Home); a view-only room can't, so its handoff cards say to open
  // that server directly instead of Accept.
  const handoffRemoteHost = scopeMayWrite(roomScope, 'vault/incoming/decide') ? null : roomScope.label || roomScope.hostKey
  // The column's message box draws the drawer: hand it the live turn.
  const liveTurn = turn ?? null
  useEffect(() => {
    onTurn?.(liveTurn)
  }, [onTurn, liveTurn])
  const onTurnRef = useRef(onTurn)
  onTurnRef.current = onTurn
  useEffect(() => () => onTurnRef.current?.(null), [])
  const editorFontSize = useSettingsStore((s) => s.editor.fontSize) || 13
  const [nowSec, setNowSec] = useState(() => Math.floor(Date.now() / 1000))
  useEffect(() => {
    if (!active) return
    setNowSec(Math.floor(Date.now() / 1000))
    const id = setInterval(() => setNowSec(Math.floor(Date.now() / 1000)), 30_000)
    return () => clearInterval(id)
  }, [active])

  // Re-pin on show/resize (retainer 0-box, pane-group reveal, compose grow).
  // Do not latch the initial pin against a 0-height list; hidden/layout
  // scrollTop===0 is not load-older and does not leave the bottom.
  const listRef = useRef<HTMLDivElement>(null)
  /** The messages + the working strip: a strip that grows or goes keeps a
   *  pinned list at the bottom (prd-daemon-activity-and-thread-working-v1 S7). */
  const contentRef = useRef<HTMLDivElement>(null)
  const didInitialScroll = useRef(false)
  const pinBottomRef = useRef(true)
  // The floating call tile in a bottom corner over the column: room under
  // the newest message, so the tile never covers it (on top of the box's).
  const tileInset = useCallTileListInset(
    () => listRef.current,
    () => pinBottomRef.current,
  )
  // The list's bottom room (threadListFoot): one value for its padding and
  // its scroll-padding, so its end and a jump to a message both clear the box.
  const listFoot = threadListFootPx(bottomInset, tileInset, restGap)
  const savedScrollTopRef = useRef<number | null>(null)
  /** The list's scroll height when it last stuck to the bottom (-1: not yet). */
  const stuckHeightRef = useRef(-1)
  const lastClientHeightRef = useRef(0)
  const itemsLenRef = useRef(items.length)
  itemsLenRef.current = items.length
  const isTabVisibleRef = useRef(isTabVisible)
  isTabVisibleRef.current = isTabVisible

  // The Jump to bottom pill (ThreadJumpPill): shown while scrolled up; the
  // messages from others that arrived meanwhile, and whether the person
  // sent (a send never moves a list they scrolled up). Both reset at the
  // bottom.
  const [away, setAway] = useState(false)
  const [unseen, setUnseen] = useState(0)
  const [sentAway, setSentAway] = useState(false)
  const awayRef = useRef(false)
  const noteBottom = useCallback((atBottom: boolean) => {
    if (awayRef.current === !atBottom) return
    awayRef.current = !atBottom
    setAway(!atBottom)
    if (atBottom) {
      setUnseen(0)
      setSentAway(false)
    }
  }, [])

  useEffect(() => {
    didInitialScroll.current = false
    pinBottomRef.current = true
    savedScrollTopRef.current = null
    stuckHeightRef.current = -1
    lastClientHeightRef.current = 0
    noteBottom(true)
  }, [addr, noteBottom])

  // Arrivals while scrolled up: the rows after the newest one seen last
  // time (an older page lands before it, so it never counts), not this
  // viewer's own posts. Another Thread's rows never match the last key.
  const lastKeyRef = useRef<string | null>(null)
  useLayoutEffect(() => {
    const prev = lastKeyRef.current
    lastKeyRef.current = items.length > 0 ? items[items.length - 1].id : null
    if (prev === null || pinBottomRef.current) return
    const at = items.findIndex((it) => it.id === prev)
    if (at < 0) return
    let fresh = 0
    for (const it of items.slice(at + 1)) {
      if (!isVoidedHitl(it.doc) && !isOwnThreadPost(it.doc, viewer)) fresh += 1
    }
    if (fresh > 0) setUnseen((n) => n + fresh)
  }, [items, viewer])

  // The person's own send while scrolled up: the pill says "Sent".
  const outboxKeysRef = useRef<ReadonlySet<string>>(new Set())
  useLayoutEffect(() => {
    const known = outboxKeysRef.current
    const fresh = outbox.some((it) => !known.has(it.id))
    outboxKeysRef.current = new Set(outbox.map((it) => it.id))
    if (fresh && !pinBottomRef.current) setSentAway(true)
  }, [outbox])

  const syncListScrollRef = useRef<(el: HTMLElement) => void>(() => {})
  syncListScrollRef.current = (el: HTMLElement) => {
    if (el.clientHeight === 0) return
    lastClientHeightRef.current = el.clientHeight
    if (!didInitialScroll.current && itemsLenRef.current > 0) {
      stuckHeightRef.current = el.scrollHeight
      el.scrollTop = stuckHeightRef.current
      perfCount('thread.stick')
      didInitialScroll.current = true
      pinBottomRef.current = true
      savedScrollTopRef.current = el.scrollTop
      return
    }
    if (pinBottomRef.current) {
      // The height it last stuck at, and still at the bottom: no write.
      const height = el.scrollHeight
      if (height !== stuckHeightRef.current || !atListBottom(el)) {
        el.scrollTop = height
        perfCount('thread.stick')
      }
      stuckHeightRef.current = height
      savedScrollTopRef.current = el.scrollTop
      return
    }
    if (savedScrollTopRef.current != null && el.scrollTop !== savedScrollTopRef.current) {
      el.scrollTop = savedScrollTopRef.current
    }
  }

  // Not on `turn`: a turn that changes the list's height (the receipt, a
  // drawer in the pane) reaches the ResizeObservers below, after layout,
  // so an activity frame never forces one.
  useLayoutEffect(() => {
    const el = listRef.current
    if (!el) return
    syncListScrollRef.current(el)
  }, [items, outbox, isTabVisible, listFoot])

  useEffect(() => {
    if (!isTabVisible) return
    const el = listRef.current
    if (!el) return
    const run = (): void => {
      syncListScrollRef.current(el)
    }
    run()
    const id = requestAnimationFrame(() => {
      requestAnimationFrame(run)
    })
    return () => cancelAnimationFrame(id)
  }, [isTabVisible])

  useEffect(() => {
    const list = listRef.current
    const pane = list?.parentElement
    if (!list || typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(() => {
      syncListScrollRef.current(list)
    })
    ro.observe(list)
    if (pane) ro.observe(pane)
    if (contentRef.current) ro.observe(contentRef.current)
    return () => ro.disconnect()
  }, [])

  function listScrollLive(el: HTMLElement): boolean {
    if (el.clientHeight === 0) return false
    if (!isTabVisibleRef.current) return false
    if (isEffectivelyHidden(el)) return false
    return true
  }

  // The render window (0.46.2, from K2 Companion): every message stays in
  // the hook's memory, only a window of rows is in the DOM (the newest 30
  // on opening, at most ~50 while reading back), spacers of the measured
  // height standing in for the rest.
  const win = useRenderWindow({
    room: addr,
    keys,
    scroller: () => listRef.current,
    list: () => contentRef.current,
    following: () => pinBottomRef.current,
    stick: (el) => {
      el.scrollTop = el.scrollHeight
    },
    onScrollWrite: (top) => {
      savedScrollTopRef.current = top
    },
  })
  // An "Earlier messages" page keeps the message being read where it is.
  usePrependHold({
    keys,
    scroller: () => listRef.current,
    rows: () => contentRef.current,
    following: () => pinBottomRef.current,
    wrote: win.wrote,
    onScrollWrite: (top) => {
      savedScrollTopRef.current = top
    },
  })

  // Thread view's search (the object beside the bell): this Thread finds,
  // draws, scrolls to and paints the matches.
  const unfollow = useCallback(() => {
    pinBottomRef.current = false
  }, [])
  const onSearchScroll = useCallback((top: number) => {
    savedScrollTopRef.current = top
  }, [])
  // "See more" (MessageFold): which long messages are open, kept while this
  // Thread is open (a row the render window drops comes back as it was).
  // Opening one stops the follow, so the list doesn't stick to the newest
  // under the reader; folding back at the bottom follows again.
  const foldHostRef = useRef<FoldHost | null>(null)
  if (!foldHostRef.current) {
    foldHostRef.current = createFoldHost({
      scroller: () => listRef.current,
      unfollow,
      refollow: () => {
        const el = listRef.current
        if (!el || el.scrollHeight - el.scrollTop - el.clientHeight > THREAD_JUMP_BOTTOM_PX) return
        pinBottomRef.current = true
        noteBottom(true)
      },
      ownScroll: (el) => {
        savedScrollTopRef.current = el.scrollTop
      },
    })
  }
  const foldHost = foldHostRef.current
  const foldThreadRef = useRef(addr)
  if (foldThreadRef.current !== addr) {
    foldThreadRef.current = addr
    foldHost.open.clear()
  }
  useThreadSearchPane({
    list: listRef,
    content: contentRef,
    items: visible,
    hasMore,
    loadAll,
    show: win.show,
    holdOldest: win.holdOldest,
    unfollow,
    onScrollWrite: onSearchScroll,
  })

  // thread-reply-to-v1 (0.46.18): a reply's `↩ #N` line or a `#N` in a
  // message jumps here, loading older history back through it, and the row
  // is highlighted as K2 Companion highlights it (threadFocus).
  const holdOldest = win.holdOldest
  const loadBackTo = useCallback(
    async (seq: number) => {
      holdOldest(true)
      try {
        await (loadBack ? loadBack(seq) : loadOlder())
      } finally {
        holdOldest(false)
      }
    },
    [holdOldest, loadBack, loadOlder],
  )
  const { focus: jumpTo, highlight } = useThreadFocusSeq({
    list: () => listRef.current,
    items: visible,
    hasMore,
    loadingOlder,
    loadBack: loadBackTo,
    show: win.show,
    drawn: `${win.lo}:${win.hi}`,
    unfollow,
    onScrollWrite: onSearchScroll,
  })
  // `#N` links: only a message or card of this Thread (memory, else one
  // read of the server for a seq older than everything loaded).
  const refSeqs = useMemo(() => visible.filter((it) => !it.pending && it.seq > 0).map((it) => it.seq), [visible])
  const refProbe = useCallback<ThreadRefProbe>(
    async (seq) => {
      const raw = await daemonCliGet<unknown>(roomScope, 'thread', { addr, limit: 1, before_seq: seq + 1 })
      return threadItemsFromSnapshot(raw).items.some((it) => it.seq === seq && !isVoidedHitl(it.doc))
    },
    [roomScope, addr],
  )

  // Sender pictures (2026-11-09): two or more other
  // senders among every loaded message put each other sender's picture on
  // their left; once on, on until another Thread opens. Runs (threadRuns):
  // the name line, the tail, your status line. Recomputed when the rows or
  // the window move, never per keystroke or frame.
  const reducedMotion = useReducedMotion()
  const senderHost = roomScope.isPrimary ? null : roomScope.hostKey
  const loadedPictures = useMemo(
    () => threadPanePictures(visible, { viewer, currentAddr, pastAddresses }),
    [visible, viewer, currentAddr, pastAddresses],
  )
  const pictures = useStickyOn(loadedPictures, `${roomScope.hostKey ?? ''}|${addr}|${conversationId ?? ''}`)
  const { senders, tails, starts } = useMemo(
    () =>
      threadPaneRuns(visible, {
        lo: win.lo,
        hi: win.hi,
        viewer,
        currentAddr,
        pastAddresses,
        motion: !reducedMotion,
        host: senderHost,
        pictures,
      }),
    [visible, win.lo, win.hi, viewer, currentAddr, pastAddresses, reducedMotion, senderHost, pictures],
  )
  // "Delivered" / "Read" under your newest confirmed message (its own memo:
  // the turn moves with every activity frame, the runs don't).
  const receipt = useMemo(
    () => threadPaneReceipt(visible, { viewer, currentAddr, pastAddresses, turn: liveTurn }),
    [visible, viewer, currentAddr, pastAddresses, liveTurn],
  )
  const early = useTurnWaits(visible)
  const deliveries = useMemo(
    () => threadPaneDeliveries(visible, { viewer, currentAddr, pastAddresses, early }),
    [visible, viewer, currentAddr, pastAddresses, early],
  )
  useThreadSenderAnchor(
    senders.on,
    () => listRef.current,
    () => pinBottomRef.current,
    (top) => {
      savedScrollTopRef.current = top
    },
  )

  function requestOlder(): void {
    const el = listRef.current
    if (!el || !listScrollLive(el)) return
    // Memory first: rows above the window come back before a fetch.
    if (win.growTop()) return
    if (!hasMore || loadingOlder) return
    void loadOlder()
  }

  // The pill's click: smoothly to the bottom (a jump under reduced
  // motion); arriving there pins the list and hides the pill (onScroll).
  // Read far back, the newest rows aren't drawn: the window comes back to
  // them and lands at the bottom at once.
  const drawsNewest = win.drawsNewest
  const toNewest = win.toNewest
  const jumpToBottom = useCallback(() => {
    const el = listRef.current
    if (!el) return
    if (!drawsNewest) {
      pinBottomRef.current = true
      noteBottom(true)
      toNewest(true)
      return
    }
    if (typeof el.scrollTo === 'function') {
      el.scrollTo({ top: el.scrollHeight, behavior: reducedMotion ? 'instant' : 'smooth' })
    } else {
      el.scrollTop = el.scrollHeight
    }
  }, [drawsNewest, toNewest, reducedMotion, noteBottom])

  const scope = threadZenScopeProps(editorFontSize)
  return (
    <div
      className="flex-1 min-h-0 overflow-hidden flex flex-col bg-[var(--color-bg)] selectable-copy chat-thread-selectable"
      data-testid="thread-overlay-pane"
      {...scope}
    >
      <ThreadZenStyles />
      {/* 0.46.1: the agent's open clone proposals (Owner/Admin), Review / Deny. */}
      <CloneProposalsBanner addr={addr} refreshKey={visible.length - outbox.length} />
      {/* The list and the Jump to bottom pill floating over its foot. */}
      <div className="relative flex-1 min-h-0 flex flex-col" data-testid="thread-overlay-list-frame">
      <div
        ref={listRef}
        data-testid="thread-overlay-list"
        data-zen-conversation-body=""
        className="relative flex-1 min-h-0 overflow-y-auto overflow-x-hidden"
        // The browser's own scroll anchoring would fight the pin.
        // In Thread view the floating objects sit over this; their height is on the pane.
        style={{
          padding: THREAD_LIST_PADDING,
          paddingTop: 'calc(14px + var(--thread-float-inset, 0px) + var(--thread-list-top-extra, 0px))',
          [THREAD_LIST_FOOT_VAR]: `${listFoot}px`,
          paddingBottom: `var(${THREAD_LIST_FOOT_VAR})`,
          overflowAnchor: 'none',
          scrollPaddingTop: 'var(--thread-float-inset, 0px)',
          scrollPaddingBottom: `var(${THREAD_LIST_FOOT_VAR})`,
        } as CSSProperties}
        onScroll={(e) => {
          const el = e.currentTarget
          if (!listScrollLive(el)) return
          // Compose grow / split shrink fires scroll before (or instead of)
          // ResizeObserver. Old scrollTop is no longer the bottom; treating
          // that as a user scroll unpins and the latest messages stay put.
          if (lastClientHeightRef.current !== el.clientHeight) {
            lastClientHeightRef.current = el.clientHeight
            if (pinBottomRef.current) {
              el.scrollTop = el.scrollHeight
              savedScrollTopRef.current = el.scrollTop
            }
            return
          }
          if (el.scrollTop <= 16) requestOlder()
          pinBottomRef.current =
            el.scrollHeight - el.scrollTop - el.clientHeight <= THREAD_JUMP_BOTTOM_PX
          noteBottom(pinBottomRef.current)
          savedScrollTopRef.current = el.scrollTop
          win.onScroll()
        }}
      >
        {showLoading && (
          <div
            data-testid="thread-loading"
            role="status"
            className="pointer-events-none absolute inset-0 flex items-center justify-center gap-2 px-6 text-center"
            style={{ color: 'var(--zen-text-muted)' }}
          >
            <div className="flex flex-col items-center">
              <div className="flex items-center gap-2">
                <Spinner />
                <span>{THREAD_LOADING}</span>
              </div>
              {leadNow ? <LeadEmptyIntro lead={leadNow} name={agentName} /> : null}
            </div>
          </div>
        )}
        {failedReason !== null && visible.length === 0 && <ThreadReadFailed reason={failedReason} onRetry={retry} over />}
        {emptyLine && fill === 'empty' && (
          // Absolute over the list so it centers without adding scroll
          // height; pointer-events-none keeps Earlier messages clickable.
          <div
            data-testid="thread-overlay-empty"
            data-zen-thread-empty=""
            className="pointer-events-none absolute inset-0 flex flex-col items-center justify-center px-6 text-center"
            style={{ color: 'var(--zen-text-muted)' }}
          >
            <div className="max-w-[40ch]">{zenEmptyThreadText(agentName?.trim() || 'the agent')}</div>
            {leadNow ? <LeadEmptyIntro lead={leadNow} name={agentName} /> : null}
          </div>
        )}
        <ThreadAttachmentSourceProvider value={attachmentSource}>
        <ThreadSenderAvatarContext.Provider value={ThreadSenderPicture}>
        <ThreadFileActionsProvider value={fileActions}>
        <FileLinkProvider workspace={addr} transport={fileLinkTransport} open={openFileLink}>
        <ThreadJumpContext.Provider value={jumpTo}>
        <ThreadRefProvider seqs={refSeqs} hasMore={hasMore} probe={refProbe} jump={jumpTo}>
          {/* Narrow (< 480px): bubbles use the column (ThreadColumn). */}
          <FoldContext.Provider value={foldHost}>
          <ThreadMessageColumn
            ref={contentRef}
            gap={THREAD_LIST_GAP}
            testId="thread-overlay-column"
            style={threadTextColumnStyle(textCapPx)}
          >
            {/* "Earlier messages" fetches; it shows once the window reaches
                the first message in memory (memory first). */}
            {hasMore && win.drawsOldest && (
              <ThreadLoadOlder loading={loadingOlder} onClick={() => requestOlder()} testId="overlay-load-older" />
            )}
            {failedReason !== null && visible.length > 0 ? (
              <ThreadReadFailed reason={failedReason} onRetry={retry} over={false} />
            ) : (
              error &&
              failedReason === null && (
                <div style={{ color: 'var(--zen-text-muted)', fontSize: '0.85em', textAlign: 'center' }}>{error}</div>
              )
            )}
            <ThreadWindowSpacer px={win.above} gap={THREAD_LIST_GAP} edge="top" />
            {visible.slice(win.lo, win.hi).map((it) => (
              <OverlayRow
                key={it.id}
                item={it}
                viewer={viewer}
                nowSec={nowSec}
                currentAddr={currentAddr}
                pastAddresses={pastAddresses}
                answerById={answerById}
                voidById={voidById}
                cardContext={cardContext}
                onHandoffDecide={handoffDecide}
                handoffRemoteHost={handoffRemoteHost}
                still={win.wasDrawn(it.id) || wasPendingBubble(it.id)}
                sender={senders.slots.get(it.id) ?? null}
                tail={tails.has(it.id)}
                runStart={starts.has(it.id)}
                receipt={receipt?.id === it.id ? receipt.state : null}
                delivery={deliveries.lines.get(it.id) ?? null}
                highlighted={highlight != null && it.seq === highlight && !it.pending}
              />
            ))}
            <ThreadWindowSpacer px={win.below} gap={THREAD_LIST_GAP} edge="bottom" />
          </ThreadMessageColumn>
          </FoldContext.Provider>
        </ThreadRefProvider>
        </ThreadJumpContext.Provider>
        </FileLinkProvider>
        </ThreadFileActionsProvider>
        </ThreadSenderAvatarContext.Provider>
        </ThreadAttachmentSourceProvider>
      </div>
      <span aria-live="polite" className="sr-only" data-thread-delivery-live="">
        {deliveries.spoken}
      </span>
      <ThreadJumpPill
        shown={away && fill === 'some'}
        unseen={unseen}
        sent={sentAway}
        reducedMotion={reducedMotion}
        onJump={jumpToBottom}
        bottom={bottomInset}
      />
      </div>
      {/* TW12: live only, never stored (TW13). With a message box the
          column draws it on the box's top edge (`onTurn`). */}
      {!onTurn && <ZenActivityDrawer turn={liveTurn} onStop={onStop} attached={false} />}
    </div>
  )
})

/** The list shows its last pixel: sticking would write nothing new. */
function atListBottom(el: HTMLElement): boolean {
  return el.scrollHeight - el.scrollTop - el.clientHeight < 1
}

/** A person's post (the compose bar, a Garden widget, `k2 thread` with a
 *  person's token, an app guest): the daemon stamped a person. Older docs
 *  only say `via=compose`; an agent's stamp (0.46.13) is the agent's. */
function isPersonPost(doc: OverlayDoc): boolean {
  return isPersonThreadPost(doc)
}

/** The author line: "You" on the viewer's own post, else the sender's
 *  name (a person's `from` is the daemon's stamp: the owner's linked username, the
 *  Connect username, the guest's username; an agent's is its address). */
export function threadAuthorLabel(
  doc: OverlayDoc,
  viewer: ThreadViewer | null,
  currentAddr?: string,
  pastAddresses?: readonly string[],
): { label: string; mine: boolean } {
  const mine = isOwnThreadPost(doc, viewer)
  // UWB12a: a post a Garden widget sent for a person says which widget;
  // Design notes (D-A10) say "via Design".
  const viaWidget = isPersonPost(doc) ? doc.widget?.widget?.trim() || (doc.design ? 'Design' : '') : ''
  // A name only (a message moved in from an older store) reads as sent.
  const named = doc.senderName?.trim()
  const name = mine
    ? 'You'
    : named
      ? named
      : isPersonPost(doc)
        ? doc.from?.trim() || 'someone'
        : displayThreadAddress(doc.from || '', currentAddr, pastAddresses) || 'unknown'
  return { label: viaWidget ? `${name} · via ${viaWidget}` : name, mine }
}

interface OverlayRowProps {
  item: OverlayThreadItem
  viewer: ThreadViewer | null
  nowSec: number
  currentAddr?: string
  pastAddresses?: readonly string[]
  answerById: (id: string, payload: ThreadAnswerPayload) => unknown
  voidById: (id: string, reason?: string) => Promise<void>
  cardContext: SecretCardContext
  onHandoffDecide: (body: HandoffDecideBody) => Promise<HandoffDecideResult | void>
  handoffRemoteHost: string | null
  still: boolean
  sender: ThreadSenderSlot | null
  tail: boolean
  runStart: boolean
  receipt: ThreadReceipt | null
  delivery: ThreadDelivery | null
  highlighted: boolean
}

/** One Thread row, memoized (0.46.2): a keystroke, an activity frame, a
 *  parent re-render or a re-read that hands back equal messages does not
 *  re-render it (nor parse its Markdown again). The message is compared by
 *  content, everything else by identity (the pane keeps them stable). */
const OverlayRow = memo(
  function OverlayRow({ item, answerById, voidById, ...rest }: OverlayRowProps): JSX.Element {
    const id = item.id
    const onAnswer = useCallback((payload: ThreadAnswerPayload) => answerById(id, payload), [answerById, id])
    const onVoid = useCallback((reason?: string) => voidById(id, reason), [voidById, id])
    return <ThreadItemRow item={item} onAnswer={onAnswer} onVoid={onVoid} {...rest} />
  },
  (a, b) =>
    sameThreadItem(a.item, b.item) &&
    a.viewer === b.viewer &&
    a.nowSec === b.nowSec &&
    a.currentAddr === b.currentAddr &&
    a.pastAddresses === b.pastAddresses &&
    a.answerById === b.answerById &&
    a.voidById === b.voidById &&
    a.cardContext === b.cardContext &&
    a.onHandoffDecide === b.onHandoffDecide &&
    a.handoffRemoteHost === b.handoffRemoteHost &&
    a.still === b.still &&
    a.tail === b.tail &&
    a.runStart === b.runStart &&
    a.receipt === b.receipt &&
    sameDelivery(a.delivery, b.delivery) &&
    a.highlighted === b.highlighted &&
    sameSenderSlot(a.sender, b.sender),
)

export function ThreadItemRow({
  item,
  viewer = OWNER_VIEWER,
  nowSec,
  currentAddr,
  pastAddresses,
  onAnswer,
  onVoid,
  cardContext,
  onHandoffDecide,
  handoffRemoteHost = null,
  still,
  sender = null,
  tail,
  runStart,
  receipt = null,
  delivery = null,
  highlighted = false,
}: {
  item: OverlayThreadItem
  /** Who is looking (`useThreadViewer` on the room's server). Defaults to
   *  the owner on this computer. */
  viewer?: ThreadViewer | null
  nowSec?: number
  /** Q5: an old row stamped with this chat's earlier address shows the
   *  current one (storage keeps what was stamped). */
  currentAddr?: string
  pastAddresses?: readonly string[]
  /** Resolves when the daemon took the answer; throws its refusal. */
  onAnswer?: (payload: ThreadAnswerPayload) => unknown
  onVoid?: (reason?: string) => unknown
  cardContext?: SecretCardContext
  /** A handoff card's decision on the room's server. */
  onHandoffDecide?: (body: HandoffDecideBody) => Promise<HandoffDecideResult | void>
  /** The room's server when this window can't decide there (a remote room). */
  handoffRemoteHost?: string | null
  /** Drawn again by the render window: no message-in animation. */
  still?: boolean
  /** The sender column (more than two people in the Thread). */
  sender?: ThreadSenderSlot | null
  /** The last bubble of its run (threadRuns): Glass draws its tail; yours
   *  has the status line under it. */
  tail?: boolean
  /** The first bubble of its run (threadRuns): another sender's name and
   *  time go over it. Absent: the details under every bubble (no runs). */
  runStart?: boolean
  /** The Thread's receipt sits on this row (threadReceipt). */
  receipt?: ThreadReceipt | null
  /** The agent hasn't got it (threadDelivery). */
  delivery?: ThreadDelivery | null
  /** Just jumped to (threadFocus): highlighted for a moment. */
  highlighted?: boolean
}): JSX.Element {
  const { label: author, mine } = threadAuthorLabel(item.doc, viewer, currentAddr, pastAddresses)
  const now = nowSec ?? Math.floor(Date.now() / 1000)
  const workspace = cardContext?.workspace
  const server = cardContext?.server
  const secret = useMemo(() => ({ workspace, server }), [workspace, server])
  const pending = item.pending
  return (
    <ThreadBubble
      item={item}
      // A pending bubble is always this window's own send.
      mine={pending ? true : mine}
      author={pending ? 'You' : author}
      timeLabel={pending ? pendingTimeLabel(pending.state) : formatRelativeTime(item.doc.created_at, now)}
      viewer={viewer}
      nowSec={now}
      onAnswer={onAnswer}
      onVoid={onVoid}
      // The desktop Thread is where Zen's "More options" leads: the full card.
      secret={secret}
      // Its closed cards dim their question (a Garden's Thread doesn't).
      dimClosedCards
      onHandoffDecide={onHandoffDecide}
      handoffRemoteHost={handoffRemoteHost}
      still={still}
      sender={sender}
      tail={tail}
      runStart={runStart}
      receipt={receipt}
      delivery={delivery}
      highlighted={highlighted}
      pending={pending ? (pending.state === 'failed' ? 'failed' : 'sending') : undefined}
      footer={pending && pending.state !== 'sending' ? <PendingSendActions clientMsgId={pending.clientMsgId} error={pending.error} waiting={pending.state === 'waiting'} /> : undefined}
    />
  )
}

/** A pending bubble's status line: on its way, waiting for the server (it
 *  goes again by itself), or not sent. */
export function pendingTimeLabel(state: 'sending' | 'waiting' | 'failed'): string {
  if (state === 'failed') return 'Not sent'
  if (state === 'waiting') return 'Waiting to send…'
  return 'Sending…'
}

/** Under a waiting or "Not sent" bubble: Retry (now; the same post, the
 *  same id) and Delete. The reason is the hover text. */
function PendingSendActions({ clientMsgId, error, waiting }: { clientMsgId: string; error?: string; waiting?: boolean }): JSX.Element {
  const tip = useTip()
  return (
    <span data-thread-pending-actions="" title={tip(error)}>
      <button
        type="button"
        style={THREAD_LINE_ACTION}
        data-thread-line-action=""
        data-thread-retry=""
        onClick={() => {
          void retryThreadPost(clientMsgId)
        }}
      >
        {waiting ? 'Retry now' : 'Retry'}
      </button>
      {' · '}
      <button type="button" style={THREAD_LINE_ACTION} data-thread-line-action="" data-thread-discard="" onClick={() => discardThreadPost(clientMsgId)}>
        Delete
      </button>
    </span>
  )
}
