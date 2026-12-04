// A DM or a channel in Home's main area (prd-home-people-channels-v1 §8).
//
// It LOOKS like the Thread (Rosson: "almost the same as today's Thread"):
// `ThreadChatScope`, the Thread's bubbles and runs, its message box, the
// render window and the reply chip, all from the Thread kit. Its DATA is
// not the Thread's: DMs and channels come from Sew through this server's
// daemon (`/cli/home-chat/*` and `WS /cli/home-chat/events`), never the
// redb Thread store. Agent Threads stay on redb (§2 non-goals); nothing here
// reads or writes them.
//
// What differs from the Thread:
//   - the activity bar shows who is typing (§9), not agent activity;
//   - reactions under bubbles (§10) and a hover row: React, Reply, ⋯;
//   - Reply: the agent Thread's reply bar on the box's edge (× or Esc), sent as
//     Sew's inline `reference {message_id, kind:"reply"}` (§11); the sent
//     bubble's quote strip jumps to the original, paging back for it;
//   - names over every run in a channel; in a DM only the other person's;
//   - no @mentions to write: `@name` is plain text (D18); a message that
//     mentions the viewer (Sew's `mentions`, or @channel / @here) is marked
//     as such (prd-home-chat-pushes-v1 §12);
//   - on a server with Home chat pushes (`home-chat-push-v1`): the header's
//     Notify menu, and the viewing lease on the events socket while the chat
//     is open and the window visible and focused (HC-15);
//   - a DM has a Call button, the caller's "Calling…" bar, the in-call strip,
//     and each call's record as a line ("Missed call", "Call · 12:04") with
//     Call back, never a bubble (§11a.4);
//   - files (contract-home-chat-attachments-v1, `home-chat-attachments-v1`):
//     the agent chat's own "+", chips and drops (`HomeChatComposeFiles`),
//     uploaded to this server as the person; a message's files drawn by the
//     Thread's own file objects through a Home chat door (`file-objects`).
//
// Opening tells the daemon the chat is on screen (`view`, which subscribes
// typing and joins an open channel not joined yet); it acks the newest
// message while the window has focus. A reopened chat paints this window's
// last copy at once, then reads what came after it.

import { useCallback, useEffect, useMemo, useRef, useState, type JSX } from 'react'
import {
  ThreadChatDraftComposer,
  ThreadChatEmpty,
  ThreadChatNote,
  ThreadChatScope,
  type ThreadChatDraftApi,
} from '@/components/Thread/ThreadChat'
import { THREAD_LIST_GAP, THREAD_LIST_PADDING, ThreadLoadOlder, ThreadWindowSpacer } from '@/components/Thread/ThreadZenKit'
import { ThreadMessageColumn } from '@/components/Thread/ThreadColumn'
import { useThreadTextCapPx } from '@/components/SessionView/useThreadTextCap'
import { threadComposeCapWidth, threadTextColumnStyle } from '@/components/SessionView/threadTextWidth'
import { ThreadReplyBar } from '@/components/Thread/ThreadReplyBar'
import { useRenderWindow } from '@/components/Thread/useRenderWindow'
import { usePrependHold } from '@/components/Thread/usePrependHold'
import { threadRunWindow } from '@/components/Thread/threadRuns'
import { SelectableRegion } from '@/components/common/SelectableText'
import { formatRelativeTime } from '@/lib/format-relative-time'
import { daemonErrorText } from '@/lib/daemon-error'
import { useConnectHostStore } from '@/stores/connect-host'
import { useToastStore } from '@/stores/toast'
import { composePaste } from '@/lib/compose-paste'
import { activeHomeHostKey } from '@/lib/home-address'
import type { HomeChatTarget } from '@/lib/home-chat/address'
import {
  ackHomeChat,
  fetchHomeChatMembers,
  fetchHomeChatMessages,
  fetchHomeChatReactors,
  HOME_CHAT_ATTACHMENTS_FEATURE,
  HOME_CHAT_FILE_LIMITS_DEFAULT,
  mayAttachFiles,
  mentionsMe,
  openHomeChatDm,
  parseHomeChatMessage,
  reactHomeChat,
  sendHomeChatMessage,
  typingHomeChat,
  viewHomeChat,
  type HomeChatMembers,
  type HomeChatMessage,
} from '@/lib/home-chat/api'
import {
  JUMP_MAX_PAGES,
  TYPING_INTERVAL_MS,
  applyAttachmentsFrame,
  applyReactionFrame,
  authorName,
  cachedHomeChat,
  firstLine,
  markDeleted,
  memberNames,
  mergeHomeChatMessages,
  newNonce,
  rememberHomeChat,
  replyPreview,
  toggleReaction,
  undoReaction,
} from '@/lib/home-chat/chat'
import { noteHomeChatSend } from '@/lib/home-chat/stamp'
import { useHomesStore } from '@/stores/homes'
import {
  homeChatRowInviteOnly,
  onHomeChatFrame,
  refreshHomeChatPeople,
  scopeForChatHost,
  typingMembers,
  useHomeChatHost,
  useHomeChatPushOffered,
  useHomeChatStore,
  useHomeChatViewingLease,
} from '@/stores/home-chat'
import { HomeChatNotifyMenu } from './HomeChatNotifyMenu'
import { HomeChatComposeFileChips, useHomeChatComposeFiles } from './HomeChatComposeFiles'
import { ComposeAttachButton } from '@/components/Thread/ComposeAttach'
import { ThreadAttachmentSourceProvider } from '@/components/Thread/ThreadImageObjects'
import { useComposePlusMenu, useComposeStash } from '@/components/PromptStash/composeStash'
import { homeChatAttachmentSource } from '@/lib/home-chat/file-objects'
import { registerLocalFileDropTarget } from '@/lib/local-file-drop-targets'
import { HomeChatMessageRow, JUMP_WASH_MS, type HomeChatRowActions } from './HomeChatMessageRow'
import { HomeChatMembersSheet } from './HomeChatMembersSheet'
import { HomeChatTyping } from './HomeChatTyping'
import { HomeChatChannelGlyph } from './HomeChatGlyphs'
import { DM_LIST_PAD_TOP, DM_LIST_SCROLL_PAD_TOP, HomeChatDmHeader } from './HomeChatDmHeader'
import { ProgressiveHeaderBlur } from '@/components/ui'
import { EyeIcon } from 'lucide-react'
import { K2_ICON_STROKE } from '@/components/icons/K2Icons'
import { HomeChatCallButton, HomeChatCallRecord } from './HomeChatCall'
import { HomeChatRecordingCard, HomeChatRecordingChip, HomeChatTranscriptPanel } from './HomeChatRecording'
import { HomeChatDmCallBars, dmCallButtonState, useDmCall } from './HomeChatCallControls'
import { callRecordLine } from '@/lib/home-chat/calls'
import {
  canShowTranscript,
  fetchHomeChatTranscript,
  liveDmRecording,
  liveDmRecordingTitle,
  parseTranscriptLine,
  recordingCardLine,
  recordingCardView,
  transcriptHeading,
  transcriptRootOf,
  type TranscriptLine,
} from '@/lib/home-chat/recordings'
import { MachineChip } from '@/components/Home/MachineChip'
import { serverLabelFor } from './serverLabel'
import { HomeChatErrorState } from './HomeChatStates'
import { useKeepNewestInView } from './useKeepNewestInView'
import { useCallTileListInset } from '@/components/Voice/useCallTileListInset'
import { formerPersonName } from '@/lib/home-chat/known-names'
import { PRODUCT_NAME } from '@/lib/brand'
import { useTip } from '@/lib/tip'

