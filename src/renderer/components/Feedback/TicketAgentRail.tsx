// The ticket's chat rail — the pre-redesign ticket chat surface, restored
// (after the 0.43.2 board review: the rail had lost its compose
// box). It is the old FeedbackItemView's two tabs, moved to the right of
// the brief:
//
//   Thread — the ticket's comment thread (ThreadTab, from
//     `FeedbackItemView.tsx` before 93458b8f): the comments, then the
//     quick-answer buttons (the brief's Options, or the structured
//     `--options`) ABOVE the text area, then the text area and Send.
//     - An option pick posts `optionPick: true` → the daemon records it as
//       the answer (answered).
//     - Free text posts a plain comment → the ticket goes to
//       needs_discussion.
//     Both land in the agent's session (the daemon injects and wakes it),
//     exactly as the old Comment button did.
//   Agent — the asking session's terminal in place (the old TerminalTab):
//     find the session (live-by-id, or the workspace's pinned chat via D6),
//     attach with `attachAgentName` (the idempotent v2/spawn reuses the
//     existing PTY), and mark the workspace Active so the reaper spares it
//     (PRD §4.3.1). A dormant session offers Wake.
//
// Status, reassign and the rail's open/closed toggle live in the ticket
// header (FeedbackItemView); the rail has no action bar.
//
// On a server that keeps ticket discussions on the Thread store
// (`ticket-thread-v1`, ticket-thread-contract.ts) the two tabs go: the rail
// draws the agent chat's Thread pane on the ticket's own conversation, with
// the ticket's agent terminal as its terminal drawer (TicketThreadPane).
// The tabs below are an older server's.
//
// Zen's Tickets view shows the chat only: it provides
// `TicketRailTerminalContext` = false, so the rail draws no tabs and no
// Agent terminal, just the Thread.
//
// Files (0.46.6, prd-ticket-attachments-v1 TK18–TK20): on a server with
// `ticket-attachments-v1`, each message draws its files as the Thread does
// (chips, list card, pictures, Download) read through the ticket door, keyed
// by the comment's id; the message box takes files ("+", drop, paste) that
// ride the next message, an option pick included. Without the feature:
// chips only and no "+".

import React, { useCallback, useContext, useEffect, useMemo, useRef, useState, type ComponentProps } from 'react'
import { formatRelativeTime } from '@/lib/format-relative-time'
import { SelectableRegion, clearStuckBodyUserSelect } from '@/components/common/SelectableText'
import {
  ThreadChatBubble,
  ThreadChatChip,
  ThreadChatChips,
  ThreadChatDraftComposer,
  ThreadChatNote,
  ThreadChatScope,
  ThreadChatZenContext,
  type ThreadChatDraftApi,
} from '@/components/Thread/ThreadChat'
import { THREAD_LIST_GAP, THREAD_LIST_PADDING, ThreadWindowSpacer } from '@/components/Thread/ThreadZenKit'
import { ThreadMessageColumn } from '@/components/Thread/ThreadColumn'
import { useRenderWindow } from '@/components/Thread/useRenderWindow'
import { threadRunWindow } from '@/components/Thread/threadRuns'
import { useFollowOnResize } from '@/hooks/useStickToBottom'
import { useChatSessionTurn, type ChatSessionTarget } from '@/components/Thread/sessionTurn'
import { ZenActivityDrawer } from '@/components/Zen/widgets/ZenActivityDrawer'
import { hasSelectionWithin } from '@/components/FileViewerPane/FileViewerPane'
import { clearTicketDraft, getTicketDraft, setTicketDraft } from '@/lib/composer-drafts'
import { ThreadAttachmentSourceProvider, ticketAttachmentSource } from '@/components/Thread/ThreadImageObjects'
import { threadAttachmentRefusalText } from '@/lib/thread-compose-attachments'
import { TicketComposeFileChips, ticketComposeAttach, useTicketComposeFiles } from './TicketComposeFiles'
import {
  ConnectedStashDrawer,
  StashDrawerSlot,
  isComposeStashChord,
  readStashFiles,
  useComposePlusMenu,
  useComposeStash,
  useStashDrawerPresence,
  useStashItems,
} from '@/components/PromptStash/composeStash'
import { insertStashBelow, stashBody, type StashRecord } from '@/lib/prompt-stash/record'
import { usePromptStashStore } from '@/stores/prompt-stash'
import { readComposeFiles } from '@/lib/prompt-stash/compose'
import { ComposeAttachButton } from '@/components/Thread/ComposeAttach'
import { ThreadRoundButton } from '@/components/Thread/ThreadZenKit'
import { useTicketCalls, useTicketDraftKey, useTicketIsElsewhere, useTicketIsYou, useTicketScope, useTicketServerCue } from './ticket-scope'
import { WorkspaceFileLinks } from '@/components/common/WorkspaceFileLinks'
import { remoteFileRoom } from '@/components/Projects/open-agent-on-home'
import { DrawerToggleButton } from '@/components/Layout/DrawerTabBarToggle'
import { TICKET_DISCUSSION_DEFAULT_WIDTH } from '@/lib/ticket-board-chrome'
import { Button, Segmented, Surface, TILE_FOOT_CLIP } from '@/components/ui'
import { StatusMark } from './badges'
import { useToastStore } from '@/stores/toast'
import { PROJECT_BAR_ROW_HEIGHT } from '@/components/Projects/project-bar-height'
import { AgentTab, TicketRailTerminalContext } from './TicketAgentTerminal'
import { TicketThreadPane, type TicketPatch } from './TicketThreadPane'
import { ticketThreadOn } from './ticket-thread-contract'
import {
  TICKET_ATTACHMENTS_FEATURE,
  type FeedbackSessionKind,
  type FeedbackShow,
  type QuickAnswerOption,
} from './feedback-api'

