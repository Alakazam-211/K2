// Projects V1 P6 (prd-projects-v1 §6.4, reshaped by §6.7.3) — the
// project chat as a full-height RIGHT-HAND side panel of the dashboard
// area (was a bottom drawer). Since 0.46.1 its stream
// and message box are the Thread's (`components/Thread/ThreadChat`): the
// Thread's bubbles, "author · time", markdown, list spacing, message box
// and round Send, in every K2 Style. Data, routes, unread/mute and the PoC
// delivery are unchanged.
//
//   - ONE message stream per project, oldest-first, author-attributed
//     ('owner' renders as "You", on the right in the accent). The
//     chat is per-PROJECT: the panel renders across all dashboard tabs
//     (mounted beside the tab area, never per-dashboard).
//   - Opens on the recent tail (GET messages, default 20); "Show
//     earlier" widens the tail window (`limit` stepping — the route has
//     no `before` param) up to the daemon's 500 cap, preserving scroll.
//   - Live: `project-group:message-created` bumps the store messageRevision;
//     the panel coalesce-refetches on a trailing 300ms window (N rapid
//     messages → ONE fetch — the FeedbackItemView idiom). DRAFT
//     PROTECTION: the composer draft lives in panel-local state;
//     refetches only ever replace `messages`.
//   - Composer posts as the human owner (`author` omitted → the daemon
//     defaults 'owner'). Enter sends and Shift+Enter is a new line (the
//     Thread's keys); ⌘/Ctrl+Enter still sends. The msg response's delivery outcome renders the §6.4
//     line under the sent message: "delivered to <PoC>" / "PoC session
//     unreachable" (mapping in project-chat.ts).
//   - Open/closed rides store.chatCollapsed (persisted per client,
//     §6.7.3): the PARENT gates the mount on it, and the top-bar toggle
//     carries the unread dot while closed. The seen semantics are
//     unchanged — a mounted panel means the messages are on screen.
//   - Connect role gates the composer (not window-mode): Owner/Admin/
//     Member can post; Viewer reads only. Fail-closed while role loads.
//   - Unread (thread-read-v1, 0.46.1): while the panel is on screen (the
//     Projects page open on this group, the panel open) and the window is
//     focused, the newest message's seq past the daemon's read cursor is
//     posted as read (`useAutoMarkRead`). The header's bell mutes the
//     chat for this person (a grey dot, out of the badge).

import React, { useCallback, useEffect, useMemo, useRef, useState } from 'react'
import { useProjectGroupsStore } from '@/stores/project-groups'
import { usePageViewStore } from '@/stores/page-view'
import { useAutoMarkRead } from '@/stores/unread'
import { MuteToggleButton } from '@/components/common/UnreadBadge'
import { ProjectStateCard, StateCanvas, StateRetry } from './StateCard'
import { formatRelativeTime } from '@/lib/format-relative-time'
import { fetchViewerRole } from '@/components/Presence/PresenceKickButton'
import {
  fetchProjectGroupMessages,
  postProjectGroupMessage,
  type ProjectGroupMessage,
  type ProjectGroupShow,
} from './projects-api'
import {
  MESSAGES_DEFAULT_LIMIT,
  canLoadEarlier,
  canPostProjectChat,
  clampChatPanelWidth,
  composerPlaceholder,
  deliveredLine,
  mergeMessages,
  nextEarlierLimit,
  pocLabel,
  type ConnectRole,
} from './project-chat'
import {
  SelectableRegion,
  clearStuckBodyUserSelect,
} from '@/components/common/SelectableText'
import {
  ThreadChatBubble,
  ThreadChatDraftComposer,
  ThreadChatEmpty,
  ThreadChatNote,
  ThreadChatScope,
  type ThreadChatDraftApi,
} from '@/components/Thread/ThreadChat'
import { THREAD_LIST_GAP, THREAD_LIST_PADDING, ThreadLoadOlder, ThreadWindowSpacer } from '@/components/Thread/ThreadZenKit'
import { ThreadMessageColumn } from '@/components/Thread/ThreadColumn'
import { useRenderWindow } from '@/components/Thread/useRenderWindow'
import { usePrependHold } from '@/components/Thread/usePrependHold'
import { threadRunWindow } from '@/components/Thread/threadRuns'
import { useFollowOnResize } from '@/hooks/useStickToBottom'
import { useChatSessionTurn, type ChatSessionTarget } from '@/components/Thread/sessionTurn'
import { ZenActivityDrawer } from '@/components/Zen/widgets/ZenActivityDrawer'
import { useIsYouAuthor } from '@/components/Settings/sections/useNotifyPrefs'
import { hasSelectionWithin } from '@/components/FileViewerPane/FileViewerPane'
import {
  clearProjectChatDraft,
  getProjectChatDraft,
  setProjectChatDraft,
} from '@/lib/composer-drafts'
import { primaryScope, type ServerScope } from '@/kessel/server-scope'
import { hostPool } from '@/lib/host-pool-instance'
import { savedHostForKey } from '@/lib/host-key'
import { useConnectHostStore } from '@/stores/connect-host'
import { onProjectGroupsChanged } from '@/stores/session-events'
import {
  ConnectedStashDrawer,
  StashDrawerSlot,
  isComposeStashChord,
  useComposePlusMenu,
  useComposeStash,
  useStashDrawerPresence,
  useStashItems,
} from '@/components/PromptStash/composeStash'
import { insertStashBelow, stashBody, type StashRecord } from '@/lib/prompt-stash/record'
import { usePromptStashStore } from '@/stores/prompt-stash'
import { useToastStore } from '@/stores/toast'
import { ComposeAttachButton } from '@/components/Thread/ComposeAttach'
import { WorkspaceFileLinks } from '@/components/common/WorkspaceFileLinks'
import { remoteFileRoom } from './open-agent-on-home'
import { plainLabel } from '@/lib/home-projects-view'
import { memberDisplayName } from './ProjectAgentsSection'
import { newClientMsgId, POST_IDEMPOTENCY_FEATURE } from '@/components/SessionView/threadOutbox'
import { clientToCssPx } from '@/lib/app-zoom'
import { PROJECT_BAR_ROW_HEIGHT } from './project-bar-height'
import { TILE_FOOT_CLIP } from '@/components/ui'
import { PRODUCT_NAME } from '@/lib/brand'
import { useTip } from '@/lib/tip'

