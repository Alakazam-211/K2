// Composer compose bar docked beneath a terminal pane. The human types a
// draft (persisted per-session in the THIN CLIENT — renderer localStorage,
// per-user/per-device, NEVER the daemon which may be remote/shared — so it
// survives workspace/tab switches AND app crashes/restarts), hits
// Enter, and the message is delivered to the agent via the daemon route
// POST /cli/terminal/send-message (attributed `[from <name>] `, submitted
// once through the per-session injection lock). Esc / Ctrl+C inject the
// same PTY bytes as the terminal (cancel the current turn) without
// stealing compose focus; empty Enter/Return injects CR. Other raw TUI
// control (arrows, menu nav) still goes through the terminal itself. Renderer-hide is gated by
// composerPermitted (1c: only a view-only room hides it); the daemon decides by role.
//
// File drops: local paths are inserted into the draft; on a remote host the
// same `.k2/downloads` upload path as terminal drops runs first, then the
// host path is inserted. Window-level routing is external-drop-router
// (`[data-compose-bar]`, plus a file drop anywhere on the Thread pane that
// owns this bar). HTML5 File drops on the bar, and anywhere on the Thread
// pane around it (threadDropZone), also land here via onDrop. Draft paths
// are the attachment list (`extractImagePathsFromDraft`).
//
// Condensed UI: just the input + its placeholder hint — no title, no send
// button, no status lane, no collapse control. A successful send clears the
// box; a failed send restores the text (the box reappearing IS the feedback).

import { useRoom, useRoomProjects } from '@/components/Room/RoomContext'
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react'
import { leaveComposeHandoff, takeComposeHandoff } from './composeHandoff'
import { createPortal } from 'react-dom'
import { daemonCliGet, daemonCliPost } from '@/lib/daemon-cli'
import { filesFromDataTransfer } from '@/lib/external-drop-router'
import { composePaste } from '@/lib/compose-paste'
import { buildComposeDropPayload } from '@/lib/drop-payload'
import { dropTextOrToast } from '@/lib/drop-refusal'
import { composeAttachPayload } from '@/lib/compose-attach'
import {
  composeAttachPlan,
  pickLocalComposeFiles,
  pickRemoteComposeFile,
} from '@/lib/pick-compose-files'
import { useToastStore } from '@/stores/toast'
import { useSettingsStore } from '@/stores/settings'
import { composeBarMayTakeFocus, focusComposeAfterAttach, isEffectivelyHidden } from '@/lib/workspace-switch-focus'
import {
  type ComposeHistoryItem,
  type ComposeSlashCommand,
  type MsgResponse,
  applyComposeHistoryNav,
  applyComposeTextareaAutosize,
  clearComposeCaret,
  legacyComposeCaretStorageKey,
  COMPOSE_MODEL_COMMAND,
  COMPOSE_SLASH_MENU,
  COMPOSE_TEXTAREA_MAX_HEIGHT,
  composeModelTyped,
  filterComposeSlashMenu,
  composeCanSend,
  composeHistoryKeyAction,
  composeEmptyEnterSequence,
  composeInterruptSequence,
  composeSlashBackspaceClearsCommand,
  composeSlashInitialHighlight,
  composeSlashMenuKeyAction,
  composeSlashMenuOpenFromDraft,
  composeSlashSpaceCommit,
  composeSlashTypeaheadQuery,
  consumeComposeSlashToken,
  composeAgentNameFromProjects,
  composeMessagePlaceholder,
  fitComposePlaceholder,
  composeWaitingLabel,
  composeThreadUnreachableText,
  composerPermitted,
  extractImagePathsFromDraft,
  mapMsgResponseToStatus,
  readComposeCaret,
  removePathFromDraft,
  shouldSendOnKey,
  writeComposeCaret,
} from './terminalCompose'
import { useSessionViewChrome } from '@/components/SessionView/sessionViewChrome'
import { useThreadComposeExtras } from '@/components/SessionView/threadComposeExtras'
import { postThreadCompose } from '@/components/SessionView/overlayThread'
import {
  isInsideWorkspace,
  mergeThreadComposeFiles,
  readThreadComposeFiles,
  resolveThreadComposeFiles,
  threadComposeAttachOn,
  threadComposeFile,
  writeThreadComposeFiles,
  THREAD_POST_TOO_MANY_FILES,
  type ThreadComposeAttachInput,
  type ThreadComposeFile,
} from '@/lib/thread-compose-attachments'
import { isThreadImageFile } from '@/lib/thread-image-thumbs'
import type { ComposeInsertDetail } from '@/lib/external-drop-router'
import { scopedKey } from '@/kessel/server-scope'
import { useBrowserOverlay } from '@/lib/browser-overlay'
import { COMPOSE_TOOL, ComposeAttachButton, ComposeAttachmentChip, ComposeImageThumb } from '@/components/Thread/ComposeAttach'
import { useThreadComposeDrawer } from '@/components/SessionView/threadComposeDrawer'
import { COMPOSE_FILL_EVENT, THREAD_BOX_UNREADABLE } from '@/components/SessionView/threadReason'
import { useThreadComposeDropSource } from '@/components/Thread/threadDropZone'
import { ZenActivityDrawer } from '@/components/Zen/widgets/ZenActivityDrawer'
import {
  ThreadAttachmentChips,
  ThreadComposeBox,
  ThreadRoundButton,
  ThreadSendButton,
  THREAD_COMPOSE_BOX_EDGE,
  ThreadComposeStackSpacer,
  threadComposeLines,
  threadComposeStackNext,
  threadComposeTextSlotStyle,
} from '@/components/Thread/ThreadZenKit'
import { ThreadReplyChip, useThreadReply } from '@/components/Thread/ThreadMessageMenu'
import { useComposeModel } from '@/components/Thread/useComposeModel'
import { ComposeModelButton } from '@/components/Thread/ComposeModelButton'
import { ThreadTypingSliver } from '@/components/Thread/ThreadTypingSliver'
import { useThreadTyping, useThreadTypingSignal } from '@/lib/thread-typing'
import { THREAD_EAR_INSET_PX, ThreadReplyBar } from '@/components/Thread/ThreadReplyBar'
import { ComposeLinkPreviewRow, useComposeLinkPreview } from '@/components/Thread/ComposeLinkPreview'
import { LINK_PREVIEW_FEATURE } from '@/lib/link-preview'
import { THREAD_REPLY_TO_FEATURE, threadReplyKey, threadReplyPost } from '@/lib/thread-reply'
import { isMacPlatform } from '@/lib/desktop-chrome'
import { isStashChord, readComposeFiles, stashChordLabel, stashSourceFor } from '@/lib/prompt-stash/compose'
import { insertStashBelow, stashBody, type StashRecord } from '@/lib/prompt-stash/record'
import { saveToStash, usePromptStashStore } from '@/stores/prompt-stash'
import { planStashRestore } from '@/lib/prompt-stash/restore'
import { stashRestoreDeps } from '@/lib/prompt-stash/sync'
import { composeSlashMenuSpot } from './compose-slash-placement'
import {
  STASH_DRAWER_OUT_MS,
  StashDrawer,
  StashSquareButton,
  StashBookmark,
  composePlusMenuHeight,
  composePlusMenuItems,
  stashButtonLabel,
  stashPrefersReducedMotion,
} from '@/components/PromptStash/PromptStash'
import { clientToCssPx, useContextMenuStore } from '@/stores/context-menu'
import { useTip } from '@/lib/tip'

/** A Thread send waits this long for the Thread's address, then stops
 *  waiting and says why (the draft stays; Try again asks again). */
export const THREAD_ADDR_WAIT_MS = 10_000

interface TerminalComposeBarProps {
  /** Resolved PTY SessionId for this pane — the pane's `terminalId`. */
  sessionId: string
  /**
   * Workspace cwd for this terminal — remote drops upload into
   * `<cwd>/.k2/downloads/` (same as terminal grid drops).
   */
  workspacePath?: string
  /**
   * Inject raw PTY bytes into this pane's session (same path as
   * typing in the grid). Used for Esc / Ctrl+C turn-cancel and
   * empty Enter/Return.
   */
  onInjectInput?: (data: string) => void
  /**
   * When set, this bar always sends here (split view: one bar under
   * the PTY, one under Thread). Otherwise the session-view tab picks.
   */
  sendDestination?: 'pty' | 'thread'
  /**
   * Stable owner for the draft, its Thread files and its caret: the pane's
   * v2 agent name. A refresh respawns the PTY under a new `sessionId`, so a
   * draft keyed by `sessionId` alone was lost on every refresh. Without it
   * the bar keys by `sessionId` (a bar with no agent behind it).
   */
  draftId?: string
}

/** One canvas for measuring placeholders (lazily; none without layout). */
let placeholderCanvas: HTMLCanvasElement | null = null
function placeholderMeasureContext(): CanvasRenderingContext2D | null {
  try {
    placeholderCanvas ??= document.createElement('canvas')
    return placeholderCanvas.getContext('2d')
  } catch {
    return null
  }
}

/** Insert `chunk` into draft at caret (or append). Adds a separating space when needed. */
export function insertIntoDraft(draft: string, chunk: string, caret: number | null): string {
  const piece = chunk.trimEnd() + (chunk.endsWith(' ') ? ' ' : chunk.length > 0 ? ' ' : '')
  if (!piece.trim()) return draft
  if (caret === null || caret < 0 || caret > draft.length) {
    if (!draft) return piece
    const needSpace = !/\s$/.test(draft) && !/^\s/.test(piece)
    return draft + (needSpace ? ' ' : '') + piece
  }
  const before = draft.slice(0, caret)
  const after = draft.slice(caret)
  const needBefore = before.length > 0 && !/\s$/.test(before) && !/^\s/.test(piece)
  const mid = (needBefore ? ' ' : '') + piece
  return before + mid + after
}

/**
 * What stays in the box when a waiting send goes with the words it had at
 * Enter: nothing when the box still holds just those words; the words typed
 * after them; or the box as it is when the person changed the words before.
 */
export function composeQueuedLeftover(atEnter: string, now: string): string {
  if (now === atEnter || now.trim() === atEnter.trim()) return ''
  if (now.startsWith(atEnter)) return now.slice(atEnter.length).replace(/^\s+/, '')
  return now
}

/** Refused words back in front of the words typed after them. */
function joinComposeWords(before: string, after: string): string {
  if (!after) return before
  return /\s$/.test(before) || /^\s/.test(after) ? before + after : `${before} ${after}`
}

/** A send's words go back to the box saved under `detail.key`. */
export const COMPOSE_DRAFT_RESTORE_EVENT = 'k2:compose-draft-restore'

/** The send is safe (in the Thread outbox on disk, or delivered): the saved
 *  draft may go, unless the person has typed something else since. Works
 *  after the box that sent it is gone. */
function releaseStoredDraft(key: string, raw: string): void {
  if (!key) return
  try {
    if (localStorage.getItem(key) === raw) localStorage.removeItem(key)
  } catch {
    /* storage disabled */
  }
}

/** The send was refused: its words go back to the box, saved first (the
 *  box that sent it may have been remounted or closed meanwhile). Never
 *  over words typed since. */
function restoreStoredDraft(key: string, text: string): void {
  if (!key || !text) return
  try {
    if (!localStorage.getItem(key)) localStorage.setItem(key, text)
  } catch {
    /* storage disabled */
  }
  if (typeof window !== 'undefined') {
    window.dispatchEvent(new CustomEvent(COMPOSE_DRAFT_RESTORE_EVENT, { detail: { key, text } }))
  }
}