export { TicketRailTerminalContext }

export type RailTab = 'thread' | 'agent'

/** The box's "+": the other chats' shared button, so one line rests as tall
 *  here as there (a taller one lifts the whole box, and Send and the bookmark
 *  off its middle line). A Garden's Tickets view keeps its own. */
function TicketPlus(props: Pick<ComponentProps<typeof ComposeAttachButton>, 'label' | 'title' | 'menuOpen' | 'buttonRef' | 'onClick'> & { label: string }): React.JSX.Element {
  const inGarden = useContext(ThreadChatZenContext)
  if (!inGarden) return <ComposeAttachButton {...props} testId="ticket-compose-plus" />
  return (
    <ThreadRoundButton
      {...props}
      lightable
      data={{ 'data-testid': 'ticket-compose-plus', 'aria-haspopup': 'menu', 'aria-expanded': props.menuOpen }}
    >
      +
    </ThreadRoundButton>
  )
}

/** The one session a ticket's reply lands in. The daemon delivers every
 *  human message on a ticket to the WORKSPACE agent (feedback_routes
 *  `deliver_to_asker`, D5: `k2 msg <workspace>`, wake=true), whatever
 *  session asked: the workspace's pinned Chat, whose v2 agent name is the
 *  project id (A36). An unlinked ticket (no workspace) has none. */
export function ticketChatTarget(projectId: string, projectPath: string | null): ChatSessionTarget | null {
  return projectPath && projectId ? { agentName: projectId } : null
}