// Resize-handle hit-area thickness (px), centered on the panel's left
// border (the dashboard's DIVIDER_HIT_PX idiom).
const RESIZE_HIT_PX = 7

/** The delivered line's style: one object (the memoized bubble compares
 *  its footer's props). */
const DELIVERY_STYLE: React.CSSProperties = { fontStyle: 'italic' }

/** The most recent post's delivery outcome, rendered under its message. */
interface LastPost {
  messageId: string
  delivered: boolean
  deliveryReason: string | null
}

/** A login role as the chat knows it, or null. */
function asConnectRole(role: string | null | undefined): ConnectRole | null {
  return role === 'owner' || role === 'admin' || role === 'member' ? role : null
}

export default function ProjectChatPanel({
  show,
  scope: scopeProp,
  serverLabel,
  shown,
}: {
  show: ProjectGroupShow
  /** The project's server (Home: an added project on another server); the
   *  window's when left out. Every read and post goes there. */
  scope?: ServerScope
  /** That server's name, for the message box ("on <server>"). */
  serverLabel?: string
  /** On screen, decided by the caller (Home's added project); else the
   *  Projects page's selection. */
  shown?: boolean
}): React.JSX.Element {
  const tip = useTip()
  // Another server's project (opened from Home): its own events, role,
  // read state and "you"; this window's stores never learn about it.
  const otherServer = scopeProp !== undefined && !scopeProp.isWindowHost()
  // Another server's chat: a file link opens in its Point of Contact's room
  // on that server (Home shows it), never in the window's room.
  const pocFileRoom = useMemo(() => {
    if (!otherServer || !scopeProp) return undefined
    const poc = show.members.find((m) => m.workspaceId === show.pocWorkspaceId)
    if (!poc) return () => Promise.resolve(null)
    const hostKey = scopeProp.hostKey
    return () => remoteFileRoom({ name: poc.name ?? poc.agentName, workspaceId: poc.workspaceId, label: memberDisplayName(poc) }, hostKey)
  }, [otherServer, scopeProp, show.members, show.pocWorkspaceId])
  const scopeRef = useRef<ServerScope | undefined>(scopeProp)
  scopeRef.current = scopeProp
  const chatScope = useCallback((): ServerScope => scopeRef.current ?? primaryScope(), [])
  // Chat lines only (0.46.1): structural project changes no longer bump
  // this, and chat lines no longer bump the structural `revision`.
  const windowRevision = useProjectGroupsStore((s) => s.messageRevision)
  const [otherRevision, setOtherRevision] = useState(0)
  useEffect(() => {
    if (!otherServer || !scopeProp) return
    return onProjectGroupsChanged(scopeProp, (reason, groupId) => {
      if (reason === 'message-created' && (!groupId || groupId === show.id)) setOtherRevision((n) => n + 1)
    })
  }, [otherServer, scopeProp, show.id])
  const revision = otherServer ? otherRevision : windowRevision
  // "You": `owner`, plus the logins linked to the owner when this viewer
  // is the owner person (the owner's phone and laptop are one person). On
  // another server, the login this window holds there.
  const windowIsYou = useIsYouAuthor()
  const otherLogin = useConnectHostStore((s) =>
    otherServer && scopeProp ? (savedHostForKey(s.hosts, scopeProp.hostKey)?.username ?? '').trim().toLowerCase() : '',
  )
  const otherIsYou = useCallback((author: string) => otherLogin !== '' && author.trim().toLowerCase() === otherLogin, [otherLogin])
  const isYou = otherServer ? otherIsYou : windowIsYou
  // Connect role (whoami cache shared with presence kick) — not window-mode.
  // null while loading or unresolved → fail-closed (composer hidden). On
  // another server, the role that server's check read.
  const [connectRole, setConnectRole] = useState<ConnectRole | null>(null)
  useEffect(() => {
    if (otherServer && scopeProp) {
      setConnectRole(asConnectRole(hostPool.entry(scopeProp.hostKey)?.role))
      return
    }
    let cancelled = false
    void fetchViewerRole().then((role) => {
      if (!cancelled) setConnectRole(role)
    })
    return () => {
      cancelled = true
    }
  }, [otherServer, scopeProp])
  const readOnly = !canPostProjectChat(connectRole)

  // null = never fetched (loading state on first expand).
  const [messages, setMessages] = useState<ProjectGroupMessage[] | null>(null)
  const [truncated, setTruncated] = useState(false)
  const [limit, setLimit] = useState(MESSAGES_DEFAULT_LIMIT)
  const [loadError, setLoadError] = useState<string | null>(null)
  // Try again in flight: the failure stays up, its button busy.
  const [retrying, setRetrying] = useState(false)
  const [loadingEarlier, setLoadingEarlier] = useState(false)

  // Composer drafts survive panel unmount (leave project / switch pages).
  // The text lives in the message box (keyed by project), so a keystroke
  // never re-renders the stream; this reads and clears it via `draftApi`.
  const draftApi = useRef<ThreadChatDraftApi>(null)
  const [busy, setBusy] = useState(false)
  const persistDraft = useCallback((text: string) => setProjectChatDraft(show.id, text), [show.id])

  useEffect(() => {
    clearStuckBodyUserSelect()
  }, [show.id])

  const [sendError, setSendError] = useState<string | null>(null)
  const [lastPost, setLastPost] = useState<LastPost | null>(null)

  const [nowSec, setNowSec] = useState(() => Math.floor(Date.now() / 1000))
  useEffect(() => {
    const id = setInterval(() => setNowSec(Math.floor(Date.now() / 1000)), 30_000)
    return () => clearInterval(id)
  }, [])

  // thread-read-v1: read while on screen (page + group + panel open; the
  // hook adds the window's focus). Never in render: an effect posts.
  const panelShown = useProjectGroupsStore(
    (s) => s.selectedGroupId === show.id && !s.chatCollapsed,
  )
  const pageShown = usePageViewStore((s) => s.page === 'projects')
  const onScreen = (shown ?? panelShown) && pageShown
  const newestSeq = newestMessageSeq(messages)
  // Another server's chat is marked read on THAT server
  // (`markReadOnServer`, `project-group/read`).
  useAutoMarkRead({ kind: 'project', id: show.id, newestSeq, visible: onScreen, scope: otherServer ? scopeProp : undefined })

  const scrollRef = useRef<HTMLDivElement>(null)
  const limitRef = useRef(limit)
  limitRef.current = limit

  const load = useCallback(
    async (lim: number): Promise<void> => {
      try {
        const page = await fetchProjectGroupMessages(chatScope(), show.id, { limit: lim })
        // Merge, don't replace: earlier-loaded history survives a live
        // refetch whose window is smaller than what's on screen.
        setMessages((prev) => mergeMessages(prev ?? [], page.messages))
        setTruncated(page.truncated)
        setLoadError(null)
      } catch (e) {
        setLoadError(e instanceof Error ? e.message : String(e))
      }
    },
    [show.id, chatScope],
  )

  const retryLoad = useCallback((): void => {
    setRetrying(true)
    void load(limitRef.current).finally(() => setRetrying(false))
  }, [load])

  // Mount → fetch the recent tail. (The panel only mounts while open —
  // §6.7.3: a closed chat stays lean; the store's unread bookkeeping
  // needs no message bodies.)
  useEffect(() => {
    if (messages === null) void load(limitRef.current)
  }, [messages, load])

  // Event-driven refresh (the FeedbackItemView idiom): any project-group
  // event bumps the store revision; the open panel refetches on a
  // trailing 300ms window — each bump resets the timer via the cleanup,
  // so a burst fires ONE fetch. Only `messages` is replaced; the draft
  // lives in its own state and survives. Skip while the user is
  // drag-selecting message text (DOM replace collapses the range).
  const seenRevision = useRef(revision)
  useEffect(() => {
    if (revision === seenRevision.current) return
    seenRevision.current = revision
    const timer = setTimeout(() => {
      if (hasSelectionWithin(scrollRef.current)) return
      void load(limitRef.current)
    }, 300)
    return () => clearTimeout(timer)
  }, [revision, load])

  // Keep the newest message in view when the TAIL grows (initial load or
  // a new message) — but not when history is prepended (loadEarlier
  // preserves its own scroll anchor) and not mid text-selection.
  // The render window (0.46.2, from K2 Companion): every loaded message
  // stays in `messages`, only a window of rows is drawn (the newest 30 on
  // opening, at most ~50 while reading back), spacers of the measured
  // height standing in for the rest.
  const keys = useMemo(() => (messages ?? []).map((m) => m.id), [messages])
  const runInputs = useMemo(
    () => (messages ?? []).map((m) => ({ mine: isYou(m.author), from: m.author, at: m.createdAt })),
    [messages, isYou],
  )
  const followingRef = useRef(true)
  const win = useRenderWindow({
    room: show.id,
    keys,
    scroller: () => scrollRef.current,
    list: () => scrollRef.current?.querySelector<HTMLElement>('[data-thread-column]') ?? null,
    following: () => followingRef.current,
    stick: (el) => {
      el.scrollTop = el.scrollHeight
    },
  })
  const toNewest = win.toNewest
  // Earlier history (and a refetch that brings some) keeps the message
  // being read where it is.
  usePrependHold({
    keys,
    scroller: () => scrollRef.current,
    rows: () => scrollRef.current?.querySelector<HTMLElement>('[data-thread-column]') ?? null,
    following: () => followingRef.current,
    wrote: win.wrote,
  })
  // The Thread's runs (threadRuns): names over others' runs, your status
  // line under yours, Glass's tail on the last of each.
  const runs = useMemo(() => threadRunWindow(runInputs, win.lo, win.hi), [runInputs, win.lo, win.hi])
  // At the bottom, the list stays at its true bottom when the message box
  // grows (a new line) or the rows change size; typing never moves it
  //. Scrolled up, nothing moves.
  const follow = useFollowOnResize({
    scroller: () => scrollRef.current,
    targets: () => [scrollRef.current?.querySelector('[data-thread-column]')],
    following: () => followingRef.current,
    key: `${show.id}:${messages === null ? 'loading' : messages.length > 0}`,
  })

  // Land on the newest on opening, after the person's own send, and when
  // a message arrives while they're at the bottom. Scrolled up reading
  // back, an arrival leaves them where they are.
  const sentRef = useRef(false)
  const lastId = messages && messages.length > 0 ? messages[messages.length - 1].id : null
  const prevLastId = useRef<string | null>(null)
  useEffect(() => {
    if (lastId === null || lastId === prevLastId.current) return
    const opening = prevLastId.current === null
    prevLastId.current = lastId
    const sent = sentRef.current
    sentRef.current = false
    if (!opening && !sent && !followingRef.current) return
    if (hasSelectionWithin(scrollRef.current)) return
    followingRef.current = true
    // Rows below the window come back first (the newest is drawn, and the
    // view lands there after that commit).
    toNewest(true)
    requestAnimationFrame(() => {
      if (hasSelectionWithin(scrollRef.current)) return
      const el = scrollRef.current
      if (el) el.scrollTop = el.scrollHeight
    })
  }, [lastId, toNewest])

  const growTop = win.growTop
  const loadEarlier = useCallback(async (): Promise<void> => {
    // Memory first: rows above the window come back before a fetch.
    if (growTop()) return
    if (loadingEarlier) return
    const next = nextEarlierLimit(limitRef.current)
    setLimit(next)
    setLoadingEarlier(true)
    try {
      // Prepended history keeps the message being read where it is
      // (usePrependHold).
      await load(next)
    } finally {
      setLoadingEarlier(false)
    }
  }, [loadingEarlier, load, growTop])

  // post-idempotency-v1 (remote Thread load Fix 3): a send that failed on
  // the way keeps its id, and sending the same words again re-sends that
  // id, so a post that did land is never posted twice. A new text gets a
  // new id; an id is never re-keyed for the same text.
  const retryIdRef = useRef<{ group: string; text: string; id: string } | null>(null)
  const send = useCallback((draft: string): void => {
    const text = draft.trim()
    if (!text || busy) return
    setBusy(true)
    setSendError(null)
    const scope = chatScope()
    let clientMsgId: string | undefined
    if (scope.serverSupports(POST_IDEMPOTENCY_FEATURE)) {
      const kept = retryIdRef.current
      clientMsgId = kept && kept.group === show.id && kept.text === text ? kept.id : newClientMsgId()
      retryIdRef.current = { group: show.id, text, id: clientMsgId }
    }
    postProjectGroupMessage(scope, show.id, text, clientMsgId)
      .then((posted) => {
        retryIdRef.current = null
        draftApi.current?.set('')
        clearProjectChatDraft(show.id)
        // The person's own message: the list lands on it when it shows.
        sentRef.current = true
        setLastPost({
          messageId: posted.id,
          delivered: posted.delivered,
          deliveryReason: posted.deliveryReason,
        })
        // Show the sent message (with its delivered line) immediately —
        // the event-driven refetch confirms it moments later.
        setMessages((prev) =>
          mergeMessages(prev ?? [], [
            {
              id: posted.id,
              groupId: posted.groupId,
              author: posted.author,
              body: posted.body,
              createdAt: posted.createdAt,
              ...(typeof posted.seq === 'number' ? { seq: posted.seq } : {}),
              ...(posted.authorKind ? { authorKind: posted.authorKind } : {}),
            },
          ]),
        )
        // The person's own post moves their read cursor on the daemon.
      })
      .catch((e) => setSendError(e instanceof Error ? e.message : String(e)))
      .finally(() => setBusy(false))
  }, [busy, show.id])

  // §6.7.3 polish — resizable width: the persisted store value, with a
  // panel-local live value while a drag is in flight (drag live,
  // persist on release — the dashboard-divider idiom).
  const storedWidth = useProjectGroupsStore((s) => s.chatWidth)
  const [liveWidth, setLiveWidth] = useState<number | null>(null)
  const [resizing, setResizing] = useState(false)
  const width = liveWidth ?? storedWidth

  const startResize = useCallback((e: React.MouseEvent): void => {
    if (e.button !== 0) return
    e.preventDefault()
    const startX = e.clientX
    const base = useProjectGroupsStore.getState().chatWidth
    let last = base
    document.body.style.cursor = 'col-resize'
    // Overlay already captures the drag; avoid body.userSelect=none which
    // can stick in WKWebView and block message-body selection afterwards.
    setResizing(true)

    const handleMove = (ev: MouseEvent): void => {
      // Dragging LEFT widens the right-hand panel. The pointer moves in
      // on-screen px; the width is CSS px (lib/app-zoom).
      last = clampChatPanelWidth(base + clientToCssPx(startX - ev.clientX))
      setLiveWidth(last)
    }
    const handleUp = (): void => {
      document.removeEventListener('mousemove', handleMove)
      document.removeEventListener('mouseup', handleUp)
      document.body.style.cursor = ''
      clearStuckBodyUserSelect()
      setResizing(false)
      // Persist on release (setChatWidth is sync — no flicker when the
      // live value clears).
      useProjectGroupsStore.getState().setChatWidth(last)
      setLiveWidth(null)
    }
    document.addEventListener('mousemove', handleMove)
    document.addEventListener('mouseup', handleUp)
  }, [])

  const poc = pocLabel(show.members, show.pocWorkspaceId)
  // The stream's own state: loading, or the read failed (a failed refetch
  // under loaded messages too: what's shown may be stale). Meanwhile the
  // message box is off.
  const chatState: 'loading' | 'error' | null = loadError !== null ? 'error' : messages === null ? 'loading' : null
  // Save to stash (the "+" menu and Cmd+S, as in the Thread box); the
  // source is the PoC agent the chat's posts land in.
  const stash = useComposeStash({ scope: scopeProp ?? primaryScope(), agent: poc, agentName: poc })
  const plusMenu = useComposePlusMenu()
  const plusRef = useRef<HTMLButtonElement | null>(null)
  // The stash drawer: the bookmark left of Send (empty box only) opens it;
  // a pick goes below the text. This chat takes text only.
  const stashDrawer = useStashDrawerPresence()
  const stashCount = useStashItems().length
  const chatInputRef = useRef<HTMLTextAreaElement | null>(null)
  const pickStash = useCallback(
    (rec: StashRecord) => {
      draftApi.current?.set(insertStashBelow(draftApi.current.get(), stashBody(rec)))
      stashDrawer.hide()
      requestAnimationFrame(() => chatInputRef.current?.focus())
      if (rec.attachments.length > 0) {
        useToastStore.getState().addToast("Project chat takes text only: the stash's files stay in the stash.", 'warning')
      }
      void usePromptStashStore.getState().markUsed(rec.id).catch((err: unknown) => console.warn('[stash] mark used:', err))
    },
    [stashDrawer],
  )
  const stashDraft = useCallback(async () => {
    const text = draftApi.current?.get() ?? ''
    if (!text.trim()) return
    if (!(await stash.save({ text }))) return
    // Clear only what was saved: text typed meanwhile stays.
    if (draftApi.current?.get() === text) {
      draftApi.current?.set('')
      clearProjectChatDraft(show.id)
    }
  }, [show.id, stash])
  // The PoC's working strip: posts land in the PoC workspace's agent
  // (`deliver_live`, its pinned Chat: v2 agent name = project id). From
  // the daemon's activity rows; no PoC, no strip.
  const pocTurn = useChatSessionTurn(scopeProp ?? primaryScope(), projectChatTarget(show.pocWorkspaceId))
  const showEarlier = canLoadEarlier(limit, truncated)
  const atCeiling = truncated && !showEarlier

  return (
    <div
      data-drawer-panel=""
      className="relative flex-shrink-0 flex flex-col min-h-0 h-full border-l border-[var(--color-border)] bg-[var(--color-bg-surface)]"
      style={{ width }}
    >
      {/* Left-edge resize handle (the dashboard-divider cursor/hover
          idiom); the fixed overlay keeps the drag's mousemove stream
          away from the dashboard's iframes/terminals. */}
      <div
        data-resize-edge=""
        className="absolute top-0 bottom-0 z-10 cursor-col-resize hover:bg-[var(--color-accent)]/40 transition-colors"
        style={{ left: -(RESIZE_HIT_PX / 2) - 1, width: RESIZE_HIT_PX }}
        onMouseDown={startResize}
        title={tip('Drag to resize')}
      />
      {resizing && <div className="fixed inset-0 z-50" style={{ cursor: 'col-resize' }} />}
      {/* Two lines (the owner's mockup): "Project chat" over who gets each
          message; then the bell and the × that closes the chat, the corner
          the project bar's Chat button opens it from. Level with the project
          bar, so its bottom line meets the bar's. */}
      <div
        className="flex items-center gap-2 pl-3.5 pr-2 py-1 border-b border-[var(--color-border)] flex-shrink-0"
        style={{ height: PROJECT_BAR_ROW_HEIGHT }}
        data-project-chat-header=""
      >
        <div className="min-w-0 flex-1">
          <p className="type-name font-semibold text-[var(--color-text-primary)] truncate">Project chat</p>
          {(poc || (otherServer && serverLabel)) && (
            // Another server's chat names its server here (the box's
            // placeholder is the project's name, which fits).
            <p
              className="type-hint text-[var(--color-text-secondary)] truncate"
              title={tip(
                [
                  otherServer && serverLabel ? `On ${serverLabel}.` : null,
                  poc ? `Point of contact: ${poc}. Each message here also goes to ${poc}.` : null,
                ]
                  .filter(Boolean)
                  .join(' '),
              )}
              data-project-chat-poc=""
            >
              {[otherServer && serverLabel ? `On ${serverLabel}` : null, poc ? `Point of contact: ${poc}` : null]
                .filter(Boolean)
                .join(' · ')}
            </p>
          )}
        </div>
        {/* Muting is this server's setting; another server's chat has none here. */}
        {!otherServer && <MuteToggleButton kind="project" id={show.id} noun="project chat" />}
        <CloseChatButton />
      </div>

      {/* The stream and the message box wear the Thread's look in every
          Style (components/Thread/ThreadChat). */}
      {/* 0.46.3: paths that are files in the project's Point of Contact
          workspace are links, like the main Thread. */}
      <WorkspaceFileLinks workspace={show.pocWorkspaceId} scope={scopeProp ?? primaryScope()} openRoom={pocFileRoom}>
      {/* Loading or failed: the page's state card, outside the Thread box
          (whose rules keep its own controls square and ringless), so the
          card, its button and its focus ring are the page's in every
          Style. The canvas is the Thread box's (--zen-canvas). */}
      {chatState && (
        <div className="flex-1 min-h-0 overflow-y-auto flex flex-col bg-[var(--color-bg)]" data-project-chat-state={chatState}>
          <StateCanvas>
            {chatState === 'error' ? (
              <ProjectStateCard
                kind="error"
                title="Couldn’t load the chat"
                detail={loadError}
                testId="project-chat-error"
                action={<StateRetry onClick={retryLoad} busy={retrying} />}
              >
                {PRODUCT_NAME} couldn’t get this project’s messages from the server. Your agents are fine.
              </ProjectStateCard>
            ) : (
              <ProjectStateCard kind="loading" title="Loading the chat…" testId="project-chat-loading" />
            )}
          </StateCanvas>
        </div>
      )}
      {/* At the chat's foot: it clips to the drawer tile's inner curve (the
          drawer can't clip, its resize edge hangs past it), or its square
          canvas covers the rim's curve at the bottom corners. */}
      <ThreadChatScope
        className={`${chatState ? 'flex-shrink-0 flex flex-col' : 'flex-1 flex flex-col min-h-0'} ${TILE_FOOT_CLIP}`}
        style={{ background: 'var(--zen-canvas)' }}
        testId="project-chat-thread"
      >
        {/* The stream, oldest-first — SelectableRegion re-enables text
            selection (form textareas work without this; div text does not
            under body user-select:none / parent gesture handlers). */}
        <SelectableRegion className={chatState ? 'hidden' : 'flex-1 min-h-0 flex flex-col'}>
        <div
          ref={scrollRef}
          className="flex-1 overflow-y-auto overflow-x-hidden min-h-0"
          data-project-chat={show.id}
          data-zen-conversation-body=""
          // The render window holds the row on screen itself.
          style={{ padding: THREAD_LIST_PADDING, overflowAnchor: 'none' }}
          onScroll={(e) => {
            const el = e.currentTarget
            // A clamp from the box changing height is layout, not the person.
            if (el.clientHeight > 0 && !follow.layoutScroll(el)) {
              followingRef.current = el.scrollHeight - el.scrollTop - el.clientHeight <= 32
            }
            win.onScroll()
          }}
        >
          {chatState || messages === null ? null : messages.length === 0 ? (
            <ThreadChatEmpty testId="project-chat-empty">
              <p className="type-row" style={{ color: 'var(--zen-text)' }}>No messages yet</p>
              <p className="type-hint mt-1">
                {poc
                  ? `Messages here go to everyone in the project. ${poc}, the point of contact, gets each one.`
                  : 'Messages here go to everyone in the project.'}
              </p>
            </ThreadChatEmpty>
          ) : (
            <ThreadMessageColumn gap={THREAD_LIST_GAP} testId="project-chat-column">
              {/* Shown once the window reaches the first loaded message
                  (memory first). */}
              {showEarlier && win.drawsOldest && (
                <ThreadLoadOlder
                  loading={loadingEarlier}
                  onClick={() => void loadEarlier()}
                  testId="project-chat-load-earlier"
                />
              )}
              {atCeiling && win.drawsOldest && (
                <div
                  className="text-center"
                  style={{ fontSize: '0.75em', color: 'var(--zen-text-muted)' }}
                >
                  Showing the latest 500 messages — earlier history isn&rsquo;t shown.
                </div>
              )}
              <ThreadWindowSpacer px={win.above} gap={THREAD_LIST_GAP} edge="top" />
              {messages.slice(win.lo, win.hi).map((m, j) => {
                const delivery =
                  lastPost?.messageId === m.id
                    ? deliveredLine(lastPost.delivered, lastPost.deliveryReason, poc)
                    : null
                return (
                  <ThreadChatBubble
                    key={m.id}
                    id={m.id}
                    seq={m.seq}
                    author={m.author}
                    mine={isYou(m.author)}
                    body={m.body}
                    createdAt={m.createdAt}
                    timeLabel={formatRelativeTime(m.createdAt, nowSec)}
                    footer={delivery ? <span data-project-chat-delivery="" style={DELIVERY_STYLE}>{delivery}</span> : undefined}
                    still={win.wasDrawn(m.id)}
                    runStart={runs.starts[j]}
                    tail={runs.ends[j]}
                  />
                )
              })}
              <ThreadWindowSpacer px={win.below} gap={THREAD_LIST_GAP} edge="bottom" />
            </ThreadMessageColumn>
          )}
        </div>
        </SelectableRegion>

        {/* Composer — gated on Connect role (≥ Member); hidden for Viewers. */}
        {readOnly ? (
          <div className="flex flex-col flex-shrink-0" style={{ padding: '8px var(--zen-gap) var(--zen-gap)' }}>
            {/* No message box: the drawer is a free tile (the Thread's
                view-only look). */}
            <ZenActivityDrawer turn={pocTurn} attached={false} />
            <div className="flex items-center gap-2" data-project-chat-actions="">
              <div
                role="note"
                data-testid="project-chat-readonly"
                data-k2-chamfer="control"
                className="flex-1 min-w-0 flex items-center gap-2 min-h-9 px-3 py-1.5 border border-dashed border-[var(--color-border)] bg-[var(--color-bg-elevated)] rounded-[var(--radius-field)] type-control text-[var(--color-text-secondary)]"
              >
                <svg aria-hidden="true" width="12" height="12" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="flex-shrink-0 text-[var(--color-text-muted)]">
                  <rect x="4" y="11" width="16" height="10" rx="2" />
                  <path d="M8 11V7a4 4 0 018 0v4" />
                </svg>
                <span className="min-w-0">View only: you can read but not post.</span>
              </div>
            </div>
          </div>
        ) : (
          <ThreadChatDraftComposer
            key={show.id}
            apiRef={draftApi}
            initialValue={getProjectChatDraft(show.id)}
            onDraftChange={persistDraft}
            testId="project-chat-compose"
            inputTestId="project-chat-input"
            sendTestId="project-chat-send"
            onSend={send}
            busy={busy}
            disabled={chatState !== null}
            inputRef={chatInputRef}
            drawer={
              <StashDrawerSlot drawer={<ZenActivityDrawer turn={pocTurn} />} open={stashDrawer.open}>
                <ConnectedStashDrawer
                  look="zen"
                  closing={stashDrawer.closing}
                  chord={stash.chord}
                  onPick={pickStash}
                  onClose={() => {
                    stashDrawer.hide()
                    chatInputRef.current?.focus()
                  }}
                />
              </StashDrawerSlot>
            }
            stash={{ count: stashCount, open: stashDrawer.open && !stashDrawer.closing, onToggle: stashDrawer.toggle, chord: stash.chord }}
            placeholder={
              chatState === 'loading'
                ? 'Loading the chat…'
                : chatState === 'error'
                  ? 'The chat didn’t load'
                  : otherServer
                    ? `Message ${plainLabel(show.name) || 'the project'}…`
                    : composerPlaceholder(show.members, show.pocWorkspaceId)
            }
            onKeyDown={(e) => {
              // Keep Esc local — the page-level Esc focuses the
              // dashboard's last-used terminal pane (§6.7.4).
              if (e.key === 'Escape') e.stopPropagation()
              if (isComposeStashChord(e)) {
                e.preventDefault()
                e.stopPropagation()
                // Text: save it; an empty box: open the stash.
                if ((draftApi.current?.get() ?? '').length > 0) void stashDraft()
                else if (!stashDrawer.open) stashDrawer.show()
              }
            }}
            tools={
              // The other chats' "+" (Home chat, the Thread box): the same
              // button at the shared tool size, so the box rests as tall
              // as theirs.
              <ComposeAttachButton
                label="Save to stash"
                title="Save to stash"
                disabled={chatState !== null}
                menuOpen={plusMenu.menuOpen}
                buttonRef={plusRef}
                testId="project-chat-plus"
                onClick={() =>
                  plusMenu.open(plusRef.current, {
                    canStash: !stash.saving && (draftApi.current?.get() ?? '').trim().length > 0,
                    chord: stash.chord,
                    onStash: () => void stashDraft(),
                  })
                }
              />
            }
            above={
              sendError ? (
                <ThreadChatNote error testId="project-chat-send-error">
                  {sendFailedLine(sendError)}
                </ThreadChatNote>
              ) : undefined
            }
          />
        )}
      </ThreadChatScope>
      </WorkspaceFileLinks>
    </div>
  )
}