export function TerminalComposeBar({
  sessionId,
  workspacePath = '',
  onInjectInput,
  sendDestination,
  draftId,
}: TerminalComposeBarProps): React.JSX.Element | null {
  const tip = useTip()
  // 1c (D4) renderer-hide: the owner and every login (Admin or Member) get
  // the composer whatever the "Let agents on other servers message this
  // agent" switch says — that switch covers federated agents only.
  // The daemon decides by role (`authorize_send_message`).
  // Home M4: the ROOM's server decides, and its own project record (MS3).
  const room = useRoom()
  const scope = room.scope
  // A view-only room sends nothing to its server: no composer.
  // A project chat for a login that may only read it: no box either.
  const readOnlyThread = useThreadComposeExtras()?.readOnly === true
  const permitted = composerPermitted({ readOnly: room.readOnly || readOnlyThread })
  // Match Code Editor → Appearance → Font Size (default 12).
  const editorFontSize = useSettingsStore((s) => s.editor.fontSize) || 13
  // MS3 — the pane's workspace path resolves in its room's own list.
  const agentName = useRoomProjects((projects) =>
    composeAgentNameFromProjects(projects, workspacePath),
  )
  const sessionChrome = useSessionViewChrome()
  // A ticket's discussion (TicketThreadPane): its quick answers over the
  // box, its own hint, and no "/" commands.
  const extras = useThreadComposeExtras()
  const slashOn = extras?.slash !== false
  // The agent by the name its view shows ("Message Atlas", as its tile's bar
  // and the Thread's empty state say), else the Agents-list name.
  const basePlaceholder = extras?.placeholder ?? composeMessagePlaceholder(sessionChrome?.displayName || agentName)
  // The Thread's bar wears the Zen Thread widget's look (2026-10-16); the
  // terminal's bar keeps its own. Same keys, same commands, same send.
  const zenLook = sendDestination === 'thread'
  const threadDrawer = useThreadComposeDrawer()
  const sendOnThread =
    sendDestination === 'thread' ||
    (sendDestination !== 'pty' && sessionChrome?.viewTab === 'thread')
  const threadAddr = sessionChrome?.overlayAddr ?? ''
  // thread-reasons-v1: while the Thread can't be read, the box takes nothing
  // and says why (the draft stays); Try again is on the Thread.
  const threadUnreadable = sendOnThread && threadDrawer?.unreadable === true
  const threadUnreadableRef = useRef(threadUnreadable)
  threadUnreadableRef.current = threadUnreadable
  const messagePlaceholder = threadUnreadable ? THREAD_BOX_UNREADABLE : basePlaceholder
  const [threadAddrError, setThreadAddrError] = useState<string | null>(null)
  // A waiting send that gave up (THREAD_ADDR_WAIT_MS): the bar says why and
  // offers Try again. The draft stays.
  const [addrWaitGaveUp, setAddrWaitGaveUp] = useState(false)
  // stash-sync-v1: why a chosen stash's files didn't all come back.
  const [stashNotes, setStashNotes] = useState<string[]>([])
  useEffect(() => {
    // A new address (the chat was renamed, S4) clears a stale send error.
    setThreadAddrError(null)
    setAddrWaitGaveUp(false)
  }, [sendOnThread, threadAddr])
  // prd-thread-message-menu-v1: a message's Reply waits here as a chip and
  // rides the next Thread send as a quote (lib/thread-reply).
  const reply = useThreadReply(sendOnThread && threadAddr ? threadReplyKey(scope, threadAddr) : null)

  // Draft persistence (thin client): key the draft by this pane's PTY session
  // and back it with localStorage so switching workspaces/tabs restores each
  // composer's own text instead of clearing it, and a crash/restart never loses
  // it. Per-user/per-device by nature (localStorage is the desktop app's own
  // storage); the draft never touches the daemon.
  // Home M1: prefixed with the server's host key (`<hostKey>|…`).
  // Keyed by the pane's agent (`draftId`) when the host passes one, so the
  // text survives a refresh (new PTY, new `sessionId`, remounted bar).
  // The Thread's box shows before its session is up (the pinned Chat's
  // ensure, a tile still checking, an asleep agent) and through a respawn:
  // the session body draws it with the pane's `draftId` (SessionColumns), so
  // a session arriving or changing never swaps or wipes the text. No owner
  // at all: memory only.
  const draftOwner = draftId ? `agent:${draftId}` : sessionId
  const draftKey = draftOwner
    ? scopedKey(scope, sendOnThread ? `k2:composer:draft:${draftOwner}:thread` : `k2:composer:draft:${draftOwner}`)
    : ''
  const [draft, setDraft] = useState<string>(() => {
    if (!draftKey) return ''
    try {
      return localStorage.getItem(draftKey) ?? ''
    } catch {
      return ''
    }
  })
  const [sending, setSending] = useState(false)
  // A Thread send made before the Thread has an address (a side chat whose
  // session is still starting): the draft stays, Send waits, and it goes by
  // itself once the address comes.
  const [queued, setQueued] = useState(false)
  const [history, setHistory] = useState<string[]>([])
  const [historyIndex, setHistoryIndex] = useState(-1)
  const [slashCommand, setSlashCommand] = useState<ComposeSlashCommand | null>(null)
  const [slashMenuOpen, setSlashMenuOpen] = useState(false)
  const [slashMenuFromTypeahead, setSlashMenuFromTypeahead] = useState(false)
  const [slashHighlight, setSlashHighlight] = useState(0)
  const [slashMenuPos, setSlashMenuPos] = useState<{ left: number; bottom: number } | null>(null)
  const historyDraftRef = useRef('')
  const textareaRef = useRef<HTMLTextAreaElement>(null)
  const barRef = useRef<HTMLDivElement>(null)
  // The box's root as state too: the drop listener follows a redrawn root.
  const [barEl, setBarEl] = useState<HTMLDivElement | null>(null)
  const setBar = useCallback((el: HTMLDivElement | null) => {
    barRef.current = el
    setBarEl(el)
  }, [])
  const fileInputRef = useRef<HTMLInputElement>(null)
  const slashBtnRef = useRef<HTMLButtonElement>(null)
  const slashMenuRef = useRef<HTMLDivElement>(null)
  // 0.46.13: `/model` and the model chip (this chat only; the daemon's switch).
  const composeModel = useComposeModel({
    scope,
    sessionId,
    thread: sendOnThread ? threadAddr : undefined,
    anchor: () => barRef.current,
    refocus: () => textareaRef.current?.focus(),
  })
  // Who else is typing in this agent's Thread (the sliver under the box),
  // and this person's own typing, said on the Thread's socket.
  const typingNames = useThreadTyping(scope, threadAddr)
  const noteTyping = useThreadTypingSignal(scope, threadAddr)
  // The sliver's row is kept in every agent chat (its box never moves);
  // a bare terminal has no Thread and no sliver.
  const typingRow = sessionChrome !== null
  const imagePaths = extractImagePathsFromDraft(draft)
  // Prompt stash (spec-prompt-stash-v1): the person's saved drafts on this
  // device. Cmd+S saves the draft, then clears the box; on an empty box it
  // opens the drawer. While the drawer is open the activity bar slides away.
  const [stashOpen, setStashOpen] = useState(false)
  const [stashing, setStashing] = useState(false)
  const stashItems = usePromptStashStore((s) => s.items)
  const stashLoaded = usePromptStashStore((s) => s.loaded)
  const stashRemoveAfterUse = usePromptStashStore((s) => s.removeAfterUse)
  const stashChord = stashChordLabel(isMacPlatform())
  // A Reply picked in the Thread: the box takes focus, ready for the words.
  const replyNonce = reply.target?.nonce
  useEffect(() => {
    if (replyNonce === undefined) return
    textareaRef.current?.focus()
  }, [replyNonce])
  useEffect(() => {
    if (usePromptStashStore.getState().loaded) return
    void usePromptStashStore.getState().load().catch((err: unknown) => console.warn('[stash] load failed:', err))
  }, [])

  // S4 (thread-attachments-v1): on a Thread send to a server that takes
  // them, picked/dropped files wait here as chips and ride the post as
  // `attachments` (not path text). Kept beside the draft (localStorage), so
  // they survive a tab switch and a refused send. Without the feature the
  // old path text goes into the draft.
  const threadFilesOn = sendOnThread && threadComposeAttachOn(scope)
  const threadFilesKey = draftOwner ? `${scopedKey(scope, `k2:composer:draft:${draftOwner}:thread`)}:files` : ''
  const [threadFiles, setThreadFiles] = useState<ThreadComposeFile[]>(() =>
    threadFilesKey ? readThreadComposeFiles(threadFilesKey) : [],
  )
  const threadFilesLoadedKey = useRef(threadFilesKey)
  useEffect(() => {
    const prev = threadFilesLoadedKey.current
    if (prev === threadFilesKey) return
    threadFilesLoadedKey.current = threadFilesKey
    const stored = threadFilesKey ? readThreadComposeFiles(threadFilesKey) : []
    // Files attached while the box had no owner yet stay on it.
    if (!prev) setThreadFiles((cur) => (cur.length > 0 ? cur : stored))
    else setThreadFiles(stored)
  }, [threadFilesKey])
  useEffect(() => {
    if (!threadFilesKey || threadFilesLoadedKey.current !== threadFilesKey) return
    writeThreadComposeFiles(threadFilesKey, threadFiles)
  }, [threadFiles, threadFilesKey])
  const pendingFiles = threadFilesOn ? threadFiles : []
  // link-preview-v1: "Show preview" for the draft's link (nothing fetched
  // while typing), the chip once asked, and the send's `linkPreview`. Off
  // on a server without the feature or with this computer's setting off.
  const linkPreviewsSend = useSettingsStore((s) => s.linkPreviewsSend)
  const linkPreview = useComposeLinkPreview({
    scope,
    draft,
    enabled: sendOnThread && linkPreviewsSend && scope.serverSupports(LINK_PREVIEW_FEATURE),
  })
  const linkPreviewField = linkPreview.postField

  // Reload the saved draft when the pane's draft owner changes — this component
  // can be reused for another agent on a workspace/tab switch without
  // remounting. The PTY's `sessionId` arriving after a refresh is no change.
  // Text typed while the box had no owner yet (memory only) stays on screen
  // and is saved under the owner it gets.
  const draftLoadedKey = useRef(draftKey)
  useEffect(() => {
    const prev = draftLoadedKey.current
    if (prev === draftKey) return
    draftLoadedKey.current = draftKey
    let stored = ''
    if (draftKey) {
      try {
        stored = localStorage.getItem(draftKey) ?? ''
      } catch {
        stored = ''
      }
    }
    if (!prev && draftKey) {
      setDraft((cur) => cur || stored)
      return
    }
    setDraft(stored)
    setHistoryIndex(-1)
    historyDraftRef.current = ''
    setSlashCommand(null)
    setSlashMenuOpen(false)
    setSlashMenuFromTypeahead(false)
    setSlashHighlight(0)
  }, [draftKey])

  // Drafts saved under an older key come over once, unless this box already
  // has words or files: the PTY session's (before `agent:<draftId>`), and a
  // preview build's Thread pane key (`thread:<path>|<agent>`).
  const legacyDraftKeys = (() => {
    if (!draftId) return [] as string[]
    const keys: string[] = []
    if (sessionId) keys.push(scopedKey(scope, sendOnThread ? `k2:composer:draft:${sessionId}:thread` : `k2:composer:draft:${sessionId}`))
    if (sendOnThread && sessionChrome?.agentName === draftId) {
      keys.push(scopedKey(scope, `k2:composer:draft:thread:${sessionChrome.projectPath?.trim() ?? ''}|${draftId}`))
    }
    return keys
  })()
  const legacyDraftKeysId = legacyDraftKeys.join('\n')
  useEffect(() => {
    if (!draftKey || !legacyDraftKeysId) return
    for (const key of legacyDraftKeysId.split('\n')) {
      let old: string | null = null
      let oldFiles: ThreadComposeFile[] = []
      try {
        old = localStorage.getItem(key)
        if (old !== null) localStorage.removeItem(key)
        if (sendOnThread) {
          oldFiles = readThreadComposeFiles(`${key}:files`)
          if (oldFiles.length > 0) localStorage.removeItem(`${key}:files`)
        }
      } catch {
        return
      }
      const oldText = old ?? ''
      if (oldText) setDraft((cur) => cur || oldText)
      if (oldFiles.length > 0) setThreadFiles((cur) => (cur.length > 0 ? cur : oldFiles))
    }
  }, [draftKey, legacyDraftKeysId, sendOnThread])

  // Persist on every change (localStorage writes are cheap + synchronous — this
  // is the crash-durable store). An empty draft clears the key — except the
  // box a send just emptied: the saved words stay until the send is safe
  // (in the Thread outbox on disk, or delivered), so a reload, a remount
  // (a room's failure gate, a server switch) or a crash on the way never
  // loses them (thread-send-resilience 2026-11-11).
  const draftKeyRef = useRef(draftKey)
  draftKeyRef.current = draftKey
  const keepStoredDraftRef = useRef<{ key: string; raw: string } | null>(null)
  useEffect(() => {
    if (!draftKey) return
    try {
      if (draft) {
        // New words: they are what is saved now.
        keepStoredDraftRef.current = null
        localStorage.setItem(draftKey, draft)
      } else if (keepStoredDraftRef.current?.key !== draftKey) {
        localStorage.removeItem(draftKey)
        clearComposeCaret(draftKey)
      }
    } catch {
      /* storage disabled/full — draft just won't persist */
    }
  }, [draft, draftKey])

  // The caret is kept beside the draft (`<draftKey>:caret`) since 0.47.0.
  // The old key, one per agent for its Thread AND terminal boxes, is never
  // read; it goes (unprefixed, and as the server-key migration moved it).
  useEffect(() => {
    if (!draftOwner) return
    const old = legacyComposeCaretStorageKey(draftOwner)
    try {
      localStorage.removeItem(old)
      localStorage.removeItem(scopedKey(scope, old))
    } catch {
      /* storage disabled */
    }
  }, [draftOwner, scope])

  // A send's words come back to this box (a refusal), even when the send
  // was made by an earlier mount of it.
  useEffect(() => {
    const onRestore = (ev: Event): void => {
      const detail = (ev as CustomEvent<{ key: string; text: string }>).detail
      if (!detail || !detail.key || detail.key !== draftKeyRef.current) return
      setDraft((cur) => (cur.length === 0 ? detail.text : cur))
    }
    window.addEventListener(COMPOSE_DRAFT_RESTORE_EVENT, onRestore)
    return () => window.removeEventListener(COMPOSE_DRAFT_RESTORE_EVENT, onRestore)
  }, [])

  // Auto-grow with real draft text only. Empty boxes stay one line —
  // the long placeholder used to wrap (especially before width settled
  // or on a hidden tab) and pin every bar at the 160px cap until typed.
  // The Thread's box stacks past 3 lines (text above, buttons under it;
  // "really clean"). The rule is the shared kit's.
  const [stacked, setStacked] = useState(false)
  const autoGrow = useCallback(() => {
    const el = textareaRef.current
    if (!el || isEffectivelyHidden(el)) return
    applyComposeTextareaAutosize(el, editorFontSize)
    if (zenLook) {
      const lines = threadComposeLines(el, editorFontSize * 1.4, 8)
      setStacked((cur) => threadComposeStackNext({ stacked: cur, lines, width: el.clientWidth, rowChrome: composeRowChromeWidth() }))
    }
  }, [editorFontSize, zenLook])

  useEffect(() => {
    autoGrow()
  }, [draft, autoGrow])

  // The empty box is one line: a placeholder longer than the box ("Message
  // Design System" in a 230px tile) is cut to fit with an ellipsis rather
  // than wrapping to a second line the box hides. Written on the element
  // (no re-render); the full words stay as its aria-placeholder.
  const fitPlaceholder = useCallback(() => {
    const el = textareaRef.current
    if (!el) return
    let shown = messagePlaceholder
    if (!isEffectivelyHidden(el) && typeof getComputedStyle === 'function') {
      const cs = getComputedStyle(el)
      const width = el.clientWidth - (parseFloat(cs.paddingLeft) || 0) - (parseFloat(cs.paddingRight) || 0)
      const ctx = width > 0 ? placeholderMeasureContext() : null
      if (ctx) {
        ctx.font = cs.font || `${cs.fontSize} ${cs.fontFamily}`
        shown = fitComposePlaceholder(messagePlaceholder, width - 1, (t) => ctx.measureText(t).width)
      }
    }
    if (el.placeholder !== shown) el.placeholder = shown
    if (shown === messagePlaceholder) el.removeAttribute('aria-placeholder')
    else el.setAttribute('aria-placeholder', messagePlaceholder)
  }, [messagePlaceholder])

  const fitPlaceholderRef = useRef(fitPlaceholder)
  fitPlaceholderRef.current = fitPlaceholder
  useLayoutEffect(() => {
    fitPlaceholder()
  }, [fitPlaceholder])

  useEffect(() => {
    const el = textareaRef.current
    if (!el || typeof ResizeObserver === 'undefined') return
    const ro = new ResizeObserver(() => {
      autoGrow()
      fitPlaceholderRef.current()
    })
    ro.observe(el)
    return () => ro.disconnect()
  }, [autoGrow])

  // The caret is saved with the words it belongs to (their length and a
  // short hash) and put back on focus only for those same words; else the
  // caret goes to the end. An empty box saves none. A press on the words
  // themselves places the caret (the browser does): nothing is put back.
  const pointerFocusRef = useRef(false)
  const persistCaret = useCallback(() => {
    const el = textareaRef.current
    if (!el || !draftKey) return
    writeComposeCaret(draftKey, el.selectionStart, el.selectionEnd, el.value)
  }, [draftKey])

  const restoreCaret = useCallback(() => {
    const el = textareaRef.current
    if (!el) return
    if (pointerFocusRef.current) {
      pointerFocusRef.current = false
      return
    }
    const { start, end } = readComposeCaret(draftKey, el.value)
    el.setSelectionRange(start, end)
  }, [draftKey])

  // The box drawn again by another tree (the pinned Chat's starting body
  // gives way to its terminal pane when the session comes up): a box that
  // had the caret hands it, its text and its "/" command to the new one
  // with the same draft, before paint (composeHandoff.ts). In the same
  // commit, always; a render or two later (lag), only while the focus is
  // still nowhere (it dropped with the old box) and for the same words the
  // new box was built from (nothing changed them meanwhile).
  const slashCommandRef = useRef(slashCommand)
  slashCommandRef.current = slashCommand
  useLayoutEffect(() => {
    const el = textareaRef.current
    if (!el || !draftKey) return
    const handoff = takeComposeHandoff(draftKey, (h, late) => {
      if (isEffectivelyHidden(el)) return false
      if (!late) return true
      const active = document.activeElement
      return h.text.length > 0 && h.text === el.value && (active === null || active === document.body)
    })
    if (handoff) {
      // The words as they were on the old box (the saved draft can be a
      // keystroke behind). Set on the element first, so React's re-render
      // to the same value leaves the caret alone.
      if (el.value !== handoff.text) {
        el.value = handoff.text
        setDraft(handoff.text)
      }
      if (handoff.command) setSlashCommand(handoff.command)
      if (document.activeElement !== el) el.focus({ preventScroll: true })
      const len = el.value.length
      el.setSelectionRange(Math.min(handoff.start, len), Math.min(handoff.end, len))
    }
    return () => {
      if (!el.isConnected || document.activeElement !== el) return
      // The words as they are now are the saved draft too (this box's own
      // save can be a keystroke behind), so a box built from storage a
      // render later starts from them.
      if (el.value) {
        try {
          localStorage.setItem(draftKey, el.value)
        } catch {
          /* storage disabled */
        }
      }
      leaveComposeHandoff(draftKey, {
        text: el.value,
        start: el.selectionStart,
        end: el.selectionEnd,
        command: slashCommandRef.current,
      })
    }
  }, [draftKey])

  // Workspace-switch "Message agent" pref: take the caret when this bar
  // mounts (or its session changes) so we win the race against the
  // terminal-grid remount. Terminal-mode users are left alone, and so are
  // hidden tabs, open dialogs, a caret in another field, and a PTY bar
  // when the Thread's composer is on screen in the same room (Thread first).
  useEffect(() => {
    if (useSettingsStore.getState().workspaceSwitchFocus !== 'composer') return
    const id = requestAnimationFrame(() => {
      const el = textareaRef.current
      // Already typing here (the session just came up): leave the caret be.
      if (!el || document.activeElement === el || !composeBarMayTakeFocus(el)) return
      el.focus()
      restoreCaret()
    })
    return () => cancelAnimationFrame(id)
  }, [sessionId, restoreCaret])

  // Workspace-shared send history (daemon). Drafts stay localStorage.
  useEffect(() => {
    setHistoryIndex(-1)
    historyDraftRef.current = ''
    if (!workspacePath) {
      setHistory([])
      return
    }
    let cancelled = false
    void daemonCliGet<{ items?: ComposeHistoryItem[] }>(scope, 'terminal/compose-history', {
      workspace_path: workspacePath,
    })
      .then((resp) => {
        if (cancelled) return
        const bodies = (resp.items ?? [])
          .map((item) => item.body)
          .filter((body) => typeof body === 'string' && body.length > 0)
        setHistory(bodies)
      })
      .catch(() => {
        if (!cancelled) setHistory([])
      })
    return () => {
      cancelled = true
    }
  }, [workspacePath])

  // null: nothing to insert (a refused drop already toasted why).
  const insertPathsText = useCallback((payload: string | null) => {
    if (!payload) return
    const el = textareaRef.current
    const caret = el ? el.selectionStart : null
    setDraft((cur) => {
      const next = insertIntoDraft(cur, payload, caret)
      // Restore caret after React re-render.
      requestAnimationFrame(() => {
        const ta = textareaRef.current
        if (!ta) return
        const pos = Math.min(
          (caret ?? cur.length) + (next.length - cur.length),
          next.length,
        )
        ta.focus()
        ta.setSelectionRange(pos, pos)
      })
      return next
    })
  }, [])

  // S4: files become chips waiting to ride the Thread post. `onServer`:
  // the paths are already on the Thread's server (a server-side pick, an
  // upload the drop router did): one inside the workspace is attached, one
  // outside goes in as text as before (it can't be copied from here).
  // Anything else resolves through `resolveThreadComposeFiles` (a local
  // file in the workspace as it is, the rest uploaded to `.k2/downloads`).
  const addThreadFiles = useCallback(
    async (input: ThreadComposeAttachInput & { onServer?: boolean }) => {
      let got: ThreadComposeFile[] | null
      try {
        if (input.onServer) {
          const paths = input.paths ?? []
          const inside = paths.filter((p) => isInsideWorkspace(p, workspacePath))
          const outside = paths.filter((p) => !inside.includes(p))
          if (outside.length > 0) insertPathsText(dropTextOrToast(buildComposeDropPayload(outside)))
          got = inside.map(threadComposeFile)
        } else {
          got = await resolveThreadComposeFiles(scope, { ...input, workspacePath })
        }
      } catch (err) {
        useToastStore.getState().addToast(`Couldn't attach: ${err instanceof Error ? err.message : String(err)}`, 'error')
        return
      }
      if (!got || got.length === 0) return
      const add = got
      setThreadFiles((cur) => {
        const merged = mergeThreadComposeFiles(cur, add)
        if (merged.dropped > 0) setThreadAddrError(THREAD_POST_TOO_MANY_FILES)
        return merged.files
      })
      // Ready to type (or Return sends the files), caret after any words;
      // never over a dialog or into a hidden chat (focusComposeAfterAttach).
      requestAnimationFrame(() => {
        if (focusComposeAfterAttach(textareaRef.current)) persistCaret()
      })
    },
    [insertPathsText, persistCaret, scope, workspacePath],
  )
  const removeThreadFile = useCallback((path: string) => {
    setThreadFiles((cur) => cur.filter((f) => f.path !== path))
  }, [])

  // Window-level external-drop-router / internal file-drag → insert event.
  // Bound to the box's root as it is now (`barEl`), so a redrawn root still
  // listens. Taking it is `preventDefault`: the router says so when no box
  // took a drop, never a silent one.
  useEffect(() => {
    const el = barEl
    if (!el) return
    const onInsert = (e: Event) => {
      const detail = (e as CustomEvent<ComposeInsertDetail>).detail
      if (threadFilesOn && detail?.paths && detail.paths.length > 0) {
        e.preventDefault()
        void addThreadFiles({ paths: detail.paths, onServer: detail.uploaded === true })
        return
      }
      // Attached files take any name; typed text can't take every one.
      if (detail?.refusal) {
        e.preventDefault()
        useToastStore.getState().addToast(detail.refusal, 'warning')
        return
      }
      const data = detail?.data
      if (data) {
        e.preventDefault()
        insertPathsText(data)
      }
    }
    el.addEventListener('k2:compose-insert', onInsert)
    return () => el.removeEventListener('k2:compose-insert', onInsert)
  }, [barEl, insertPathsText, addThreadFiles, threadFilesOn])

  // The lead agent's empty conversation: a message to try goes in the box,
  // never sent. An empty box takes it as it is; words already there stay,
  // and it goes on a new line under them.
  useEffect(() => {
    const el = barEl
    if (!el) return
    const onFill = (e: Event) => {
      const text = (e as CustomEvent<{ text?: unknown }>).detail?.text
      if (typeof text !== 'string' || !text || threadUnreadableRef.current) return
      e.preventDefault()
      setDraft((cur) => {
        const next = cur.trim() ? `${cur.replace(/\s+$/, '')}\n${text}` : text
        requestAnimationFrame(() => {
          const ta = textareaRef.current
          if (!ta) return
          ta.focus()
          ta.setSelectionRange(next.length, next.length)
        })
        return next
      })
    }
    el.addEventListener(COMPOSE_FILL_EVENT, onFill)
    return () => el.removeEventListener(COMPOSE_FILL_EVENT, onFill)
  }, [barEl])

  const handleDragOver = useCallback((e: React.DragEvent) => {
    e.preventDefault()
    e.stopPropagation()
    if (e.dataTransfer) e.dataTransfer.dropEffect = 'copy'
  }, [])

  // Files handed to the box (a drop, a paste): on a Thread that takes
  // files they wait as chips (`addThreadFiles`, the picker's path);
  // otherwise their paths go into the draft, uploaded first when they
  // aren't on the server already. Paths on this computer win; browser
  // files (no path: the web client, a pasted screenshot) upload.
  const takeFiles = useCallback(
    (paths: string[], browserFiles: File[]): boolean => {
      if (paths.length > 0) {
        if (threadFilesOn) {
          void addThreadFiles({ paths })
        } else if (scope.isRemote) {
          void composeAttachPayload(scope, { paths, workspacePath }).then((payload) => {
            if (payload) insertPathsText(payload)
          })
        } else {
          insertPathsText(dropTextOrToast(buildComposeDropPayload(paths)))
        }
        return true
      }
      // Hosted web / no File.path — upload File bytes then insert host path.
      if (browserFiles.length > 0) {
        if (threadFilesOn) {
          void addThreadFiles({ files: browserFiles })
          return true
        }
        void composeAttachPayload(scope, { files: browserFiles, workspacePath }).then((payload) => {
          if (payload) insertPathsText(payload)
        })
        return true
      }
      return false
    },
    [addThreadFiles, insertPathsText, scope, threadFilesOn, workspacePath],
  )

  const handleDrop = useCallback(
    (e: React.DragEvent) => {
      e.preventDefault()
      e.stopPropagation()
      const files = e.dataTransfer.files
      if (files && files.length > 0) {
        const paths: string[] = []
        for (let i = 0; i < files.length; i++) {
          const p = (files[i] as unknown as { path?: string }).path
          if (p) paths.push(p)
        }
        if (takeFiles(paths, paths.length > 0 ? [] : filesFromDataTransfer(e.dataTransfer))) return
      }
      // Internal path list (text/plain from some drag sources)
      const text = e.dataTransfer.getData('text/plain')
      if (text?.trim()) insertPathsText(text.trim() + ' ')
    },
    [insertPathsText, takeFiles],
  )

  // Cmd+V with an image (a screenshot, a browser's Copy Image) or a copied
  // file on the clipboard: attached as if picked (`takeFiles`). A field's
  // own paste drops files, so before 0.46.18 the image was lost without a
  // word. Text pastes as text; with files, the text still pastes unless it
  // is only their names or the image's address (`composePaste`).
  const handlePaste = useCallback(
    (e: React.ClipboardEvent<HTMLTextAreaElement>) => {
      const pasted = composePaste(e.clipboardData)
      if (!pasted) return
      if (!pasted.keepText) e.preventDefault()
      takeFiles(pasted.paths, pasted.files)
    },
    [takeFiles],
  )
  // Under a Thread pane, a file dropped anywhere on the pane comes here
  // too (threadDropZone): this same handler, so the same limits and
  // refusals. A box that renders nothing (view-only) offers none.
  useThreadComposeDropSource(permitted, handleDrop)

  const handleAttachClick = useCallback(() => {
    // Home M5: in a Home room on another server, "+" picks files on THIS
    // computer and uploads them to the room's server (its `.k2/downloads`),
    // then pastes that server's paths — the same as a file dropped on the
    // composer there (MS19). It never browses the window's server.
    if (!room.isPrimary && scope.isRemote) {
      void pickLocalComposeFiles()
        .then(async (paths) => {
          if (!paths || paths.length === 0) return
          if (threadFilesOn) return addThreadFiles({ paths })
          const payload = await composeAttachPayload(scope, { paths, workspacePath })
          if (payload) insertPathsText(payload)
        })
        .catch((err) => {
          useToastStore.getState().addToast(
            `Couldn't attach: ${err instanceof Error ? err.message : String(err)}`,
            'error',
          )
        })
      return
    }
    const plan = composeAttachPlan()
    if (plan.kind === 'native') {
      void pickLocalComposeFiles()
        .then((paths) => {
          if (!paths || paths.length === 0) return
          if (threadFilesOn) return addThreadFiles({ paths })
          insertPathsText(dropTextOrToast(buildComposeDropPayload(paths)))
        })
        .catch((err) => {
          useToastStore.getState().addToast(
            `Couldn't attach: ${err instanceof Error ? err.message : String(err)}`,
            'error',
          )
        })
      return
    }
    if (plan.kind === 'web-input') {
      fileInputRef.current?.click()
      return
    }
    void pickRemoteComposeFile().then((path) => {
      if (!path) return
      // A file picked on the server: already there.
      if (threadFilesOn) return addThreadFiles({ paths: [path], onServer: true })
      insertPathsText(dropTextOrToast(buildComposeDropPayload([path])))
    })
  }, [addThreadFiles, insertPathsText, room, scope, threadFilesOn, workspacePath])

  const handleLocalFiles = useCallback(
    (e: React.ChangeEvent<HTMLInputElement>) => {
      const list = e.target.files
      e.target.value = ''
      if (!list || list.length === 0) return
      const paths: string[] = []
      for (let i = 0; i < list.length; i++) {
        const p = (list[i] as unknown as { path?: string }).path
        if (p) paths.push(p)
      }
      if (paths.length > 0) {
        if (threadFilesOn) {
          void addThreadFiles({ paths })
          return
        }
        insertPathsText(dropTextOrToast(buildComposeDropPayload(paths)))
        return
      }
      const browserFiles = Array.from(list)
      if (browserFiles.length > 0) {
        if (threadFilesOn) {
          void addThreadFiles({ files: browserFiles })
          return
        }
        void composeAttachPayload(scope, { files: browserFiles, workspacePath }).then((payload) => {
          if (payload) insertPathsText(payload)
        })
      }
    },
    [addThreadFiles, insertPathsText, scope, threadFilesOn, workspacePath],
  )

  // Closing slides the drawer back out first (STASH_DRAWER_OUT_MS), then
  // unmounts it; with reduced motion it goes at once. Opening again while
  // it leaves keeps it.
  const [stashClosing, setStashClosing] = useState(false)
  const stashCloseTimer = useRef<number | null>(null)
  const closeStash = useCallback((refocus = true) => {
    if (stashCloseTimer.current !== null) window.clearTimeout(stashCloseTimer.current)
    stashCloseTimer.current = null
    if (stashPrefersReducedMotion()) {
      setStashClosing(false)
      setStashOpen(false)
    } else {
      setStashClosing(true)
      stashCloseTimer.current = window.setTimeout(() => {
        stashCloseTimer.current = null
        setStashClosing(false)
        setStashOpen(false)
      }, STASH_DRAWER_OUT_MS)
    }
    if (refocus) requestAnimationFrame(() => textareaRef.current?.focus())
  }, [])
  const openStash = useCallback(() => {
    if (stashCloseTimer.current !== null) window.clearTimeout(stashCloseTimer.current)
    stashCloseTimer.current = null
    setStashClosing(false)
    setStashOpen(true)
  }, [])
  useEffect(
    () => () => {
      if (stashCloseTimer.current !== null) window.clearTimeout(stashCloseTimer.current)
    },
    [],
  )

  // Save the whole draft, THEN clear the box (a crash between the two can't
  // lose it). Attached files are read into the stash first; one that can't
  // be read keeps the draft where it is.
  const stashDraft = useCallback(async () => {
    if (stashing) return
    const startDraft = draft
    const startFiles = pendingFiles
    const inlinePaths = extractImagePathsFromDraft(startDraft)
    const text = inlinePaths.reduce((cur, p) => removePathFromDraft(cur, p), startDraft).trim()
    const paths = [...startFiles.map((f) => f.path), ...inlinePaths]
    if (!text && paths.length === 0) return
    setStashing(true)
    try {
      const files = await readComposeFiles(scope, paths)
      const agent = threadAddr || agentName || workspacePath.split('/').pop() || ''
      const result = await saveToStash(
        { text, source: await stashSourceFor(scope, agent, sessionChrome?.displayName || agentName) },
        files,
      )
      if (result.status !== 'saved') return
      // Clear only what was saved: text typed meanwhile stays.
      setDraft((cur) => (cur === startDraft ? '' : cur))
      if (startFiles.length > 0) {
        const saved = new Set(startFiles.map((f) => f.path))
        setThreadFiles((cur) => cur.filter((f) => !saved.has(f.path)))
      }
      setHistoryIndex(-1)
      historyDraftRef.current = ''
    } catch (err) {
      useToastStore.getState().addToast(`Couldn't stash: ${err instanceof Error ? err.message : String(err)}. Your draft is still here.`, 'error')
    } finally {
      setStashing(false)
    }
  }, [agentName, draft, pendingFiles, scope, sessionChrome?.displayName, stashing, threadAddr, workspacePath])

  // The "+" menu (the phone's): attach, then "Save to stash" (what the
  // chord does), dimmed while there is nothing to save. It opens above the
  // "+", which sits at the bottom of the window.
  const plusBtnRef = useRef<HTMLButtonElement>(null)
  const [plusMenuOpen, setPlusMenuOpen] = useState(false)
  const canStashDraft = !stashing && (draft.trim().length > 0 || pendingFiles.length > 0)
  const openPlusMenu = useCallback(() => {
    const items = composePlusMenuItems({ attach: true, canStash: canStashDraft, chord: stashChord })
    const r = plusBtnRef.current?.getBoundingClientRect()
    const x = r ? clientToCssPx(r.left) : 0
    const y = r ? Math.max(4, clientToCssPx(r.top) - composePlusMenuHeight(items) - 4) : 0
    setPlusMenuOpen(true)
    void useContextMenuStore
      .getState()
      .show(x, y, items)
      .then((picked) => {
        setPlusMenuOpen(false)
        if (picked === 'attach') handleAttachClick()
        else if (picked === 'stash') void stashDraft()
      })
  }, [canStashDraft, handleAttachClick, stashChord, stashDraft])

  // Put a stash into the box: below any text, its files attached again
  // (uploaded to this composer's server). It stays in the stash unless
  // "Remove after use" is on.
  const pickStash = useCallback(
    async (rec: StashRecord) => {
      const body = stashBody(rec)
      setDraft((cur) => insertStashBelow(cur, body))
      setHistoryIndex(-1)
      historyDraftRef.current = ''
      closeStash(false)
      requestAnimationFrame(() => {
        const ta = textareaRef.current
        if (!ta) return
        ta.focus()
        ta.setSelectionRange(ta.value.length, ta.value.length)
      })
      setStashNotes([])
      try {
        if (rec.attachments.length > 0) {
          // stash-sync-v1: a file comes back only on the device that saved
          // it, and only while it's still there; the rest get a note.
          const plan = await planStashRestore(rec, stashRestoreDeps())
          setStashNotes(plan.notes)
          if (plan.files.length > 0) {
            if (threadFilesOn) await addThreadFiles({ files: plan.files })
            else {
              const payload = await composeAttachPayload(scope, { files: plan.files, workspacePath })
              if (payload) insertPathsText(payload)
            }
          }
          if (plan.paths.length > 0) {
            if (threadFilesOn) await addThreadFiles({ paths: plan.paths })
            else {
              const payload = await composeAttachPayload(scope, { paths: plan.paths, workspacePath })
              if (payload) insertPathsText(payload)
            }
          }
        }
        await usePromptStashStore.getState().markUsed(rec.id)
      } catch (err) {
        useToastStore.getState().addToast(`Couldn't restore the stash's files: ${err instanceof Error ? err.message : String(err)}`, 'error')
      }
    },
    [addThreadFiles, closeStash, insertPathsText, scope, threadFilesOn, workspacePath],
  )

  const removeStash = useCallback((id: string) => {
    void usePromptStashStore.getState().remove(id).catch((err: unknown) => {
      useToastStore.getState().addToast(`Couldn't remove it: ${err instanceof Error ? err.message : String(err)}`, 'error')
    })
  }, [])

  const toggleStash = useCallback(() => {
    if (stashOpen && !stashClosing) closeStash()
    else openStash()
  }, [closeStash, openStash, stashClosing, stashOpen])

  // A press outside the bar closes the stash (the activity bar comes back).
  useEffect(() => {
    if (!stashOpen || stashClosing) return
    const onDown = (e: MouseEvent): void => {
      const t = e.target as Node | null
      if (t && barRef.current?.contains(t)) return
      // The cap question and the context menu sit outside the bar.
      if (t instanceof Element && t.closest('[role="dialog"], [role="alertdialog"], [role="menu"]')) return
      closeStash(false)
    }
    document.addEventListener('mousedown', onDown)
    return () => document.removeEventListener('mousedown', onDown)
  }, [closeStash, stashClosing, stashOpen])

  // A waiting send's words as they were at Enter: they are what goes once
  // the address comes, never what the box holds by then (half typed).
  const queuedTextRef = useRef<string | null>(null)
  const send = useCallback(async (opts?: { queued: string }) => {
    const raw = opts ? opts.queued : draft
    const text = raw.trim()
    const command = slashCommand
    const files = sendOnThread ? pendingFiles : []
    const replyTo = sendOnThread ? reply.target : null
    const linkField = sendOnThread ? linkPreviewField() : undefined
    if (sending) return
    if (threadUnreadableRef.current) return
    // S4: files alone are a message.
    if (!composeCanSend({ draft: raw, sending, command }) && files.length === 0) return
    if (sessionChrome?.viewTab === 'chatter') return
    if (sendOnThread) {
      if (!threadAddr.trim()) {
        // The Thread has no address yet (its session is still starting):
        // the draft stays and goes by itself once the address comes, for
        // THREAD_ADDR_WAIT_MS at most. Ask for the address again now.
        setThreadAddrError(null)
        setAddrWaitGaveUp(false)
        queuedTextRef.current = raw
        setQueued(true)
        sessionChrome?.retryOverlayAddr?.()
        return
      }
    } else if (!sessionId) {
      return
    }

    setQueued(false)
    queuedTextRef.current = null
    setSending(true)
    // Optimistic clear of the BOX (PRD 1b). The saved draft stays until the
    // send is safe: in the Thread outbox on disk, or delivered
    // (thread-send-resilience). A refusal brings the words back, even to a
    // remounted box.
    const sentKey = draftKey
    const rawDraft = draft
    // A waiting send: words typed after its Enter stay in the box.
    const left = opts ? composeQueuedLeftover(opts.queued, draft) : ''
    if (sentKey && !left) keepStoredDraftRef.current = { key: sentKey, raw: rawDraft }
    // A refusal can land before the outbox write is on disk: the late
    // "on disk" must not drop the words the refusal brought back.
    let restored = false
    const release = (): void => {
      if (restored) return
      if (keepStoredDraftRef.current?.key === sentKey && keepStoredDraftRef.current.raw === rawDraft) {
        keepStoredDraftRef.current = null
      }
      releaseStoredDraft(sentKey, rawDraft)
    }
    const restore = (): void => {
      restored = true
      if (keepStoredDraftRef.current?.key === sentKey && keepStoredDraftRef.current.raw === rawDraft) {
        keepStoredDraftRef.current = null
      }
      // Words kept after a waiting send's: the refused words go back in
      // front of them.
      setDraft((cur) => (cur.length === 0 ? text : left ? joinComposeWords(text, cur) : cur))
      restoreStoredDraft(sentKey, text)
    }
    setDraft(left)
    setStashNotes([])
    setSlashMenuOpen(false)
    setSlashMenuFromTypeahead(false)

    try {
      if (sendOnThread) {
        // A Reply: the quote and its reference line, then the words. A
        // server with thread-reply-to-v1 writes them from the stored
        // message (`replyTo`, and `replyQuote` for a part).
        const replyPost = replyTo ? threadReplyPost(replyTo, text, scope.serverSupports(THREAD_REPLY_TO_FEATURE)) : null
        const result = await postThreadCompose(
          scope,
          threadAddr,
          replyPost ? replyPost.text : text,
          command,
          // Remote Thread load Fix 3: the words show in the Thread at once
          // as a pending bubble until the server confirms them.
          // thread-send-resilience: the post is in this computer's outbox
          // (on disk) before it goes; the saved draft goes once it is.
          {
            ...(files.length > 0 ? { attachments: files.map((f) => ({ path: f.path })) } : {}),
            ...(linkField ? { linkPreview: linkField } : {}),
            ...(replyPost?.replyTo
              ? { reply: { replyTo: replyPost.replyTo, shown: replyPost.shown, ...(replyPost.replyQuote ? { replyQuote: replyPost.replyQuote } : {}) } }
              : {}),
            pending: true,
            onQueued: (saved) => {
              void saved.then((onDisk) => {
                if (onDisk) release()
              })
            },
          },
        )
        if (!result.ok && result.kept) {
          // It waits in the Thread ("Waiting to send…", then by itself, or
          // "Not sent" with Retry: the same post): the draft does not come
          // back, the reply chip and files went with it.
          release()
          setThreadAddrError(null)
          if (replyTo) reply.clear()
          if (files.length > 0) {
            const sent = new Set(files.map((f) => f.path))
            setThreadFiles((cur) => cur.filter((f) => !sent.has(f.path)))
          }
          if (text) setHistory((prev) => [text, ...prev].slice(0, 50))
          setHistoryIndex(-1)
          historyDraftRef.current = ''
          setSlashCommand(null)
        } else if (!result.ok) {
          // The draft and its file chips stay (a refused file: the whole
          // post was refused), with the daemon's reason.
          restore()
          // Side finding C: say why, instead of a silent bounce.
          setThreadAddrError(result.error)
        } else {
          release()
          setThreadAddrError(null)
          if (result.resp) extras?.onPosted?.(result.resp)
          // The chip goes with the send (a refused send keeps it).
          if (replyTo) reply.clear()
          if (files.length > 0) {
            const sent = new Set(files.map((f) => f.path))
            setThreadFiles((cur) => cur.filter((f) => !sent.has(f.path)))
          }
          if (text) setHistory((prev) => [text, ...prev].slice(0, 50))
          setHistoryIndex(-1)
          historyDraftRef.current = ''
          setSlashCommand(null)
        }
      } else {
        const body: { session_id: string; text: string; command?: string } = {
          session_id: sessionId,
          text,
        }
        if (command) body.command = command
        const resp = await daemonCliPost<MsgResponse>(scope, 'terminal/send-message', body)
        // Failed send → restore the text so it's not lost (the box reappearing
        // IS the feedback) — but never clobber a fresh draft already started.
        // Keep the selected slash-command on failure so retry still sends it.
        if (mapMsgResponseToStatus(resp).kind !== 'delivered') {
          restore()
        } else {
          release()
          if (text) setHistory((prev) => [text, ...prev].slice(0, 50))
          setHistoryIndex(-1)
          historyDraftRef.current = ''
          setSlashCommand(null)
        }
      }
    } catch {
      restore()
    } finally {
      setSending(false)
    }
  }, [draft, sending, sessionId, sendOnThread, threadAddr, slashCommand, sessionChrome?.viewTab, sessionChrome?.retryOverlayAddr, pendingFiles, scope, reply, draftKey, extras, linkPreviewField])

  // A waiting send goes once the Thread has its address, with the words it
  // had at Enter (words typed since stay in the box); emptying the box calls
  // it off.
  const sendRef = useRef(send)
  sendRef.current = send
  const queuedEmpty = draft.trim().length === 0 && slashCommand == null && pendingFiles.length === 0
  useEffect(() => {
    if (!queued) return
    if (queuedEmpty) {
      setQueued(false)
      return
    }
    if (!threadAddr.trim()) return
    const words = queuedTextRef.current
    void sendRef.current(words === null ? undefined : { queued: words })
  }, [queued, queuedEmpty, threadAddr])

  // Never wait forever: no address in THREAD_ADDR_WAIT_MS, the send stops
  // waiting and the bar says why. The draft stays; Try again asks again.
  const waitingForAddr = queued && !threadAddr.trim()
  useEffect(() => {
    if (!waitingForAddr) return
    const t = setTimeout(() => {
      setQueued(false)
      setAddrWaitGaveUp(true)
    }, THREAD_ADDR_WAIT_MS)
    return () => clearTimeout(t)
  }, [waitingForAddr])

  const slashTypeaheadQuery = composeSlashTypeaheadQuery(draft)
  const slashMatches =
    slashMenuFromTypeahead && slashTypeaheadQuery != null
      ? filterComposeSlashMenu(slashTypeaheadQuery)
      : COMPOSE_SLASH_MENU
  const slashMatchKey = slashMatches.map((item) => item.command).join(',')
  // The slash menu opens upward over whatever pane sits above the bar.
  useBrowserOverlay({
    active: slashMenuOpen && slashMenuPos !== null && slashMatches.length > 0,
    ref: slashMenuRef,
    kind: 'menu',
    watch: slashMenuPos,
  })

  const placeSlashMenu = useCallback(() => {
    const measured = slashBtnRef.current?.getBoundingClientRect()
    if (!measured) return
    setSlashMenuPos(composeSlashMenuSpot(measured))
  }, [])

  const closeSlashMenu = useCallback(() => {
    setSlashMenuOpen(false)
    setSlashMenuFromTypeahead(false)
  }, [])

  const selectSlashCommand = useCallback(
    (picked: string, opts?: { toggle?: boolean }) => {
      if (picked === COMPOSE_MODEL_COMMAND) {
        // `/model` opens the model picker; the typed `/mo…` goes.
        if (composeSlashTypeaheadQuery(draft) != null) setDraft(consumeComposeSlashToken(draft))
        closeSlashMenu()
        composeModel.open('')
        return
      }
      const cmd = picked as ComposeSlashCommand
      const nextCmd = opts?.toggle && slashCommand === cmd ? null : cmd
      setSlashCommand(nextCmd)
      if (nextCmd != null && composeSlashMenuOpenFromDraft(draft)) {
        const nextDraft = consumeComposeSlashToken(draft)
        setDraft(nextDraft)
        requestAnimationFrame(() => {
          const ta = textareaRef.current
          if (!ta) return
          ta.focus()
          ta.setSelectionRange(nextDraft.length, nextDraft.length)
          writeComposeCaret(draftKey, nextDraft.length, nextDraft.length, nextDraft)
          autoGrow()
        })
      }
      closeSlashMenu()
    },
    [autoGrow, closeSlashMenu, composeModel, draft, draftKey, slashCommand],
  )

  const handleKeyDown = useCallback(
    (e: React.KeyboardEvent<HTMLTextAreaElement>) => {
      // Cmd+S / Ctrl+S: stash a draft, or open the stash on an empty box.
      // Never the browser's Save dialog.
      if (!e.nativeEvent.isComposing && isStashChord(e, isMacPlatform())) {
        e.preventDefault()
        e.stopPropagation()
        if (draft.trim() || pendingFiles.length > 0) void stashDraft()
        else setStashOpen(true)
        return
      }
      // Menu path first: Enter selects (does not send); arrows move
      // highlight (do not walk compose send-history). 0 matches / menu
      // closed falls through to send then history.
      const menuAction = composeSlashMenuKeyAction({
        menuOpen: slashMenuOpen,
        matchCount: slashMatches.length,
        highlight: slashHighlight,
        key: e.key,
        shiftKey: e.shiftKey,
        isComposing: e.nativeEvent.isComposing,
      })
      if (menuAction) {
        e.preventDefault()
        e.stopPropagation()
        if (menuAction.kind === 'close') {
          closeSlashMenu()
        } else if (menuAction.kind === 'move') {
          setSlashHighlight(menuAction.highlight)
        } else {
          const cmd =
            slashMatches[slashHighlight]?.command ?? slashMatches[0]?.command
          if (cmd) selectSlashCommand(cmd)
        }
        return
      }
      // Esc with a Reply waiting cancels the reply (the next Esc reaches
      // the agent as usual).
      if (
        e.key === 'Escape' &&
        sendOnThread &&
        reply.target &&
        !e.nativeEvent.isComposing &&
        !e.ctrlKey &&
        !e.metaKey &&
        !e.altKey
      ) {
        e.preventDefault()
        e.stopPropagation()
        reply.clear()
        return
      }
      const interrupt = composeInterruptSequence({
        key: e.key,
        ctrlKey: e.ctrlKey,
        metaKey: e.metaKey,
        altKey: e.altKey,
        isComposing: e.nativeEvent.isComposing,
      })
      if (interrupt) {
        e.preventDefault()
        e.stopPropagation()
        onInjectInput?.(interrupt)
        return
      }
      if (
        composeSlashBackspaceClearsCommand({
          draft,
          command: slashCommand,
          key: e.key,
          isComposing: e.nativeEvent.isComposing,
        })
      ) {
        e.preventDefault()
        e.stopPropagation()
        setSlashCommand(null)
        return
      }
      if (shouldSendOnKey({ key: e.key, shiftKey: e.shiftKey, isComposing: e.nativeEvent.isComposing })) {
        e.preventDefault()
        const canSend =
          composeCanSend({ draft, sending, command: slashCommand }) || (pendingFiles.length > 0 && !sending)
        const cr = composeEmptyEnterSequence({
          key: e.key,
          shiftKey: e.shiftKey,
          isComposing: e.nativeEvent.isComposing,
          canSend,
        })
        if (cr) {
          e.stopPropagation()
          onInjectInput?.(cr)
        } else {
          void send()
        }
      } else {
        const histAction = composeHistoryKeyAction({
          key: e.key,
          selectionStart: e.currentTarget.selectionStart,
          selectionEnd: e.currentTarget.selectionEnd,
        })
        if (histAction) {
          const draftForRestore = historyIndex === -1 ? draft : historyDraftRef.current
          if (histAction === 'older' && historyIndex === -1) {
            historyDraftRef.current = draft
          }
          const next = applyComposeHistoryNav({
            action: histAction,
            index: historyIndex,
            draft: draftForRestore,
            items: history,
          })
          if (next.preventDefault) {
            e.preventDefault()
            setHistoryIndex(next.index)
            setDraft(next.text)
          }
        }
      }
      // Stop terminal-level / single-key shortcuts from firing while typing
      // (plain letters, arrows, etc.). Do NOT stop Cmd/Ctrl app chords —
      // useTerminalShortcuts lives on window bubble (Cmd+Shift+T launch
      // agent, Cmd+T tab, Cmd+W, Cmd+N, …) and was dead while this box
      // was focused. Project chat uses the same narrow pattern (Esc only).
      const isAppChord = e.metaKey || e.ctrlKey
      if (!isAppChord) {
        e.stopPropagation()
      }
    },
    [
      closeSlashMenu,
      draft,
      history,
      historyIndex,
      onInjectInput,
      pendingFiles,
      reply,
      selectSlashCommand,
      sendOnThread,
      send,
      sending,
      slashCommand,
      slashHighlight,
      slashMatches,
      slashMenuOpen,
      stashDraft,
    ],
  )

  const toggleSlashMenu = useCallback(() => {
    if (slashMenuOpen) {
      closeSlashMenu()
      return
    }
    placeSlashMenu()
    setSlashMenuFromTypeahead(false)
    setSlashHighlight(composeSlashInitialHighlight(COMPOSE_SLASH_MENU, slashCommand))
    setSlashMenuOpen(true)
  }, [closeSlashMenu, placeSlashMenu, slashCommand, slashMenuOpen])

  useEffect(() => {
    setSlashHighlight(composeSlashInitialHighlight(slashMatches, slashCommand))
    // slashMatchKey stands in for slashMatches identity (filter rebuilds the array).
  }, [slashCommand, slashMatchKey]) // eslint-disable-line react-hooks/exhaustive-deps

  useEffect(() => {
    if (!slashMenuOpen) return
    const onDown = (e: MouseEvent): void => {
      const t = e.target as Node
      if (slashBtnRef.current?.contains(t) || slashMenuRef.current?.contains(t)) return
      closeSlashMenu()
    }
    const onKey = (e: KeyboardEvent): void => {
      if (e.key !== 'Escape') return
      e.preventDefault()
      e.stopPropagation()
      closeSlashMenu()
    }
    document.addEventListener('mousedown', onDown)
    window.addEventListener('keydown', onKey, true)
    return () => {
      document.removeEventListener('mousedown', onDown)
      window.removeEventListener('keydown', onKey, true)
    }
  }, [closeSlashMenu, slashMenuOpen])

  // 1c renderer-hide (after all hooks): not permitted → render nothing.
  if (!permitted) return null

  // One condensed row — just the textarea.
  // min-w-0 on the flex row + field so app zoom (Cmd+=) reflows width
  // instead of pinning content-min-width and growing a horizontal scrollbar.
  const canSend =
    !threadUnreadable &&
    (composeCanSend({
      draft,
      sending,
      command: slashCommand,
    }) ||
      (pendingFiles.length > 0 && !sending))
  // S4: the files waiting to ride the Thread post (a picture for images).
  const fileChips = pendingFiles.map((f) => (
    <ComposeAttachmentChip
      key={f.path}
      name={f.name}
      title={f.path}
      image={isThreadImageFile({ path: f.path })}
      path={f.path}
      onRemove={() => removeThreadFile(f.path)}
    />
  ))
  const hasChips = imagePaths.length > 0 || fileChips.length > 0
  const linkRow = linkPreview.chip || linkPreview.offer || linkPreview.loading ? <ComposeLinkPreviewRow state={linkPreview} /> : null
  const replyChip = !sendOnThread || !reply.target ? null : zenLook ? (
    <ThreadReplyBar target={reply.target} onCancel={reply.clear} />
  ) : (
    <ThreadReplyChip target={reply.target} onCancel={reply.clear} />
  )
  // Must match composeTextareaHeight: 4px pad × 2 + line-height 1.4.
  const firstLineH = Math.round(editorFontSize * 1.4 + 8)
  const btnSize = Math.min(firstLineH, Math.max(16, Math.round(editorFontSize * 1.4)))
  const iconSize = Math.max(10, Math.round(btnSize * 0.55))
  const btnNudge = Math.max(0, (firstLineH - btnSize) / 2)

  const fileInput = (
    <input
      ref={fileInputRef}
      type="file"
      multiple
      className="sr-only"
      aria-hidden="true"
      tabIndex={-1}
      onChange={handleLocalFiles}
    />
  )
  // A send waiting for the Thread's address (composeWaitingLabel).
  const waitingLabel = composeWaitingLabel(sessionChrome?.displayName || agentName)
  const waitingNote = queued ? (
    <p role="status" data-testid="compose-thread-waiting" className="text-[11px] text-[var(--color-text-muted)]">
      {waitingLabel}.
    </p>
  ) : null
  // A send error, or a waiting send that gave up (with Try again).
  const addrErrorText =
    threadAddrError ??
    (addrWaitGaveUp
      ? composeThreadUnreachableText(sessionChrome?.displayName || agentName, sessionChrome?.overlayAddrProblem)
      : null)
  const addrError = addrErrorText ? (
    <div className="flex items-baseline gap-2">
      <p
        role="alert"
        data-testid="compose-thread-addr-error"
        className="min-w-0 flex-1 text-[11px] text-[var(--color-status-error-soft)]"
      >
        {addrErrorText}
      </p>
      {addrWaitGaveUp && !threadAddrError ? (
        <button
          type="button"
          data-testid="compose-thread-addr-retry"
          className="flex-shrink-0 text-[11px] underline text-[var(--color-text-primary)] hover:opacity-80"
          onClick={() => {
            setAddrWaitGaveUp(false)
            sessionChrome?.retryOverlayAddr?.()
            void send()
          }}
        >
          Try again
        </button>
      ) : null}
    </div>
  ) : null
  // A `/model` switch that failed: nothing changed, the daemon said why.
  const modelError = composeModel.error ? (
    <p role="alert" data-testid="compose-model-error" className="text-[11px] text-[var(--color-status-error-soft)]">
      {composeModel.error}
    </p>
  ) : null
  const stashNotesEl =
    stashNotes.length > 0 ? (
      <div
        role="status"
        data-testid="compose-stash-notes"
        className="flex items-start gap-2 text-[11px] text-[var(--color-text-muted)]"
      >
        <ul className="min-w-0 flex-1">
          {stashNotes.map((n) => (
            <li key={n} className="break-words">
              {n}
            </li>
          ))}
        </ul>
        <button
          type="button"
          aria-label="Dismiss"
          title={tip('Dismiss')}
          className="flex-shrink-0 text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)]"
          onClick={() => setStashNotes([])}
        >
          ✕
        </button>
      </div>
    ) : null
  const slashMenu =
    slashMenuOpen && slashMenuPos && slashMatches.length > 0
      ? createPortal(
          <div
            ref={slashMenuRef}
            role="menu"
            data-testid="compose-slash-menu"
            data-look={zenLook ? 'zen' : undefined}
            className={`border border-[var(--color-border)] py-0.5 shadow-lg ${
              zenLook ? 'bg-[var(--color-bg-elevated)] px-1' : 'bg-[var(--color-bg)]'
            }`}
            style={{
              position: 'fixed',
              left: slashMenuPos.left,
              bottom: slashMenuPos.bottom,
              zIndex: 99999,
              // The Thread's box is Zen-shaped; its menu is rounded to match
              // (12px in Glass at the default Corners setting; square in Terminal).
              borderRadius: zenLook ? 'calc(var(--radius-base) * 0.75)' : 0,
              minWidth: 180,
            }}
          >
            {slashMatches.map((item, index) => {
              const selected = slashCommand === item.command
              const highlighted =
                index === Math.min(slashHighlight, slashMatches.length - 1)
              // Accent the committed command, or the keyboard cursor when
              // nothing is committed yet (so Enter/arrows have an obvious
              // first choice). Never paint row 0 as chosen if another
              // command is already selected.
              const accent = selected || (slashCommand == null && highlighted)
              return (
                <button
                  key={item.command}
                  type="button"
                  role="menuitem"
                  aria-checked={selected}
                  aria-selected={highlighted}
                  onClick={() =>
                    selectSlashCommand(item.command, { toggle: !slashMenuFromTypeahead })
                  }
                  className={`flex w-full items-baseline gap-2 px-2 py-1 text-left ${
                    highlighted
                      ? 'bg-[var(--color-bg-hover)]'
                      : 'hover:bg-[var(--color-bg-hover)]'
                  }`}
                  style={{ borderRadius: zenLook ? 'calc(var(--radius-base) * 0.5)' : 0 }}
                >
                  <span
                    className="font-mono text-[11px]"
                    style={{
                      color: accent
                        ? 'var(--color-accent)'
                        : 'var(--color-text-primary)',
                    }}
                  >
                    {item.command}
                  </span>
                  <span className="text-[10px] text-[var(--color-text-muted)]">{item.title}</span>
                </button>
              )
            })}
          </div>,
          document.body,
        )
      : null
  const stashDrawerEl = (look: 'zen' | 'square'): React.JSX.Element => (
    <StashDrawer
      items={stashItems}
      loaded={stashLoaded}
      onPick={(rec) => void pickStash(rec)}
      onRemove={removeStash}
      onClose={() => closeStash()}
      removeAfterUse={stashRemoveAfterUse}
      onRemoveAfterUseChange={(on) => usePromptStashStore.getState().setRemoveAfterUse(on)}
      chord={stashChord}
      look={look}
      closing={stashClosing}
    />
  )
  // The stash button sits left of Send, only while the box is empty (no
  // text, no files): typing hides it, an empty box brings it back (it
  // replaced the dog ear on the box's top edge).
  const composeEmpty = draft.length === 0 && pendingFiles.length === 0
  const textarea = (
    <textarea
      ref={textareaRef}
      value={draft}
      disabled={threadUnreadable}
      data-thread-unreadable={threadUnreadable ? '' : undefined}
      onChange={(e) => {
        const value = e.target.value
        writeComposeCaret(draftKey, e.target.selectionStart, e.target.selectionEnd, value)
        if (historyIndex !== -1) {
          setHistoryIndex(-1)
          historyDraftRef.current = ''
        }
        // `/model ` (and maybe a search): the model picker, pre-filtered.
        const modelQuery = slashOn ? composeModelTyped(value) : null
        if (modelQuery != null) {
          setDraft('')
          closeSlashMenu()
          composeModel.open(modelQuery)
          return
        }
        const spaceCommit = slashOn ? composeSlashSpaceCommit(value) : null
        if (spaceCommit) {
          setSlashCommand(spaceCommit.command)
          setDraft(spaceCommit.remainder)
          closeSlashMenu()
          requestAnimationFrame(() => {
            const ta = textareaRef.current
            if (!ta) return
            ta.focus()
            ta.setSelectionRange(
              spaceCommit.remainder.length,
              spaceCommit.remainder.length,
            )
            writeComposeCaret(
              draftKey,
              spaceCommit.remainder.length,
              spaceCommit.remainder.length,
              spaceCommit.remainder,
            )
            autoGrow()
          })
          return
        }
        setDraft(value)
        noteTyping(value)
        const query = slashOn ? composeSlashTypeaheadQuery(value) : null
        if (query != null) {
          const matches = filterComposeSlashMenu(query)
          if (matches.length > 0) {
            if (!slashMenuOpen || slashMenuFromTypeahead) {
              placeSlashMenu()
              setSlashMenuFromTypeahead(true)
              if (!slashMenuOpen) {
                setSlashHighlight(
                  composeSlashInitialHighlight(matches, slashCommand),
                )
              }
              setSlashMenuOpen(true)
            }
          } else if (slashMenuFromTypeahead) {
            closeSlashMenu()
          }
        } else if (slashMenuFromTypeahead) {
          closeSlashMenu()
        }
      }}
      onSelect={persistCaret}
      onMouseDown={() => {
        pointerFocusRef.current = true
      }}
      onMouseUp={() => {
        pointerFocusRef.current = false
      }}
      onClick={() => {
        pointerFocusRef.current = false
        persistCaret()
      }}
      onKeyUp={persistCaret}
      onBlur={() => {
        pointerFocusRef.current = false
        persistCaret()
      }}
      onFocus={restoreCaret}
      onKeyDown={handleKeyDown}
      onDragOver={handleDragOver}
      onDrop={handleDrop}
      onPaste={handlePaste}
      rows={1}
      spellCheck={false}
      placeholder={messagePlaceholder}
      title={tip(`Enter to send, Shift+Enter for newline. ${stashChord} stashes the draft. Drop files for paths.`)}
      data-zen-compose-input={zenLook ? '' : undefined}
      // The placeholder never wraps (`fitPlaceholder` cuts it to fit, and
      // nowrap holds it to one line while a resize is measured).
      className="block w-full resize-none overflow-x-hidden bg-transparent text-[var(--color-text-primary)] placeholder:text-[var(--color-text-muted)] placeholder:whitespace-nowrap focus:outline-none disabled:cursor-not-allowed disabled:opacity-60"
      style={{
        display: 'block',
        width: '100%',
        minWidth: 0,
        // The Thread's box reads like a text (the Zen Thread widget's
        // font); the terminal's bar keeps the terminal font.
        fontFamily: zenLook
          ? 'inherit'
          : "'MesloLGM Nerd Font', 'MesloLGM Nerd Font Mono', Menlo, Monaco, 'Courier New', monospace",
        fontSize: editorFontSize,
        lineHeight: 1.4,
        boxSizing: 'border-box',
        border: 'none',
        borderRadius: 0,
        padding: '4px 6px',
        maxHeight: COMPOSE_TEXTAREA_MAX_HEIGHT,
        overflowY: 'auto',
        overflowX: 'hidden',
        overflowWrap: 'anywhere',
        wordBreak: 'break-word',
        color: zenLook ? 'var(--zen-text)' : undefined,
        caretColor: zenLook ? 'var(--zen-text)' : 'var(--color-text-primary)',
      }}
    />
  )

  if (zenLook) {
    // The Thread's message box: the Zen Thread widget's (and K2
    // Companion's) round field, "+" and Send, chips above, the activity
    // drawer on its top edge — plus the desktop's "/" commands. Keys are
    // the same handler as the terminal's bar (`handleKeyDown`): Esc,
    // Ctrl+C, Ctrl+B and an empty Enter reach the agent's PTY.
    // "+" and "/": the gap between the two glyphs is
    // the gap between the field's edge and "+". Both are drawn shapes of a
    // known ink width (no font side bearings), each button pads its ink by
    // COMPOSE_TOOL.pad on both sides (the hit area), and the group's margin
    // and gap are solved so both visible gaps are COMPOSE_TOOL.gap.
    const toolLayout = composeToolLayout()
    const tool = { width: 'auto', minWidth: 0, height: COMPOSE_TOOL.height, padding: `0 ${COMPOSE_TOOL.pad}px` }
    return (
      <div
        ref={setBar}
        className="flex min-w-0 w-full flex-shrink-0 flex-col"
        // Under the typing sliver the bar's own bottom gap shrinks: the
        // sliver already keeps the box off the bar's edge.
        style={{ padding: `8px var(--zen-gap, 12px) ${typingRow ? `${COMPOSE_SLIVER_FOOT_PX}px` : 'var(--zen-gap, 12px)'}` }}
        data-compose-bar=""
        data-zen-compose=""
        data-compose-look="zen"
        data-session-id={sessionId}
        data-compose-destination={sendOnThread ? 'thread' : 'pty'}
        data-workspace-path={workspacePath || undefined}
        onDragOver={handleDragOver}
        onDrop={handleDrop}
      >
        {/* The fade behind the bar reaches over it (FOOTER_FADE_TARGETS). */}
        {extras?.above ? <div data-thread-compose-above="" style={{ marginBottom: 6 }}>{extras.above}</div> : null}
        {addrError ? <div style={{ marginBottom: 6 }}>{addrError}</div> : null}
        {modelError ? <div style={{ marginBottom: 6 }}>{modelError}</div> : null}
        {waitingNote ? <div style={{ marginBottom: 6 }}>{waitingNote}</div> : null}
        {stashNotesEl ? <div style={{ marginBottom: 6 }}>{stashNotesEl}</div> : null}
        {fileInput}
        <ThreadComposeBox
          stacked={stacked}
          chips={
            hasChips || replyChip || linkRow ? (
              <>
              {replyChip}
              {/* The link's action or chip leads the chips row (one slot,
                  the chips' height: nothing jumps when it swaps). */}
              {hasChips || linkRow ? (
              <ThreadAttachmentChips testId={hasChips ? 'compose-image-previews' : undefined}>
                {linkRow}
                {fileChips}
                {imagePaths.map((path) => (
                  <ComposeImageThumb
                    key={path}
                    path={path}
                    variant="chip"
                    onRemove={() => setDraft((cur) => removePathFromDraft(cur, path))}
                  />
                ))}
              </ThreadAttachmentChips>
              ) : null}
              </>
            ) : undefined
          }
          drawer={
            // The box's top edge: the activity bar, its full width (or,
            // while it is open, the stash, which slides up in its place as
            // the bar slides away; the two share the one spot).
            <div data-zen-stash-row="" className="flex min-w-0 items-end" style={{ margin: `0 ${THREAD_EAR_INSET_PX}px -1px` }}>
              <div className="grid min-w-0 flex-1 items-end">
                {threadDrawer ? (
                  <div style={{ gridArea: '1 / 1', minWidth: 0 }}>
                    <ZenActivityDrawer turn={threadDrawer.turn} onStop={threadDrawer.onStop} hidden={stashOpen && !stashClosing} margin="0" />
                  </div>
                ) : null}
                {stashOpen ? (
                  <div style={{ gridArea: '1 / 1', minWidth: 0, position: 'relative', zIndex: 1 }}>{stashDrawerEl('zen')}</div>
                ) : null}
              </div>
            </div>
          }
        >
          <div
            data-compose-tools=""
            className="flex flex-shrink-0 items-end"
            style={{ gap: toolLayout.boxGap, marginLeft: toolLayout.marginLeft }}
          >
          <ComposeAttachButton menuOpen={plusMenuOpen} buttonRef={plusBtnRef} onClick={openPlusMenu} testId="compose-plus" style={tool} />
          {slashOn ? (
          <ThreadRoundButton
            label="Slash command"
            title={slashCommand ? `${slashCommand} selected` : 'Slash command'}
            buttonRef={slashBtnRef}
            disabled={sending}
            pressed={slashCommand != null}
            onClick={toggleSlashMenu}
            data={{
              'aria-haspopup': 'menu',
              'aria-expanded': slashMenuOpen,
              'aria-pressed': slashCommand != null,
              'data-testid': 'compose-slash-button',
            }}
            style={tool}
          >
            <ComposeSlashGlyph />
          </ThreadRoundButton>
          ) : null}
          </div>
          {slashMenu}
          {composeModel.picker}
          <div
            className="relative min-w-0 flex-1"
            // Stacked: first, on a line of its own; the same element, so
            // focus and the caret stay put.
            style={{ alignSelf: 'center', ...threadComposeTextSlotStyle(stacked) }}
          >
            {textarea}
          </div>
          <ThreadComposeStackSpacer stacked={stacked} />
          {composeEmpty && composeModel.model ? (
            <ComposeModelButton model={composeModel.model} onOpen={composeModel.openFrom} look="zen" height={COMPOSE_TOOL.height} />
          ) : null}
          {composeEmpty ? (
            <ThreadRoundButton
              label={stashButtonLabel(stashItems.length)}
              title={`Stash: ${stashChord} saves what you're writing; ${stashChord} on an empty box opens this`}
              pressed={stashOpen && !stashClosing}
              onClick={toggleStash}
              data={{
                'data-testid': 'stash-button',
                'data-stash-button': '',
                'aria-haspopup': 'listbox',
                'aria-expanded': stashOpen && !stashClosing,
              }}
              style={tool}
            >
              <StashBookmark count={stashItems.length} />
            </ThreadRoundButton>
          ) : null}
          <ThreadSendButton
            canSend={canSend && !queued}
            waiting={queued}
            onClick={() => void send()}
            label={queued ? waitingLabel : 'Send message'}
            title={queued ? waitingLabel : 'Send'}
            size={COMPOSE_TOOL.height}
          />
        </ThreadComposeBox>
        {typingRow ? <ThreadTypingSliver names={typingNames} look="zen" /> : null}
      </div>
    )
  }

  return (
    <div
      ref={setBar}
      className="flex min-w-0 w-full flex-shrink-0 flex-col gap-1.5 border-t border-[var(--color-border)] bg-[var(--color-bg-stripe)] px-2 py-2"
      data-compose-bar=""
      data-session-id={sessionId}
      data-compose-destination={sendOnThread ? 'thread' : 'pty'}
      data-workspace-path={workspacePath || undefined}
      onDragOver={handleDragOver}
      onDrop={handleDrop}
    >
      {addrError}
      {modelError}
      {waitingNote}
      {stashNotesEl}
      {fileInput}
      {stashOpen ? stashDrawerEl('square') : null}
      {replyChip}
      {linkRow}
      <div
        className="flex min-w-0 w-full flex-col bg-[var(--color-bg)]"
        style={{ border: '1px solid var(--color-border)', borderRadius: 0 }}
      >
      {hasChips && (
        <div className="flex flex-wrap gap-1 px-1 pt-1" data-testid="compose-image-previews">
          {fileChips}
          {imagePaths.map((path) => (
            <ComposeImageThumb
              key={path}
              path={path}
              onRemove={() => setDraft((cur) => removePathFromDraft(cur, path))}
            />
          ))}
        </div>
      )}
      <div className="flex min-w-0 w-full items-end gap-1 px-1">
      <button
        ref={plusBtnRef}
        type="button"
        aria-label="Attach or save"
        title={tip('Attach a file, or save to stash')}
        aria-haspopup="menu"
        aria-expanded={plusMenuOpen}
        data-testid="compose-plus"
        onClick={openPlusMenu}
        className="inline-flex flex-shrink-0 items-center justify-center bg-[var(--color-bg-hover)] text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] hover:bg-[var(--color-border)] transition-colors"
        style={{
          borderRadius: 0,
          width: btnSize,
          height: btnSize,
          marginBottom: btnNudge,
        }}
      >
        <svg width={iconSize} height={iconSize} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
          <line x1="12" y1="5" x2="12" y2="19" />
          <line x1="5" y1="12" x2="19" y2="12" />
        </svg>
      </button>
      <button
          ref={slashBtnRef}
          type="button"
          aria-label="Slash command"
          title={tip(slashCommand ? `${slashCommand} selected` : 'Slash command')}
          aria-haspopup="menu"
          aria-expanded={slashMenuOpen}
          aria-pressed={slashCommand != null}
          data-testid="compose-slash-button"
          disabled={sending}
          onClick={toggleSlashMenu}
          data-accent-picked=""
          className={`inline-flex flex-shrink-0 items-center justify-center transition-colors disabled:opacity-40 disabled:cursor-not-allowed ${
            slashCommand
              ? 'bg-[var(--color-accent)] text-[var(--color-on-accent)] hover:opacity-90'
              : 'bg-[var(--color-bg-hover)] text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] hover:bg-[var(--color-border)]'
          }`}
          style={{
            borderRadius: 0,
            width: btnSize,
            height: btnSize,
            marginBottom: btnNudge,
            fontFamily:
              "'MesloLGM Nerd Font', 'MesloLGM Nerd Font Mono', Menlo, Monaco, 'Courier New', monospace",
            fontSize: Math.max(11, iconSize),
            fontWeight: 600,
            lineHeight: 1,
          }}
        >
          /
        </button>
      {slashMenu}
      {composeModel.picker}
      <div className="relative min-w-0 flex-1">
      {textarea}
      </div>
      {composeEmpty && composeModel.model ? (
        <ComposeModelButton model={composeModel.model} onOpen={composeModel.openFrom} look="square" height={btnSize} marginBottom={btnNudge} />
      ) : null}
      {composeEmpty ? (
        <StashSquareButton
          count={stashItems.length}
          open={stashOpen && !stashClosing}
          onToggle={toggleStash}
          chord={stashChord}
          size={btnSize}
          marginBottom={btnNudge}
        />
      ) : null}
      <button
        type="button"
        aria-label={queued ? waitingLabel : 'Send message'}
        title={tip(queued ? waitingLabel : 'Send')}
        aria-busy={queued || undefined}
        disabled={!canSend || queued}
        onClick={() => void send()}
        className="inline-flex flex-shrink-0 items-center justify-center bg-[var(--color-accent)] text-[var(--color-on-accent)] hover:opacity-90 disabled:opacity-40 disabled:cursor-not-allowed transition-opacity"
        style={{
          borderRadius: 0,
          width: btnSize,
          height: btnSize,
          marginBottom: btnNudge,
        }}
      >
        <svg width={iconSize} height={iconSize} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2.5" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
          <path d="M12 19V5" />
          <polyline points="5 12 12 5 19 12" />
        </svg>
      </button>
      </div>
      </div>
      {typingRow ? <ThreadTypingSliver names={typingNames} look="square" /> : null}
    </div>
  )
}