export function TicketAgentRail({
  width = TICKET_DISCUSSION_DEFAULT_WIDTH,
  drawer = false,
  onHide,
  hideTestId = 'ticket-discussion-hide',
  feedbackId,
  item,
  error,
  nowSec,
  options,
  optionsLive,
  onChanged,
  onTicketPatch,
  projectId,
  projectPath,
  sessionId,
  sessionKind,
  canonicalSessionId,
}: {
  /** Its width, from the board's width rules (lib/ticket-board-chrome). */
  width?: number
  /** Drawn as a drawer over the report's right edge (too narrow to sit
   *  beside it). */
  drawer?: boolean
  /** Shows » in its top row, closing it (the drawer). */
  onHide?: () => void
  hideTestId?: string
  feedbackId: string
  /** The loaded ticket (null while loading). */
  item: FeedbackShow | null
  error: string | null
  nowSec: number
  /** Quick answers: the brief's Options, else the structured `--options`. */
  options: QuickAnswerOption[]
  /** Picks are live until the ticket is closed. */
  optionsLive: boolean
  /** After a successful send: refetch the ticket + the list. */
  onChanged: () => void
  /** On the Thread store: a post's answer moved the ticket (the header
   *  shows it without a refetch). */
  onTicketPatch?: (patch: TicketPatch) => void
  projectId: string
  projectPath: string | null
  sessionId: string | null
  sessionKind: FeedbackSessionKind
  canonicalSessionId: string | null | undefined
}): React.JSX.Element {
  const [chosen, setTab] = useState<RailTab>('thread')
  // A ticket on another server (Home Tickets): its agent's terminal is on
  // that server, not the window's, so the rail shows the discussion only,
  // on the ticket routes (`show` + `comment`), sent to the ticket's server.
  const elsewhere = useTicketIsElsewhere()
  const scope = useTicketScope()
  const terminal = useContext(TicketRailTerminalContext) && !elsewhere
  const tab: RailTab = terminal ? chosen : 'thread'
  // The ticket's discussion on the Thread store: one pane, no tabs.
  const onThread = !elsewhere && ticketThreadOn(scope)
  const showTabs = terminal && !onThread
  // A ticket on another server: a file link opens in its agent's room on
  // that server (Home shows it), never in the window's room.
  const elsewhereFileRoom = useMemo(() => {
    if (!elsewhere || !item) return undefined
    const name = item.workspace ?? item.agentName
    const hostKey = scope.hostKey
    return () => remoteFileRoom({ name, workspaceId: item.projectId, label: item.agentName }, hostKey)
  }, [elsewhere, item, scope])

  return (
    // The discussion: its own tile, as the Projects page's chat (a floating
    // tile when it's a drawer over the report).
    <Surface
      role="complementary"
      aria-label="Discussion"
      role2="surface"
      material="tile"
      bordered={false}
      elevation={drawer ? 3 : 0}
      data-testid="ticket-agent-rail"
      data-ticket-discussion-drawer={drawer ? '' : undefined}
      className={`relative flex flex-col min-h-0 border-l border-[var(--color-border)] flex-shrink-0 ${
        drawer ? 'absolute inset-y-0 right-0 z-30' : ''
      }`}
      // A file's details ("2 KB · CSV") at the app's hint size, never below.
      style={{ width, '--thread-file-meta-size': 'var(--type-sm)' } as React.CSSProperties}
    >
      {(showTabs || onHide) && (
        // Its top row, level with the report's header and the list's.
        <div
          className="flex items-center gap-1 px-3 border-b border-[var(--color-border)] flex-shrink-0"
          style={{ height: PROJECT_BAR_ROW_HEIGHT }}
          data-ticket-discussion-header=""
        >
          {/* Thread or the asking agent's terminal: the app's small
              segmented control. */}
          {showTabs && (
            <Segmented<RailTab>
              aria-label="Show the thread or the agent"
              value={tab}
              onChange={setTab}
              activation="auto"
              options={[
                { value: 'thread', label: 'Thread', buttonProps: { 'data-testid': 'ticket-rail-tab-thread' } },
                { value: 'agent', label: 'Agent', buttonProps: { 'data-testid': 'ticket-rail-tab-agent' } },
              ]}
            />
          )}
          {onHide && (
            <span className="ml-auto -mr-3 flex self-stretch">
              <DrawerToggleButton side="right" placement="drawer" name="discussion" testId={hideTestId} onToggle={onHide} />
            </span>
          )}
        </div>
      )}
      {/* Where the conversation ends: the ticket's status, and Resolve. */}
      {item && <DiscussionStatus item={item} onChanged={onChanged} />}

      {onThread ? (
        error && !item ? (
          <DiscussionLoadError error={error} />
        ) : (
          <TicketThreadPane
            feedbackId={feedbackId}
            item={item}
            options={options}
            optionsLive={optionsLive}
            onChanged={onChanged}
            onTicketPatch={onTicketPatch}
            projectId={projectId}
            projectPath={projectPath}
            sessionId={sessionId}
            sessionKind={sessionKind}
            canonicalSessionId={canonicalSessionId}
          />
        )
      ) : tab === 'thread' ? (
        // 0.46.3: paths in the ticket's messages that are files in its
        // workspace are links, like the main Thread (none when unlinked).
        <WorkspaceFileLinks workspace={projectPath} scope={scope} openRoom={elsewhereFileRoom}>
          <ThreadTab
            key={`thread-${feedbackId}`}
            item={item}
            error={error}
            nowSec={nowSec}
            ticketId={feedbackId}
            options={options}
            optionsLive={optionsLive}
            onChanged={onChanged}
            sessionTarget={ticketChatTarget(projectId, projectPath)}
          />
        </WorkspaceFileLinks>
      ) : (
        <AgentTab
          feedbackId={feedbackId}
          projectId={projectId}
          projectPath={projectPath}
          sessionId={sessionId}
          sessionKind={sessionKind}
          canonicalSessionId={canonicalSessionId}
        />
      )}
    </Surface>
  )
}