/** Close the project chat: an × at the right end of the chat's header, the
 *  corner the project bar's Chat button (which opens it) sits by. */
function CloseChatButton(): React.JSX.Element {
  const tip = useTip()
  return (
    <button
      type="button"
      className="k2-focus no-drag flex items-center justify-center w-6 h-6 flex-shrink-0 rounded-[var(--radius-field)] text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] hover:bg-[var(--color-row-hover)] transition-colors"
      data-k2-chamfer="control"
      aria-label="Close the chat"
      title={tip('Close the chat')}
      onClick={() => useProjectGroupsStore.getState().setChatCollapsed(true)}
      data-project-chat-close=""
    >
      <svg aria-hidden="true" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.75} strokeLinecap="round" className="w-3.5 h-3.5 block">
        <path d="M4 4l8 8M12 4l-8 8" />
      </svg>
    </button>
  )
}

/** The line above the box when a send fails: what failed, the server's
 *  reason, and that the text is still there to send again. */
export function sendFailedLine(reason: string): string {
  const why = reason.trim().replace(/[.\s]+$/, '')
  return `Couldn’t send your message${why ? ` (${why})` : ''}. It’s still in the box: press Enter to try again.`
}

/** The one session a project chat post lands in: the PoC workspace's
 *  agent (its pinned Chat, v2 agent name = the project id). No PoC: none. */
export function projectChatTarget(pocWorkspaceId: string | null): ChatSessionTarget | null {
  return pocWorkspaceId ? { agentName: pocWorkspaceId } : null
}

/** The newest per-group seq among loaded messages (0 = none / an older
 *  server without seqs). */
export function newestMessageSeq(messages: ProjectGroupMessage[] | null): number {
  if (!messages) return 0
  let max = 0
  for (const m of messages) if (typeof m.seq === 'number' && m.seq > max) max = m.seq
  return max
}