const PAGE = 50
const DELTA = 100
/** How long a jumped-to message keeps its wash (it fades over JUMP_WASH_MS). */
const FLASH_MS = JUMP_WASH_MS + 200

/** The line above the box when a send fails: the reason, and that the text
 *  waits there (Enter sends it again with the same nonce, so never twice). */
export function homeChatSendFailedLine(reason: string): string {
  const why = reason.trim().replace(/[.\s]+$/, '')
  return `Not sent${why ? ` (${why})` : ''}. It's still in the box: press Enter to retry.`
}

interface PendingReply {
  id: string
  from: string
  text: string
}

export default function HomeChatView({ target }: { target: HomeChatTarget }): JSX.Element {
  const tip = useTip()
  const hostKey = target.hostKey
  const scope = useMemo(() => scopeForChatHost(hostKey), [hostKey])
  const host = useHomeChatHost(hostKey)
  const noteDm = useHomeChatStore((s) => s.noteDm)
  const storedDm = useHomeChatStore((s) => (target.kind === 'person' ? s.byHost[hostKey]?.dms[target.ext] : undefined))
  const conv = target.kind === 'channel' ? target.conv : (storedDm ?? null)
  const [convError, setConvError] = useState<string | null>(null)
  // Try again: bumped to read the chat (and open the DM) again.
  const [attempt, setAttempt] = useState(0)

  // A person row opens (or makes) the DM on first open (§6.2).
  useEffect(() => {
    if (target.kind !== 'person' || storedDm) return
    let alive = true
    setConvError(null)
    openHomeChatDm(scope, target.ext).then(
      (c) => alive && noteDm(hostKey, target.ext, c),
      (e: unknown) => alive && setConvError(daemonErrorText(e) || String(e)),
    )
    return () => {
      alive = false
    }
  }, [target, storedDm, scope, hostKey, noteDm, attempt])

  // Names: this server's people (who wrote each message).
  useEffect(() => {
    void refreshHomeChatPeople(hostKey)
  }, [hostKey])
  const people = host?.people ?? null
  const me = people?.me.memberId ?? null
  const peopleNames = useMemo(() => memberNames(people), [people])
  const person = target.kind === 'person' ? (people?.people.find((p) => p.ext === target.ext) ?? null) : null

  // A channel's own facts: its name, kind, and who may do what.
  const [channel, setChannel] = useState<HomeChatMembers | null>(null)
  const [membersOpen, setMembersOpen] = useState(false)
  const reloadChannel = useCallback(() => {
    if (target.kind !== 'channel') return
    fetchHomeChatMembers(scope, { conv: target.conv }).then(setChannel, (e: unknown) =>
      console.warn('[home-chat] channel facts:', e),
    )
  }, [scope, target])
  useEffect(() => {
    setChannel(null)
    reloadChannel()
  }, [reloadChannel])

  // ── Messages ─────────────────────────────────────────────────────────
  const [messages, setMessages] = useState<HomeChatMessage[] | null>(null)
  // Sew's `my_perms` here (the messages answer, then `perms` frames).
  const [pagePerms, setPagePerms] = useState<string | null>(null)
  const messagesRef = useRef<HomeChatMessage[]>([])
  messagesRef.current = messages ?? []
  const [hasMore, setHasMore] = useState(true)
  const hasMoreRef = useRef(true)
  hasMoreRef.current = hasMore
  const [loadError, setLoadError] = useState<string | null>(null)
  const [loadingOlder, setLoadingOlder] = useState(false)

  useEffect(() => {
    if (!conv) return
    let alive = true
    const cached = cachedHomeChat(hostKey, conv)
    setMessages(cached)
    setHasMore(true)
    setLoadError(null)
    const newest = cached && cached.length > 0 ? cached[cached.length - 1].id : null
    void (async () => {
      try {
        if (newest) {
          // Phone style: paint the copy, then read only what came after it.
          const delta = await fetchHomeChatMessages(scope, conv, { after: newest, limit: DELTA })
          if (!alive) return
          setPagePerms(delta.myPerms ?? null)
          if (delta.messages.length >= DELTA) {
            const page = await fetchHomeChatMessages(scope, conv, { limit: PAGE })
            if (!alive) return
            setMessages(page.messages)
            setHasMore(page.hasMore)
          } else {
            setMessages((prev) => mergeHomeChatMessages(prev ?? [], delta.messages))
          }
        } else {
          const page = await fetchHomeChatMessages(scope, conv, { limit: PAGE })
          if (!alive) return
          setPagePerms(page.myPerms ?? null)
          setMessages(page.messages)
          setHasMore(page.hasMore)
        }
      } catch (e) {
        if (alive) setLoadError(daemonErrorText(e) || String(e))
      }
    })()
    viewHomeChat(scope, conv, true).catch((e: unknown) => console.warn('[home-chat] view:', e))
    return () => {
      alive = false
      viewHomeChat(scope, conv, false).catch(() => undefined)
    }
  }, [conv, hostKey, scope, attempt])

  useEffect(() => {
    if (conv && messages) rememberHomeChat(hostKey, conv, messages)
  }, [conv, hostKey, messages])

  // Pushes: the phone stays quiet for a chat open here (HC-15).
  const pushes = useHomeChatPushOffered(hostKey)
  useHomeChatViewingLease(hostKey, conv, pushes)

  // A DM whose person has left this server's list: their last known name
  // (never "this person" or "Someone"), else "Former member". It heads the
  // DM and names their messages, replies and reactions.
  const goneName = useMemo(() => {
    if (target.kind !== 'person' || person || people === null || target.ext === people.me.ext) return null
    const authors = (messages ?? []).map((x) => x.authorId)
    return formerPersonName(hostKey, target.ext, authors, me) ?? rowLabel(target) ?? 'Former member'
  }, [target, person, people, messages, hostKey, me])
  const names = useMemo(() => {
    if (!goneName) return peopleNames
    const n = new Map(peopleNames)
    for (const x of messages ?? []) if (x.authorId !== me && !n.has(x.authorId)) n.set(x.authorId, goneName)
    return n
  }, [goneName, peopleNames, messages, me])

  // ── A recording's transcript (prd-home-call-recording-v1 §2) ─────────
  // Beside the DM, read as the person: only the two people in it can.
  const [transcript, setTranscript] = useState<{ cardId: string; lines: TranscriptLine[] | null; state: string | null } | null>(null)
  useEffect(() => setTranscript(null), [conv, hostKey])
  const showTranscript = useCallback(
    (cardId: string) => {
      if (!conv) return
      setTranscript({ cardId, lines: null, state: 'Loading…' })
      fetchHomeChatTranscript(scope, conv, cardId).then(
        (lines) => setTranscript((t) => (t && t.cardId === cardId ? { cardId, lines, state: null } : t)),
        (e: unknown) =>
          setTranscript((t) => (t && t.cardId === cardId ? { cardId, lines: null, state: `Couldn't load the transcript (${daemonErrorText(e) || String(e)}).` } : t)),
      )
    },
    [conv, scope],
  )

  // Live frames for this conversation.
  useEffect(() => {
    if (!conv) return
    return onHomeChatFrame(hostKey, (f) => {
      if (!('conv' in f) || f.conv !== conv) return
      if (f.type === 'message' || f.type === 'message_updated') {
        // A recording's transcript line never joins the timeline (HR-10):
        // an open transcript of its card takes it.
        const root = transcriptRootOf(f.message)
        if (root) {
          const line = parseTranscriptLine(f.message)
          if (line) {
            setTranscript((t) =>
              t && t.cardId === root && t.lines && !t.lines.some((l) => l.id === line.id) ? { ...t, lines: [...t.lines, line] } : t,
            )
          }
          return
        }
        // A call's record updates in place (§11a.4).
        const m = parseHomeChatMessage(f.message)
        if (m) setMessages((prev) => mergeHomeChatMessages(prev ?? [], [m]))
      } else if (f.type === 'deleted') {
        setMessages((prev) => (prev ? markDeleted(prev, f.id) : prev))
      } else if (f.type === 'reaction') {
        setMessages((prev) => (prev ? applyReactionFrame(prev, f) : prev))
      } else if (f.type === 'perms') {
        setPagePerms(f.myPerms)
      } else if (f.type === 'attachments_updated') {
        // A thumbnail landed, or a file was removed: its whole list.
        setMessages((prev) => (prev ? applyAttachmentsFrame(prev, f) : prev))
      } else if (f.type === 'member_removed') {
        reloadChannel()
      }
    })
  }, [conv, hostKey, reloadChannel])

  // Read: ack the newest while this window has focus.
  const newestId = messages && messages.length > 0 ? messages[messages.length - 1].id : null
  useEffect(() => {
    if (!conv || !newestId) return
    if (typeof document !== 'undefined' && !document.hasFocus()) return
    ackHomeChat(scope, conv).catch((e: unknown) => console.warn('[home-chat] ack:', e))
  }, [conv, newestId, scope])

  // ── The list (the Thread's render window and runs) ───────────────────
  const scrollRef = useRef<HTMLDivElement | null>(null)
  const followingRef = useRef(true)
  const keys = useMemo(() => (messages ?? []).map((m) => m.id), [messages])
  const win = useRenderWindow({
    room: `home-chat:${hostKey}:${conv ?? ''}`,
    keys,
    scroller: () => scrollRef.current,
    list: () => scrollRef.current?.querySelector<HTMLElement>('[data-thread-column]') ?? null,
    following: () => followingRef.current,
    stick: (el) => {
      el.scrollTop = el.scrollHeight
    },
  })
  // An older page (Earlier messages, a reply's original read back) keeps
  // the message being read where it is.
  usePrependHold({
    keys,
    scroller: () => scrollRef.current,
    rows: () => scrollRef.current?.querySelector<HTMLElement>('[data-thread-column]') ?? null,
    following: () => followingRef.current,
    wrote: win.wrote,
  })
  // The box grows (reply bar, typing line, a longer draft): the newest
  // message stays in view when the list was at it.
  useKeepNewestInView(
    () => scrollRef.current,
    () => followingRef.current,
  )
  // The floating call tile in a bottom corner over the column: room under
  // the newest message, so the tile never covers it.
  const tileInset = useCallTileListInset(
    () => scrollRef.current,
    () => followingRef.current,
  )
  const runInputs = useMemo(
    () => (messages ?? []).map((m) => ({ mine: !!me && m.authorId === me, from: m.authorId, at: m.createdAt })),
    [messages, me],
  )
  const runs = useMemo(() => threadRunWindow(runInputs, win.lo, win.hi), [runInputs, win.lo, win.hi])

  const toNewest = win.toNewest
  const sentRef = useRef(false)
  const prevNewest = useRef<string | null>(null)
  useEffect(() => {
    if (newestId === null || newestId === prevNewest.current) return
    const opening = prevNewest.current === null
    prevNewest.current = newestId
    const sent = sentRef.current
    sentRef.current = false
    if (!opening && !sent && !followingRef.current) return
    followingRef.current = true
    toNewest(true)
    requestAnimationFrame(() => {
      const el = scrollRef.current
      if (el) el.scrollTop = el.scrollHeight
    })
  }, [newestId, toNewest])
  useEffect(() => {
    prevNewest.current = null
  }, [conv])

  /** Read one page older than the oldest loaded; the merged list. */
  const loadOlder = useCallback(async (): Promise<HomeChatMessage[]> => {
    const list = messagesRef.current
    if (!conv || list.length === 0 || !hasMoreRef.current) return list
    const page = await fetchHomeChatMessages(scope, conv, { before: list[0].id, limit: PAGE })
    const merged = mergeHomeChatMessages(messagesRef.current, page.messages)
    messagesRef.current = merged
    hasMoreRef.current = page.hasMore
    setMessages(merged)
    setHasMore(page.hasMore)
    return merged
  }, [conv, scope])

  const growTop = win.growTop
  const onLoadOlder = useCallback(async () => {
    if (growTop() || loadingOlder) return
    setLoadingOlder(true)
    try {
      // The page keeps the message being read where it is (usePrependHold).
      await loadOlder()
    } catch (e) {
      setLoadError(daemonErrorText(e) || String(e))
    } finally {
      setLoadingOlder(false)
    }
  }, [growTop, loadingOlder, loadOlder])

  // ── Jump to a reply's original (§11) ─────────────────────────────────
  const [flashId, setFlashId] = useState<string | null>(null)
  const [jumpMiss, setJumpMiss] = useState<string | null>(null)
  const show = win.show
  const jump = useCallback(
    async (id: string, pages = JUMP_MAX_PAGES) => {
      setJumpMiss(null)
      let list = messagesRef.current
      let read = 0
      try {
        while (!list.some((m) => m.id === id) && hasMoreRef.current && read < pages) {
          list = await loadOlder()
          read += 1
        }
      } catch (e) {
        setLoadError(daemonErrorText(e) || String(e))
        return
      }
      if (!list.some((m) => m.id === id)) {
        // Read back to the first message without it: it is gone.
        setJumpMiss(hasMoreRef.current ? id : `gone:${id}`)
        return
      }
      followingRef.current = false
      show(id)
      requestAnimationFrame(() => {
        const el = scrollRef.current?.querySelector<HTMLElement>(`[data-home-chat-message][data-zen-message="${id}"]`)
        el?.scrollIntoView?.({ block: 'center' })
        setFlashId(id)
        setTimeout(() => setFlashId((cur) => (cur === id ? null : cur)), FLASH_MS)
      })
    },
    [loadOlder, show],
  )

  // ── Reply, react, who ────────────────────────────────────────────────
  const [reply, setReply] = useState<PendingReply | null>(null)
  const inputRef = useRef<HTMLTextAreaElement | null>(null)
  const actions = useMemo<HomeChatRowActions>(
    () => ({
      reply: (m) => {
        setReply({ id: m.id, from: authorName(m.authorId, me, names), text: m.body })
        requestAnimationFrame(() => inputRef.current?.focus())
      },
      react: (msgId, emoji) => {
        if (!conv) return
        const t = toggleReaction(messagesRef.current, msgId, emoji)
        setMessages(t.messages)
        reactHomeChat(scope, { conv, msg: msgId, emoji, on: t.on }).then(
          (m) => m && setMessages((prev) => mergeHomeChatMessages(prev ?? [], [m])),
          (e: unknown) => {
            // Refused: the chip goes back as it was (it fades if it was
            // new), with a quiet note; the composer's send line is for
            // messages.
            setMessages((prev) => (prev ? undoReaction(prev, msgId, emoji, t.on) : prev))
            const why = (daemonErrorText(e) || String(e)).trim().replace(/[.\s]+$/, '')
            useToastStore.getState().addToast(`Couldn't ${t.on ? 'add' : 'remove'} your reaction${why ? ` (${why})` : ''}`, 'warning')
          },
        )
      },
      jump: (id) => void jump(id),
      who: async (msgId, emoji) => {
        const ids = await fetchHomeChatReactors(scope, msgId, emoji)
        return ids.map((id) => authorName(id, me, names))
      },
    }),
    [conv, scope, me, names, jump],
  )

  // ── Typing (§9) ──────────────────────────────────────────────────────
  const typingNow = useHomeChatStore((s) => (conv ? s.typing[`${hostKey}|${conv}`] : undefined))
  const typingNames = useMemo(() => {
    if (!conv || !typingNow) return []
    return typingMembers({ [`${hostKey}|${conv}`]: typingNow }, hostKey, conv, Date.now())
      .filter((m) => m !== me)
      .map((m) => authorName(m, me, names))
  }, [typingNow, hostKey, conv, me, names])
  const lastTyping = useRef(0)
  const onDraftChange = useCallback(
    (text: string) => {
      if (!conv || !text.trim()) return
      const now = Date.now()
      if (now - lastTyping.current < TYPING_INTERVAL_MS) return
      lastTyping.current = now
      typingHomeChat(scope, conv).catch(() => undefined)
    },
    [conv, scope],
  )

  // ── Send ─────────────────────────────────────────────────────────────
  const draftApi = useRef<ThreadChatDraftApi>(null)
  const [busy, setBusy] = useState(false)
  const [sendError, setSendError] = useState<string | null>(null)
  const retryRef = useRef<{ conv: string; text: string; nonce: string } | null>(null)
  // Files (contract-home-chat-attachments-v1): the agent chat's attach.
  const [fileError, setFileError] = useState<string | null>(null)
  const filesFeature = scope.serverSupports(HOME_CHAT_ATTACHMENTS_FEATURE)
  const fileLimits = host?.status?.files ?? HOME_CHAT_FILE_LIMITS_DEFAULT
  const [filesBlocked, setFilesBlocked] = useState(true)
  const composeFiles = useHomeChatComposeFiles({ scope, conv, on: filesFeature && !filesBlocked, limits: fileLimits, onError: setFileError })
  const send = useCallback(
    (draft: string) => {
      const text = draft.trim()
      const ids = composeFiles.ids()
      if ((!text && ids.length === 0) || busy || !conv || composeFiles.uploading) return
      const kept = retryRef.current
      const key = `${text}\u0000${ids.join(',')}`
      const nonce = kept && kept.conv === conv && kept.text === key ? kept.nonce : newNonce()
      retryRef.current = { conv, text: key, nonce }
      setBusy(true)
      setSendError(null)
      setFileError(null)
      sendHomeChatMessage(scope, { conv, text, nonce, replyTo: reply?.id ?? null, attachments: ids })
        .then((m) => {
          retryRef.current = null
          draftApi.current?.set('')
          composeFiles.clear()
          setReply(null)
          sentRef.current = true
          if (m) setMessages((prev) => mergeHomeChatMessages(prev ?? [], [m]))
          noteHomeChatSend(target)
        })
        .catch((e: unknown) => setSendError(daemonErrorText(e) || String(e)))
        .finally(() => setBusy(false))
    },
    [busy, conv, scope, reply, target, composeFiles],
  )
  // The "+" menu: the agent chat's (Attach a file or image, Save to stash).
  const plusMenu = useComposePlusMenu()
  const plusRef = useRef<HTMLButtonElement | null>(null)
  const stash = useComposeStash({ scope, agent: null })
  // A message's files, read through this server's Home chat door.
  const fileSource = useMemo(
    () => homeChatAttachmentSource(scope, (id) => messagesRef.current.find((m) => m.id === id)?.attachments),
    [scope],
  )
  // Finder drops anywhere on the chat (Tauri owns them): this box's files.
  const [paneEl, setPaneEl] = useState<HTMLDivElement | null>(null)
  const addDroppedPaths = composeFiles.addPaths
  useEffect(() => {
    if (!paneEl || !filesFeature || filesBlocked) return
    return registerLocalFileDropTarget(paneEl, (paths) => void addDroppedPaths(paths))
  }, [paneEl, filesFeature, filesBlocked, addDroppedPaths])

  // ── Header and state ─────────────────────────────────────────────────
  const connectedKey = useConnectHostStore((s) => activeHomeHostKey(s.activeHost))
  const hosts = useConnectHostStore((s) => s.hosts)
  const place = hostKey === connectedKey ? null : serverLabelFor(hostKey, hosts)
  const status = host?.status ?? null
  const chatOff = status !== null && !status.on
  const archived = channel?.state === 'archived'
  // A DM whose other side left this server's list (disabled or removed) is
  // read-only (HP-13); the daemon refuses its sends too.
  const personGone = target.kind === 'person' && people !== null && person === null && target.ext !== people.me.ext
  const readOnly = archived || personGone
  // A DM: their name; once they have left, goneName. Before the people
  // list answers, the row's name or the last one seen.
  const title =
    target.kind === 'person'
      ? (person?.displayName ?? goneName ?? rowLabel(target) ?? formerPersonName(hostKey, target.ext, [], me) ?? 'Direct message')
      : (channel?.name ?? rowLabel(target) ?? 'this channel')
  const nowSec = Math.floor(Date.now() / 1000)
  const dm = target.kind === 'person'
  // DM calls (§11a): the Call button says why when it can't call.
  const dmCallHere = useDmCall(hostKey, dm ? conv : null, title, me)
  // A recording that runs now, as Sew says it, the same for both people:
  // this device's call when it has one, else the DM's newest card that
  // hasn't stopped (on the call from another device, the web client, or
  // just reading the DM).
  const cardRec = dm ? liveDmRecording(messages) : null
  const callRec = dmCallHere.strip?.recording?.badge ? dmCallHere.strip.recording : null
  const liveRec = callRec
    ? { title: callRec.badge ?? 'Recording', startedAt: callRec.startedAt ?? null }
    : cardRec
      ? {
          title: liveDmRecordingTitle(
            cardRec.card.recording,
            cardRec.card.recording?.startedBy ? authorName(cardRec.card.recording.startedBy, me, names) : null,
            cardRec.startedAt,
          ),
          startedAt: cardRec.startedAt,
        }
      : null
  const dmCall =
    liveRec && dmCallHere.strip && !callRec
      ? {
          ...dmCallHere,
          strip: {
            ...dmCallHere.strip,
            recording: { canRecord: false, canStop: false, ...dmCallHere.strip.recording, badge: liveRec.title, startedAt: liveRec.startedAt },
          },
        }
      : dmCallHere
  const callBlocked = !dm
    ? null
    : chatOff
      ? status?.reason === 'mac'
        ? 'calls need a Linux server'
        : 'chat is off on this server'
      : readOnly
        ? 'this conversation is read-only'
        : !conv || !me
          ? 'opening the conversation'
          : null
  // The agent Thread's text width (Settings: Thread text width), one limit.
  const textCap = useThreadTextCapPx()
  const composeCap = threadComposeCapWidth(textCap)
  const chatState: 'loading' | 'error' | 'off' | null = chatOff
    ? 'off'
    : convError || loadError
      ? 'error'
      : messages === null
        ? 'loading'
        : null
  // No files into a read-only conversation, or one not there yet.
  const blockFiles = readOnly || chatState !== null
  useEffect(() => setFilesBlocked(blockFiles), [blockFiles])
  const filesOn = filesFeature && !blockFiles
  // The + shows unless Sew says this person can't attach here (ATTACH_FILES,
  // bit 64, clear); unknown perms show it and Sew's answer decides.
  const summaryPerms = host?.summary?.convs.find((r) => r.conv === conv)?.myPerms ?? null
  const attachAllowed = !filesFeature || mayAttachFiles(pagePerms ?? summaryPerms)
  const filesHere = filesOn && attachAllowed

  return (
    // Glass: the chat is one tile on the canvas, like an agent's chat under
    // its tabs (the page gives the window inset and the pane gap). Terminal
    // draws no tile, so it looks as before there.
    <div
      className="relative flex h-full w-full flex-1 flex-col overflow-hidden"
      data-testid="home-chat-view"
      data-kind={target.kind}
      data-material="tile"
      data-clip=""
      data-home-chat-tile=""
    >
      {/* A DM's header is the agent Thread's (HomeChatDmHeader), floating
          over the conversation below; a channel keeps its bar. */}
      {!dm && (
      <div className="flex items-center gap-2 border-b border-[var(--color-border)] px-4 py-2.5" data-testid="home-chat-header">
        {/* The row's glyph: `#` open, a lock invite-only. */}
        <span className="inline-flex text-[var(--color-text-secondary)]" data-testid="home-chat-header-glyph">
          <HomeChatChannelGlyph inviteOnly={channel ? !channel.open : homeChatRowInviteOnly(host, target)} size={15} />
        </span>
        <span className="truncate text-sm text-[var(--color-text-primary)]" data-testid="home-chat-title">
          {title}
        </span>
        {place !== null && <MachineChip place={place} />}
        {channel && channel.agents.length > 0 && (
          <span className="inline-flex items-center gap-1 type-hint text-[var(--color-text-secondary)]" data-testid="home-chat-agent-eye" title={tip('Agents with access can read this channel')}>
            <EyeIcon size={13} strokeWidth={K2_ICON_STROKE} aria-hidden="true" />
            {channel.agents.length === 1 ? '1 agent can read' : `${channel.agents.length} agents can read`}
          </span>
        )}
        <div className="flex-1" />
        {pushes && !chatOff && <HomeChatNotifyMenu hostKey={hostKey} conv={conv} kind="channel" />}
        {target.kind === 'channel' && (
          <button
            type="button"
            className="k2-focus rounded-[var(--radius-field)] px-2 py-1 text-[11px] text-[var(--color-text-secondary)] hover:bg-[var(--color-row-hover)]"
            data-testid="home-chat-members-button"
            onClick={() => setMembersOpen(true)}
          >
            Members{channel ? ` · ${channel.people.length}` : ''}
          </button>
        )}
      </div>
      )}
      {dm && <HomeChatDmCallBars view={dmCall} name={title} hostKey={hostKey} conv={conv} />}
      {membersOpen && target.kind === 'channel' && (
        <HomeChatMembersSheet target={target} onClose={() => setMembersOpen(false)} onChanged={reloadChannel} />
      )}

      <div ref={setPaneEl} className={dm ? 'relative flex min-h-0 flex-1' : 'flex min-h-0 flex-1'} data-home-chat-pane="">
      {dm && (
        <HomeChatDmHeader
          name={title}
          address={target.address}
          username={person?.username ?? title}
          picture={person?.picture ?? null}
          server={place}
          left={
            <>
              {pushes && !chatOff && <HomeChatNotifyMenu hostKey={hostKey} conv={conv} kind="dm" floating />}
              {liveRec ? <HomeChatRecordingChip title={liveRec.title} /> : null}
            </>
          }
          right={<HomeChatCallButton disabledReason={callBlocked} state={dmCallButtonState(dmCall)} onCall={dmCall.call} />}
        />
      )}
      {dm && <ProgressiveHeaderBlur />}
      <ThreadAttachmentSourceProvider value={filesFeature ? fileSource : null}>
      <ThreadChatScope
        className="flex min-h-0 min-w-0 flex-1 flex-col"
        style={{ background: 'var(--zen-canvas)' }}
        testId="home-chat-thread"
        // A file dropped anywhere on the chat attaches, as on the box.
        onDropFiles={filesHere ? composeFiles.onDropFiles : undefined}
      >
        <SelectableRegion className="flex min-h-0 flex-1 flex-col">
          <div
            ref={scrollRef}
            className="min-h-0 flex-1 overflow-y-auto overflow-x-hidden"
            data-zen-conversation-body=""
            style={{
              padding: THREAD_LIST_PADDING,
              ...(dm ? { paddingTop: DM_LIST_PAD_TOP, scrollPaddingTop: DM_LIST_SCROLL_PAD_TOP } : {}),
              paddingBottom: Math.max(8, tileInset),
              overflowAnchor: 'none',
            }}
            onScroll={(e) => {
              const el = e.currentTarget
              if (el.clientHeight > 0) followingRef.current = el.scrollHeight - el.scrollTop - el.clientHeight <= 32
              win.onScroll()
            }}
          >
            {chatState === 'off' ? (
              <ThreadChatEmpty testId="home-chat-off">
                <p>No chat on this server.</p>
              </ThreadChatEmpty>
            ) : chatState === 'error' ? (
              <HomeChatErrorState
                reason={convError ?? loadError}
                onRetry={() => {
                  setConvError(null)
                  setLoadError(null)
                  setAttempt((n) => n + 1)
                }}
              />
            ) : chatState === 'loading' ? (
              <ThreadChatEmpty testId="home-chat-loading">
                <p>Loading…</p>
              </ThreadChatEmpty>
            ) : messages && messages.length === 0 ? (
              <ThreadChatEmpty testId="home-chat-empty">
                <p style={{ color: 'var(--zen-text)' }}>No messages yet</p>
                <p className="mt-1">{dm ? `Send ${title} a message.` : `Messages here go to everyone in ${title}.`}</p>
              </ThreadChatEmpty>
            ) : messages ? (
              <ThreadMessageColumn gap={THREAD_LIST_GAP} testId="home-chat-column" style={threadTextColumnStyle(textCap)}>
                {hasMore && win.drawsOldest && (
                  <ThreadLoadOlder loading={loadingOlder} onClick={() => void onLoadOlder()} testId="home-chat-load-older" />
                )}
                <ThreadWindowSpacer px={win.above} gap={THREAD_LIST_GAP} edge="top" />
                {messages.slice(win.lo, win.hi).map((m, j) => {
                  if (m.recording) {
                    const r = m.recording
                    const starter = r.startedBy ? (me !== null && r.startedBy === me ? 'you' : authorName(r.startedBy, me, names)) : null
                    return (
                      <div key={m.id} data-home-chat-message="" data-zen-message={m.id}>
                        <HomeChatRecordingCard
                          view={recordingCardView(r, starter)}
                          label={recordingCardLine(r, starter)}
                          timeLabel={formatRelativeTime(m.createdAt, nowSec)}
                          onShowTranscript={canShowTranscript(r) ? () => showTranscript(m.id) : undefined}
                        />
                      </div>
                    )
                  }
                  if (m.call) {
                    return (
                      <div key={m.id} data-home-chat-message="" data-zen-message={m.id}>
                        <HomeChatCallRecord
                          line={callRecordLine(m.call, me)}
                          timeLabel={formatRelativeTime(m.createdAt, nowSec)}
                          onCallBack={dm && callBlocked === null ? dmCall.call : undefined}
                        />
                      </div>
                    )
                  }
                  const mine = !!me && m.authorId === me
                  // In a DM only the other person's name shows (§8.2).
                  const author = mine ? 'You' : authorName(m.authorId, me, names)
                  const original = m.replyTo ? messages.find((x) => x.id === m.replyTo) : undefined
                  return (
                    <HomeChatMessageRow
                      key={m.id}
                      m={m}
                      mine={mine}
                      author={author}
                      timeLabel={formatRelativeTime(m.createdAt, nowSec)}
                      still={win.wasDrawn(m.id)}
                      runStart={runs.starts[j]}
                      tail={runs.ends[j]}
                      reply={m.replyTo ? replyPreview(original, me, names) : null}
                      flash={flashId === m.id}
                      mention={mentionsMe(m, me)}
                      readOnly={readOnly || chatOff}
                      actions={actions}
                    />
                  )
                })}
                <ThreadWindowSpacer px={win.below} gap={THREAD_LIST_GAP} edge="bottom" />
              </ThreadMessageColumn>
            ) : null}
          </div>
        </SelectableRegion>

        {/* The box caps with the column, as the agent Thread's does. */}
        <div className="flex-shrink-0" data-testid="home-chat-compose-cap" style={{ width: '100%', maxWidth: composeCap, marginInline: 'auto' }}>
        {readOnly ? (
          <ThreadChatNote testId="home-chat-readonly">
            {archived ? 'This channel is archived: it is read-only.' : 'This person is no longer on this server: the conversation is read-only.'}
          </ThreadChatNote>
        ) : (
          <ThreadChatDraftComposer
            key={`${hostKey}|${conv ?? target.address}`}
            apiRef={draftApi}
            initialValue=""
            onDraftChange={onDraftChange}
            testId="home-chat-compose"
            inputTestId="home-chat-input"
            sendTestId="home-chat-send"
            onSend={send}
            busy={busy || composeFiles.uploading}
            disabled={chatState !== null}
            canSendEmpty={composeFiles.files.length > 0}
            tools={
              attachAllowed ? (
              <>
                <ComposeAttachButton
                  menuOpen={plusMenu.menuOpen}
                  buttonRef={plusRef}
                  disabled={chatState !== null}
                  testId="home-chat-plus"
                  onClick={() =>
                    plusMenu.open(plusRef.current, {
                      attach: {
                        onPick: composeFiles.pick,
                        enabled: filesOn && !busy,
                        why: filesOn ? null : `This server’s ${PRODUCT_NAME} doesn’t take files in Home chat yet (it needs 0.46.18).`,
                      },
                      canStash: !stash.saving && (draftApi.current?.get() ?? '').trim().length > 0,
                      chord: stash.chord,
                      onStash: () => {
                        const text = draftApi.current?.get() ?? ''
                        void stash.save({ text }).then((ok) => {
                          if (ok) draftApi.current?.set('')
                        })
                      },
                    })
                  }
                />
                {filesOn ? composeFiles.fileInput : null}
              </>
              ) : undefined
            }
            onDropFiles={filesHere ? composeFiles.onDropFiles : undefined}
            inputRef={inputRef}
            placeholder={dm ? `Message ${title}` : `Message #${title}`}
            // Files on (Home chat attachments): the compose bar's + takes a
            // pasted file. Where this server takes no files yet, a pasted
            // image says so instead of vanishing; text beside it still
            // pastes.
            onPaste={
              filesHere
                ? composeFiles.onPaste
                : (e) => {
                    const pasted = composePaste(e.clipboardData)
                    if (!pasted) return
                    if (!pasted.keepText) e.preventDefault()
                    useToastStore.getState().addToast(HOME_CHAT_NO_FILES, 'warning')
                  }
            }
            onKeyDown={(e) => {
              if (e.key === 'Escape' && reply) {
                e.preventDefault()
                e.stopPropagation()
                setReply(null)
              }
            }}
            // The activity bar's place: who is typing (§9), never agent work.
            // Always there and of no height, so the box never moves.
            drawer={<HomeChatTyping names={typingNames} under={reply !== null} />}
            // The agent Thread's reply bar, on the box's edge (× or Esc).
            chips={
              reply || composeFiles.files.length > 0 ? (
                <>
                  {reply ? (
                    <ThreadReplyBar
                      target={{ id: reply.id, seq: 0, from: reply.from, addr: '', text: firstLine(reply.text) || reply.text, part: false }}
                      onCancel={() => setReply(null)}
                    />
                  ) : null}
                  <HomeChatComposeFileChips files={composeFiles.files} onRemove={composeFiles.remove} />
                </>
              ) : undefined
            }
            above={
              <>
                {jumpMiss && (
                  <ThreadChatNote testId="home-chat-jump-miss">
                    {jumpMiss.startsWith('gone:') ? (
                      'Original message deleted.'
                    ) : (
                      <>
                        Original not loaded.{' '}
                        <button type="button" className="underline" data-testid="home-chat-jump-more" onClick={() => void jump(jumpMiss)}>
                          Load it
                        </button>
                      </>
                    )}
                  </ThreadChatNote>
                )}
                {sendError && (
                  <ThreadChatNote error testId="home-chat-send-error">
                    {homeChatSendFailedLine(sendError)}
                  </ThreadChatNote>
                )}
                {fileError && (
                  <ThreadChatNote error testId="home-chat-file-error">
                    {fileError}
                  </ThreadChatNote>
                )}
              </>
            }
          />
        )}
        </div>
      </ThreadChatScope>
      </ThreadAttachmentSourceProvider>
      {transcript && (
        <HomeChatTranscriptPanel
          heading={transcriptHeading(messages?.find((m) => m.id === transcript.cardId) ?? null)}
          lines={transcript.lines}
          state={transcript.state}
          personOf={(id) => {
            const p = people?.people.find((x) => x.memberId === id)
            const name = me !== null && id === me ? 'You' : authorName(id, me, names)
            return { name, username: p?.username ?? name, picture: p?.picture ?? null }
          }}
          onClose={() => setTranscript(null)}
        />
      )}
      </div>
    </div>
  )
}

/** What a file pasted into a DM or channel box says: they send text only. */
export const HOME_CHAT_NO_FILES = 'Pictures and files can’t be sent in DMs and channels yet. Send them in an agent’s Thread.'

/** The name the row was added with (a hint, until the server answers). */
function rowLabel(target: HomeChatTarget): string | null {
  for (const h of useHomesStore.getState().homes) {
    const row = h.rows.find((r) => r.address === target.address)
    if (row?.label) return row.label
  }
  return null
}