function DiscussionLoadError({ error }: { error: string }): React.JSX.Element {
  return (
    <div role="alert" className="flex-1 px-4 py-3 flex flex-col gap-1">
      <p className="type-row text-[var(--color-status-error-text)]">Couldn’t load the discussion.</p>
      <p className="type-hint text-[var(--color-text-muted)] selectable-copy">{error}</p>
    </div>
  )
}

/** Keyboard focus is in the board's ticket list. */
function keysInTicketList(): boolean {
  const el = document.activeElement
  return el instanceof HTMLElement && el.closest('[data-ticket-listbox]') !== null
}

/** The discussion's status line: where the ticket stands, and Resolve
 *  while it's open, so the conversation can end where it happens. */
function DiscussionStatus({ item, onChanged }: { item: FeedbackShow; onChanged: () => void }): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const calls = useTicketCalls()
  const closed = item.status === 'resolved' || item.status === 'dismissed'
  const resolve = async (): Promise<void> => {
    if (busy) return
    setBusy(true)
    try {
      await calls.resolve(item.id, 'resolved')
      onChanged()
    } catch (e) {
      useToastStore.getState().addToast(`Couldn’t resolve the ticket: ${e instanceof Error ? e.message : String(e)}`, 'error')
    } finally {
      setBusy(false)
    }
  }
  return (
    <div data-testid="ticket-discussion-status" className="flex items-center gap-2 px-3 py-1.5 flex-shrink-0">
      <StatusMark status={item.status} />
      {!closed && (
        <Button
          variant="quiet"
          className="ml-auto flex-shrink-0"
          data-testid="ticket-discussion-resolve"
          disabled={busy}
          title="Mark this ticket resolved: nothing more is needed"
          onClick={() => void resolve()}
        >
          Resolve
        </Button>
      )}
    </div>
  )
}

// ── Thread tab (the restored ThreadTab) ──────────────────────────────────
//
// It wears the Thread's look in every Style
// (`components/Thread/ThreadChat`): the Thread's bubbles and "author ·
// time", its message box and round Send (Enter sends, Shift+Enter is a new
// line, ⌘/Ctrl+Enter still sends), the quick answers as soft pills above
// the box. The data and routes are the ticket's own.