/** Width (px) the one-row layout takes beside the textarea: the "+"/"/"
 *  group with its margin, the box's two 8px gaps and Send. */
export function composeRowChromeWidth(): number {
  const { marginLeft, boxGap } = composeToolLayout()
  const group = marginLeft + (COMPOSE_TOOL.plusInk + 2 * COMPOSE_TOOL.pad) + boxGap + (COMPOSE_TOOL.slashInk + 2 * COMPOSE_TOOL.pad)
  return group + 8 + 8 + COMPOSE_TOOL.height
}

/** The Thread box's "+" / "/" spacing (px). `gap` is both visible gaps:
 *  the field's outer edge to the "+" ink, and the "+" ink to the "/" ink. */
/** The Thread bar's bottom gap (px) under the typing sliver. */
export const COMPOSE_SLIVER_FOOT_PX = 6

export { COMPOSE_TOOL }

/** The group's left margin and the space between the two buttons that
 *  make both visible gaps `COMPOSE_TOOL.gap`, given the field's border +
 *  padding on its left (`THREAD_COMPOSE_BOX_EDGE`). */
export function composeToolLayout(): { marginLeft: number; boxGap: number } {
  const { gap, pad } = COMPOSE_TOOL
  return { marginLeft: gap - THREAD_COMPOSE_BOX_EDGE - pad, boxGap: gap - 2 * pad }
}


/** "/" as a slanted bar: ink exactly COMPOSE_TOOL.slashInk wide. */
function ComposeSlashGlyph(): React.JSX.Element {
  const w = COMPOSE_TOOL.slashInk
  const h = 14
  return (
    <svg data-compose-glyph="slash" width={w} height={h} viewBox={`0 0 ${w} ${h}`} fill="currentColor" aria-hidden="true" style={{ display: 'block' }}>
      <polygon points={`${w - 2.2},0 ${w},0 2.2,${h} 0,${h}`} />
    </svg>
  )
}