export function ThreadTab({
  item,
  error,
  nowSec,
  ticketId,
  options,
  optionsLive,
  onChanged,
  sessionTarget = null,
}: {
  item: FeedbackShow | null
  error: string | null
  nowSec: number
  ticketId: string
  options: QuickAnswerOption[]
  optionsLive: boolean
  onChanged: () => void
  /** The session a reply lands in (`ticketChatTarget`): its activity
   *  drawer rides on the message box. Null: no drawer. */
  sessionTarget?: ChatSessionTarget | null
}): React.JSX.Element {
  // In the app, not Zen's Tickets view (which offers no terminal).
  const inApp = useContext(TicketRailTerminalContext)
  // The ticket's own server (Home Tickets: maybe not the window's).
  const scope = useTicketScope()
  const calls = useTicketCalls()
  const cue = useTicketServerCue()
  // The working strip of the agent session the reply lands in, from the
  // daemon's activity rows (never decided here).
  const turn = useChatSessionTurn(scope, sessionTarget)
  // "You": `owner`, plus the owner-linked logins when this viewer is the owner.
  // On a Home ticket, "you" is that server's names for your login there.
  const isYou = useTicketIsYou()
  // Drafts are kept per server and ticket.
  const draftKey = useTicketDraftKey(ticketId)
  // Drafts survive unmount (leave ticket / switch tabs or pages). The text
  // lives in the message box (a keystroke never re-renders the comments);
  // this reads and clears it through `draftApi`.
  const draftApi = useRef<ThreadChatDraftApi>(null)
  const [busy, setBusy] = useState(false)
  const [actionError, setActionError] = useState<string | null>(null)
  const [deliveryMiss, setDeliveryMiss] = useState<string | null>(null)
  // The quick answers show while the ticket takes a pick.
  const quickShown = options.length > 0 && optionsLive
  const scrollRef = useRef<HTMLDivElement>(null)
  const textareaRef = useRef<HTMLTextAreaElement>(null)
  // Focus the reply box ONCE per ticket id when the thread first becomes
  // ready — not on every live `item` refetch. Re-focus steals the caret
  // and kills drag-selection on message bodies.
  const focusedForTicketRef = useRef<string | null>(null)
  useEffect(() => {
    clearStuckBodyUserSelect()
    if (!item || error) return
    if (focusedForTicketRef.current === ticketId) return
    focusedForTicketRef.current = ticketId
    // Opened from the keyboard in the list (↑ / ↓ open as they move): the
    // keys stay in the list, so the next ↓ opens the next ticket.
    if (keysInTicketList()) return
    let cancelled = false
    let innerRaf = 0
    const outerRaf = window.requestAnimationFrame(() => {
      innerRaf = window.requestAnimationFrame(() => {
        if (cancelled) return
        if (hasSelectionWithin(scrollRef.current)) return
        textareaRef.current?.focus({ preventScroll: true })
      })
    })
    const t = window.setTimeout(() => {
      if (cancelled) return
      if (hasSelectionWithin(scrollRef.current)) return
      textareaRef.current?.focus({ preventScroll: true })
    }, 50)
    return () => {
      cancelled = true
      cancelAnimationFrame(outerRaf)
      cancelAnimationFrame(innerRaf)
      window.clearTimeout(t)
    }
  }, [ticketId, item, error])

  const persistDraft = useCallback((text: string) => setTicketDraft(draftKey, text), [draftKey])

  // The render window (0.46.2, from K2 Companion): every comment stays in
  // `item`, only a window of rows is drawn (the newest 30 on opening, at
  // most ~50 while reading back), spacers of the measured height standing
  // in for the rest.
  const comments = item?.comments
  // A row's key is its comment id (0.46.6, TA12): the doc id its files are
  // read by. An older daemon sends no ids: the place in the thread.
  const keys = useMemo(() => (comments ?? []).map((c, i) => c.id || `${ticketId}:${i}`), [comments, ticketId])
  const runInputs = useMemo(
    () => (comments ?? []).map((c) => ({ mine: isYou(c.author), from: c.author, at: c.at })),
    [comments, isYou],
  )

  // Files (0.46.6): the ticket door when the server has it.
  const filesOn = scope.serverSupports(TICKET_ATTACHMENTS_FEATURE)
  const attachmentSource = useMemo(
    () => (filesOn ? ticketAttachmentSource(scope, ticketId) : null),
    [filesOn, scope, ticketId],
  )
  const attach = ticketComposeAttach(scope, item?.projectPath)
  const composeFiles = useTicketComposeFiles({
    // Its saved chips are kept under the draft's key (per server and ticket).
    ticketId: draftKey,
    scope,
    workspacePath: item?.projectPath ?? null,
    on: attach.on,
    onError: setActionError,
  })
  const followingRef = useRef(true)
  const scroller = (): HTMLElement | null => scrollRef.current?.parentElement ?? null
  const win = useRenderWindow({
    room: ticketId,
    keys,
    scroller,
    list: () => scrollRef.current?.querySelector<HTMLElement>('[data-thread-column]') ?? null,
    following: () => followingRef.current,
    stick: (el) => {
      el.scrollTop = el.scrollHeight
    },
  })
  const onWindowScroll = win.onScroll
  // The Thread's runs (threadRuns): names over others' runs, your status
  // line under yours, Glass's tail on the last of each.
  const runs = useMemo(() => threadRunWindow(runInputs, win.lo, win.hi), [runInputs, win.lo, win.hi])
  // The list (and its scroller) mounts once the ticket loads.
  const listShown = item !== null && !error
  // At the bottom, the list stays at its true bottom when the message box
  // grows (a new line) or the rows change size; typing never moves it
  //. Scrolled up, nothing moves.
  const follow = useFollowOnResize({
    scroller,
    targets: () => [scrollRef.current],
    following: () => followingRef.current,
    key: `${ticketId}:${listShown}`,
  })
  const layoutScroll = follow.layoutScroll
  useEffect(() => {
    const el = scrollRef.current?.parentElement
    if (!el) return
    const onScroll = (): void => {
      // A clamp from the box changing height is layout, not the person.
      if (el.clientHeight > 0 && !layoutScroll(el)) {
        followingRef.current = el.scrollHeight - el.scrollTop - el.clientHeight <= 32
      }
      onWindowScroll()
    }
    el.addEventListener('scroll', onScroll, { passive: true })
    return () => el.removeEventListener('scroll', onScroll)
  }, [onWindowScroll, layoutScroll, listShown])

  // Land on the newest on opening, after the person's own send, and when
  // a message arrives while they're at the bottom. Scrolled up reading
  // back, an arrival leaves them where they are. Never mid drag-selection.
  const commentCount = item?.comments.length ?? 0
  const prevCommentCountRef = useRef<{ ticket: string; count: number } | null>(null)
  const sentRef = useRef(false)
  const toNewest = win.toNewest
  useEffect(() => {
    if (!item) return
    const prev = prevCommentCountRef.current
    const opening = prev === null || prev.ticket !== ticketId
    prevCommentCountRef.current = { ticket: ticketId, count: commentCount }
    if (prev && !opening && commentCount <= prev.count) return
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
      const el = scrollRef.current?.parentElement
      if (el) el.scrollTop = el.scrollHeight
    })
  }, [item, ticketId, commentCount, toNewest])

  const submit = useCallback(
    async (op: () => Promise<void>): Promise<void> => {
      if (busy) return
      setBusy(true)
      setActionError(null)
      try {
        await op()
        onChanged()
      } catch (e) {
        setActionError(e instanceof Error ? e.message : String(e))
      } finally {
        setBusy(false)
      }
    },
    [busy, onChanged],
  )

  // Save to stash's hooks (used by the box below, once the ticket loaded).
  const agentAddr = item?.projectPath ? item.projectPath.split('/').filter(Boolean).pop() ?? null : null
  const stash = useComposeStash({ scope, agent: agentAddr ?? item?.agentName ?? null, agentName: item?.agentName ?? null })
  const plusMenu = useComposePlusMenu()
  const plusRef = useRef<HTMLButtonElement | null>(null)
  // The stash drawer: the bookmark left of Send (empty box only) opens it.
  const stashDrawer = useStashDrawerPresence()
  const stashCount = useStashItems().length

  if (error) return <DiscussionLoadError error={error} />
  if (!item) {
    return <div className="flex-1 flex items-center justify-center type-row text-[var(--color-text-muted)]">Loading the discussion…</div>
  }

  // Every message lands in the asking session (the daemon injects it and
  // wakes the agent). A pick is the answer; free text starts a discussion.
  // Keep delivered/deliveryReason (D8); a quiet miss is not a store error.
  // Files waiting in the box ride this message (an option pick too).
  const send = async (text: string, optionPick: boolean): Promise<void> => {
    const files = attach.on ? composeFiles.files : []
    let res
    try {
      res = await calls.comment(item.id, text, files.length > 0 ? { optionPick, files } : { optionPick })
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err)
      throw new Error(threadAttachmentRefusalText(err, msg)?.replace('the Thread', 'the ticket') ?? msg)
    }
    if (files.length > 0) composeFiles.clear()
    // The person's own message: the list lands on it when it shows.
    sentRef.current = true
    setDeliveryMiss(res.delivered === false ? res.deliveryReason ?? 'not delivered' : null)
  }

  // Save to stash (the "+" menu and Cmd+S, as in the Thread box): the
  // reply and its files (on the ticket's server), then the box clears.
  const stashFiles = attach.on ? composeFiles.files : []
  const stashDraft = async (): Promise<void> => {
    const text = draftApi.current?.get() ?? ''
    const held = stashFiles
    if (!text.trim() && held.length === 0) return
    const saved = await stash.save({
      text,
      files: async () => (held.length > 0 ? readComposeFiles(scope, held.map((f) => f.path)) : []),
    })
    if (!saved) return
    // Clear only what was saved: text typed meanwhile stays.
    if (draftApi.current?.get() === text) {
      draftApi.current?.set('')
      clearTicketDraft(draftKey)
    }
    for (const f of held) composeFiles.remove(f.path)
  }

  // A pick: the text below what's typed; its files attached again (when
  // this ticket takes files).
  const pickStash = (rec: StashRecord): void => {
    draftApi.current?.set(insertStashBelow(draftApi.current.get(), stashBody(rec)))
    stashDrawer.hide()
    requestAnimationFrame(() => textareaRef.current?.focus())
    void (async () => {
      try {
        if (rec.attachments.length > 0) {
          if (!attach.on) {
            setActionError(attach.why ?? 'Files can’t be attached here: the stash’s files stay in the stash.')
          } else {
            const files = await readStashFiles(rec)
            if (files.length > 0) await composeFiles.add({ files })
          }
        }
        await usePromptStashStore.getState().markUsed(rec.id)
      } catch (err) {
        setActionError(`Couldn’t restore the stash’s files: ${err instanceof Error ? err.message : String(err)}`)
      }
    })()
  }

  const sendReply = (draft: string): void => {
    const text = draft.trim()
    if (!text && !(attach.on && composeFiles.files.length > 0)) return
    void submit(async () => {
      await send(text, false)
      draftApi.current?.set('')
      clearTicketDraft(draftKey)
    })
  }

  return (
    // At the tile's foot it clips to the rim's inner curve, or its square
    // canvas would cover the rounded corners.
    <ThreadChatScope
      className={`flex-1 flex flex-col min-h-0 ${TILE_FOOT_CLIP}`}
      // The Thread box's canvas, as the Projects chat (Zen's Tickets view
      // keeps its own glass).
      style={inApp ? { background: 'var(--zen-canvas)' } : undefined}
      testId="ticket-rail-thread"
      // A file dropped anywhere on the rail's Thread attaches, as on the box.
      onDropFiles={attach.on ? composeFiles.onDropFiles : undefined}
    >
      {/* overflow-anchor: the render window holds the row on screen itself. */}
      <SelectableRegion className="flex-1 overflow-y-auto overflow-x-hidden min-h-0 [overflow-anchor:none]">
        <div
          ref={scrollRef}
          className="min-h-full"
          data-ticket-thread={ticketId}
          data-zen-conversation-body=""
          style={{ padding: THREAD_LIST_PADDING }}
        >
          <ThreadAttachmentSourceProvider value={attachmentSource}>
            <ThreadMessageColumn gap={THREAD_LIST_GAP} testId="ticket-rail-column">
              <ThreadWindowSpacer px={win.above} gap={THREAD_LIST_GAP} edge="top" />
              {item.comments.slice(win.lo, win.hi).map((c, j) => {
                const i = win.lo + j
                return (
                  <ThreadChatBubble
                    key={`${c.at}-${i}`}
                    id={keys[i]}
                    author={c.author}
                    mine={isYou(c.author)}
                    body={c.body}
                    createdAt={c.at}
                    timeLabel={formatRelativeTime(c.at, nowSec)}
                    still={win.wasDrawn(keys[i])}
                    attachments={c.attachments}
                    runStart={runs.starts[j]}
                    tail={runs.ends[j]}
                  />
                )
              })}
              <ThreadWindowSpacer px={win.below} gap={THREAD_LIST_GAP} edge="bottom" />
            </ThreadMessageColumn>
          </ThreadAttachmentSourceProvider>
        </div>
      </SelectableRegion>

      <ThreadChatDraftComposer
        key={ticketId}
        apiRef={draftApi}
        initialValue={getTicketDraft(draftKey)}
        onDraftChange={persistDraft}
        testId="ticket-compose"
        inputTestId="ticket-compose-input"
        sendTestId="ticket-compose-send"
        inputRef={textareaRef}
        onSend={sendReply}
        busy={busy}
        canSendEmpty={attach.on && composeFiles.files.length > 0}
        onKeyDown={(e) => {
          if (!isComposeStashChord(e)) return
          e.preventDefault()
          e.stopPropagation()
          // Text or files: save them; an empty box: open the stash.
          if ((draftApi.current?.get() ?? '').length > 0 || stashFiles.length > 0) void stashDraft()
          else if (!stashDrawer.open) stashDrawer.show()
        }}
        stash={{ count: stashCount, open: stashDrawer.open && !stashDrawer.closing, onToggle: stashDrawer.toggle, chord: stash.chord }}
        tools={
          <>
            {/* "+": attach (when the server takes ticket files), then Save to stash. */}
            <TicketPlus
              label={filesOn ? 'Attach or save' : 'Save to stash'}
              title={filesOn ? 'Attach files (or drop or paste them here), or save to stash' : 'Save to stash'}
              menuOpen={plusMenu.menuOpen}
              buttonRef={plusRef}
              onClick={() =>
                plusMenu.open(plusRef.current, {
                  attach: filesOn
                    ? {
                        onPick: composeFiles.pick,
                        enabled: attach.on && !busy,
                        why: attach.on ? null : attach.why ?? 'Files can’t be attached here',
                      }
                    : null,
                  canStash: !stash.saving && ((draftApi.current?.get() ?? '').trim().length > 0 || stashFiles.length > 0),
                  chord: stash.chord,
                  onStash: () => void stashDraft(),
                })
              }
            />
            {filesOn ? composeFiles.fileInput : null}
          </>
        }
        onPaste={attach.on ? composeFiles.onPaste : undefined}
        onDropFiles={attach.on ? composeFiles.onDropFiles : undefined}
        rootRef={composeFiles.rootRef}
        rootData={
          attach.on ? { 'data-compose-bar': '', 'data-workspace-path': item.projectPath ?? undefined } : undefined
        }
        drawer={
          <StashDrawerSlot drawer={<ZenActivityDrawer turn={turn} />} open={stashDrawer.open}>
            <ConnectedStashDrawer
              look="zen"
              closing={stashDrawer.closing}
              chord={stash.chord}
              onPick={pickStash}
              onClose={() => {
                stashDrawer.hide()
                textareaRef.current?.focus()
              }}
            />
          </StashDrawerSlot>
        }
        // One short line, as the Thread's "Message <agent>" (an empty box
        // stays one line tall, so a longer hint would be cut off: this one
        // fits whole at 1280 in every look). Under live quick answers it
        // offers your own words instead.
        placeholder={
          quickShown ? 'Or type your own' : cue ? `Answer ${item.agentName} on ${cue.label}…` : `Message ${item.agentName}`
        }
        above={
          <>
            {actionError && <ThreadChatNote error>{actionError}</ThreadChatNote>}
            {attach.on && <TicketComposeFileChips files={composeFiles.files} onRemove={composeFiles.remove} />}
            {deliveryMiss && <ThreadChatNote>Saved. The agent did not receive it ({deliveryMiss}).</ThreadChatNote>}
            {/* A closed ticket takes no pick: say so, and what the box under
                it does. The daemon moves a closed ticket to Needs discussion
                when you write to it, so a reply reopens it. */}
            {options.length > 0 && !optionsLive && (
              <ThreadChatNote testId="ticket-quick-answers-closed">
                {item.status === 'dismissed' ? 'Dismissed' : 'Resolved'}. Replying reopens it.
              </ThreadChatNote>
            )}
            {quickShown && (
              <ThreadChatChips testId="ticket-quick-answers">
                {options.map((opt) => (
                  <ThreadChatChip
                    key={opt.answer}
                    testId="ticket-quick-answer"
                    on={item.answer === opt.answer}
                    disabled={!optionsLive || busy}
                    title={opt.detail === opt.label ? 'Send this as the answer' : opt.detail}
                    onClick={() => void submit(() => send(opt.answer, true))}
                  >
                    {opt.label}
                  </ThreadChatChip>
                ))}
              </ThreadChatChips>
            )}
          </>
        }
      />
    </ThreadChatScope>
  )
}
