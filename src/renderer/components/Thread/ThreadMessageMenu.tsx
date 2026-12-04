// prd-thread-message-menu-v1 (Rosson 2026-10-30) — a Thread message's menu.
//
// Right-click (desktop), a long press (touch), or the ⋯ beside
// "author · time" opens it:
//   - Reply: the message waits as a chip above this Thread's message box
//     (a small icon and its first line, lighter; × or Esc cancels). The send
//     quotes it (lib/thread-reply: the format the agent reads).
//   - Reply to selection: when text is selected inside this one message;
//     the reply quotes exactly the selection.
//   - Copy text / Copy selection.
//   - Save to stash (spec-prompt-stash-v1).
// Reply shows only where this window has a message box for the Thread
// (the desktop Thread, a Zen conversation with its box).

import { useCallback, useEffect, useMemo, useRef, type JSX, type RefObject } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { copyToClipboard } from '@/components/common/chat-copy'
import { StashGlyph } from '@/components/PromptStash/PromptStash'
import { stashThreadText } from '@/components/PromptStash/StashFromThread'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { useContextMenuStore, type ContextMenuItemDef } from '@/stores/context-menu'
import { useToastStore } from '@/stores/toast'
import { daemonCliPost } from '@/lib/daemon-cli'
import { daemonErrorText } from '@/lib/daemon-error'
import { httpCodeOf } from '@/lib/daemon-http-error'
import { useFittedLine } from './replyFit'
import {
  threadReplyComposerOpen,
  threadReplyFirstLine,
  threadReplyQuote,
  useThreadReplyStore,
  type ParsedThreadReply,
  type ThreadReplyTarget,
} from '@/lib/thread-reply'
import { useTip } from '@/lib/tip'

/** A press held this long (ms) without moving opens the menu (touch). */
export const THREAD_LONG_PRESS_MS = 500
/** A press that moves farther than this (px) is a scroll, not a long press. */
const LONG_PRESS_SLOP_PX = 10

/** What one message's menu acts on. */
export interface ThreadMessageMenuArgs {
  scope: ServerScope | null
  /** The message's words as drawn (Copy text, Save to stash). */
  text: string
  /** Stash source: the sender's address (or, on your own message, the Thread's). */
  agent: string | null
  agentName: string | null
  /** A reply message's quote, kept as a stash quote. */
  quote?: { text: string; from: string } | null
  /** The reply this message would start (null: no Reply). */
  reply: { key: string; target: ThreadReplyTarget } | null
  /** Delete message (thread-message-delete-v1): on your own post, where the
   *  Thread's server has the feature. Null: no such row. */
  del?: ThreadMessageDelete | null
}

/** What Delete message removes: this post on this Thread's server. */
export interface ThreadMessageDelete {
  scope: ServerScope
  addr: string
  id: string
}

/** The confirm (Rosson 2026-11-11: a sensitive message, said plainly). */
export const DELETE_MESSAGE_CONFIRM = {
  title: 'Delete this message?',
  message: "It's removed from this Thread and from the agent's server. The agent is told you deleted it; it can't be undone.",
  confirmLabel: 'Delete',
  destructive: true,
} as const

/** Confirm, then delete. The bubble turns into the "Message deleted" line
 *  when the daemon's frame (or the answer) comes back. */
/** The Thread's box for its menu, at the Thread's own side inset
 *  (--zen-gap, the list's padding). */
export function threadMenuBounds(el: HTMLElement): { left: number; top: number; right: number; bottom: number; inset: number } {
  const r = el.getBoundingClientRect()
  const gap = parseFloat(getComputedStyle(el).getPropertyValue('--zen-gap'))
  return { left: r.left, top: r.top, right: r.right, bottom: r.bottom, inset: Number.isFinite(gap) ? gap : 12 }
}

/** A delete the server refused because the message is history
 *  (`409 imported_read_only`). */
export const IMPORTED_READ_ONLY_TEXT = 'This message is from before the update and can’t be deleted.'

export async function deleteThreadMessage(del: ThreadMessageDelete): Promise<boolean> {
  if (!(await useConfirmDialogStore.getState().confirm(DELETE_MESSAGE_CONFIRM))) return false
  try {
    await daemonCliPost(del.scope, 'thread/message/delete', { addr: del.addr, id: del.id })
    return true
  } catch (err) {
    const text =
      httpCodeOf(err) === 'imported_read_only'
        ? IMPORTED_READ_ONLY_TEXT
        : `Couldn't delete the message: ${daemonErrorText(err) || String(err)}`
    useToastStore.getState().addToast(text, 'error')
    return false
  }
}

/** The text selected inside `el` alone, else null (nothing selected, or a
 *  selection that runs outside this one message). */
export function selectionWithin(el: HTMLElement | null): string | null {
  const sel = typeof window !== 'undefined' ? window.getSelection?.() : null
  if (!el || !sel || sel.rangeCount === 0 || sel.isCollapsed) return null
  const text = sel.toString()
  if (!text.trim()) return null
  for (let i = 0; i < sel.rangeCount; i++) {
    if (!el.contains(sel.getRangeAt(i).commonAncestorContainer)) return null
  }
  return text
}

/** Is anything selected on the page? */
function anySelection(): boolean {
  const sel = typeof window !== 'undefined' ? window.getSelection?.() : null
  return !!sel && !sel.isCollapsed && sel.toString().length > 0
}

/** The menu's rows. `selection`: the text selected inside this message. */
export function threadMessageMenuItems(args: ThreadMessageMenuArgs, selection: string | null): ContextMenuItemDef[] {
  const reply = args.reply && threadReplyComposerOpen(args.reply.key)
  const items: ContextMenuItemDef[] = []
  if (reply && selection) items.push({ id: 'reply-selection', label: 'Reply to selection', icon: <ReplyGlyph size={12} /> })
  if (reply) items.push({ id: 'reply', label: 'Reply', icon: <ReplyGlyph size={12} /> })
  items.push({ id: 'copy', label: selection ? 'Copy selection' : 'Copy text', icon: <CopyGlyph size={12} />, enabled: (selection ?? args.text).length > 0 })
  items.push({ id: 'sep', label: '', type: 'separator' })
  items.push({
    id: 'stash',
    label: 'Save to stash',
    icon: <StashGlyph size={12} />,
    enabled: args.text.trim().length > 0 || !!args.quote,
  })
  if (args.del) {
    items.push({ id: 'sep-delete', label: '', type: 'separator' })
    items.push({ id: 'delete', label: 'Delete message', icon: <DeleteGlyph size={12} /> })
  }
  return items
}

/** A message's menu at (x, y), and what its pick does. */
export async function openThreadMessageMenu(
  x: number,
  y: number,
  args: ThreadMessageMenuArgs,
  selection: string | null = null,
  /** The Thread's own box: the menu keeps inside it, at its inset. */
  within?: HTMLElement | null,
): Promise<void> {
  const picked = await useContextMenuStore.getState().show(x, y, threadMessageMenuItems(args, selection), within ? { bounds: threadMenuBounds(within) } : undefined)
  if (picked === 'reply' && args.reply) {
    useThreadReplyStore.getState().set(args.reply.key, args.reply.target)
  } else if (picked === 'reply-selection' && args.reply && selection) {
    useThreadReplyStore.getState().set(args.reply.key, { ...args.reply.target, text: selection, part: true, whole: args.reply.target.text })
  } else if (picked === 'copy') {
    try {
      await copyToClipboard(selection ?? args.text)
    } catch (err) {
      useToastStore.getState().addToast(`Couldn't copy: ${err instanceof Error ? err.message : String(err)}`, 'error')
    }
  } else if (picked === 'delete' && args.del) {
    await deleteThreadMessage(args.del)
  } else if (picked === 'stash') {
    await stashThreadText({
      scope: args.scope,
      text: args.text,
      agent: args.agent,
      agentName: args.agentName,
      ...(args.quote ? { quotes: [args.quote] } : {}),
    })
  }
}

/**
 * The bubble's gestures for its menu: right-click (a selection inside this
 * message gets "Reply to selection"; one that runs outside it keeps the
 * webview's own menu), and a long press on touch. The selection is read when
 * the press starts, before a right-click or a long press can select a word.
 * `open` null: no menu (the handlers do nothing).
 */
export function useThreadMessageGestures(
  ref: RefObject<HTMLElement | null>,
  open: ((x: number, y: number, selection: string | null) => void) | null,
): {
  onPointerDown: (e: React.PointerEvent) => void
  onPointerMove: (e: React.PointerEvent) => void
  onPointerUp: () => void
  onPointerCancel: () => void
  onContextMenu: (e: React.MouseEvent) => void
} {
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null)
  const start = useRef<{ x: number; y: number } | null>(null)
  /** The selection when the last press began: [time, text inside, any at all]. */
  const pressSel = useRef<{ at: number; inside: string | null; any: boolean } | null>(null)
  /** When a long press last opened the menu (a touch browser's own
   *  contextmenu right after is swallowed). */
  const firedAt = useRef(0)
  const cancel = useCallback(() => {
    if (timer.current !== null) clearTimeout(timer.current)
    timer.current = null
    start.current = null
  }, [])
  useEffect(() => cancel, [cancel])
  const recentSelection = (): { inside: string | null; any: boolean } => {
    const p = pressSel.current
    if (p && Date.now() - p.at < 2000) return p
    return { inside: selectionWithin(ref.current), any: anySelection() }
  }
  return {
    onPointerDown: (e) => {
      if (!open) return
      pressSel.current = { at: Date.now(), inside: selectionWithin(ref.current), any: anySelection() }
      if (e.pointerType !== 'touch') return
      cancel()
      const x = e.clientX
      const y = e.clientY
      start.current = { x, y }
      timer.current = setTimeout(() => {
        timer.current = null
        start.current = null
        firedAt.current = Date.now()
        const sel = pressSel.current
        open(x, y, sel?.inside ?? null)
      }, THREAD_LONG_PRESS_MS)
    },
    onPointerMove: (e) => {
      const s = start.current
      if (!s) return
      if (Math.hypot(e.clientX - s.x, e.clientY - s.y) > LONG_PRESS_SLOP_PX) cancel()
    },
    onPointerUp: cancel,
    onPointerCancel: cancel,
    onContextMenu: (e) => {
      if (!open) return
      if (Date.now() - firedAt.current < 1000) {
        e.preventDefault()
        return
      }
      const sel = recentSelection()
      pressSel.current = null
      // A selection across messages keeps the webview's own Copy menu.
      if (sel.any && !sel.inside) return
      e.preventDefault()
      open(e.clientX, e.clientY, sel.inside)
    },
  }
}

/** The ⋯ beside a message's "author · time": opens its menu. An SVG (no
 *  text), so the meta line reads the same everywhere. */
export function ThreadMessageMoreButton({ onOpen }: { onOpen: (x: number, y: number) => void }): JSX.Element {
  const tip = useTip()
  return (
    <button
      type="button"
      data-zen-message-more=""
      aria-label="Message menu"
      title={tip('More')}
      onClick={(e) => {
        const r = e.currentTarget.getBoundingClientRect()
        onOpen(r.left, r.bottom)
      }}
      className="cursor-pointer"
      style={{ background: 'none', border: 'none', padding: '0 4px', marginLeft: 4, color: 'inherit', verticalAlign: 'middle' }}
    >
      <svg width="12" height="12" viewBox="0 0 24 24" fill="currentColor" aria-hidden style={{ display: 'inline-block' }}>
        <circle cx="5" cy="12" r="2" />
        <circle cx="12" cy="12" r="2" />
        <circle cx="19" cy="12" r="2" />
      </svg>
    </button>
  )
}

/** The reply arrow. */
export function ReplyGlyph({ size = 12 }: { size?: number }): JSX.Element {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <polyline points="9 14 4 9 9 4" />
      <path d="M20 20v-7a4 4 0 0 0-4-4H4" />
    </svg>
  )
}

/** Copy text's mark: two sheets. */
export function CopyGlyph({ size = 12 }: { size?: number }): JSX.Element {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <rect x="9" y="9" width="12" height="12" rx="2" />
      <path d="M5 15V5a2 2 0 0 1 2-2h10" />
    </svg>
  )
}

/** Delete message's mark: a bin. */
export function DeleteGlyph({ size = 12 }: { size?: number }): JSX.Element {
  return (
    <svg width={size} height={size} viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true" style={{ flexShrink: 0 }}>
      <path d="M4 7h16" />
      <path d="M9 7V4h6v3" />
      <path d="M6 7l1 13h10l1-13" />
    </svg>
  )
}

const MUTED = 'var(--zen-text-muted, var(--color-text-muted))'

/** A message box's reply, if any, for `key` (null: this box takes none).
 *  The box counts as open for `key` while mounted, so Reply shows. */
export function useThreadReply(key: string | null): { target: (ThreadReplyTarget & { nonce: number }) | null; clear: () => void } {
  useEffect(() => (key ? useThreadReplyStore.getState().register(key) : undefined), [key])
  const target = useThreadReplyStore((s) => (key ? (s.replies[key] ?? null) : null))
  const clear = useCallback(() => {
    if (key) useThreadReplyStore.getState().clear(key)
  }, [key])
  return useMemo(() => ({ target, clear }), [target, clear])
}

/** Above the message box: what the next send replies to, with its ×.
 *  `named`: the bar leads with "Replying to <who>:" (Home chat's reply bar). */
export function ThreadReplyChip({
  target,
  onCancel,
  named = false,
}: {
  target: ThreadReplyTarget
  onCancel: () => void
  named?: boolean
}): JSX.Element {
  const tip = useTip()
  const line = threadReplyFirstLine(threadReplyQuote(target))
  const what = target.part ? 'Replying to part of' : 'Replying to'
  return (
    <div
      data-testid="thread-reply-chip"
      data-zen-reply-chip=""
      data-reply-part={target.part ? '' : undefined}
      role="note"
      aria-label={`${what} ${target.from}: ${line}`}
      title={tip(`${what} ${target.from}. Esc cancels.`)}
      className="flex min-w-0 items-center gap-1.5"
      style={{
        marginBottom: 6,
        padding: '3px 4px 3px 10px',
        borderLeft: '2px solid var(--zen-accent, var(--color-accent))',
        fontSize: '0.8em',
        color: MUTED,
      }}
    >
      <ReplyGlyph size={12} />
      <span className="min-w-0 flex-1 truncate" data-reply-chip-text="" style={{ opacity: 0.85 }}>
        {named ? (
          <>
            <span data-reply-chip-who="">{`${what} ${target.from}: `}</span>
            {line}
          </>
        ) : (
          line
        )}
      </span>
      <button
        type="button"
        aria-label="Cancel the reply"
        data-testid="thread-reply-cancel"
        data-zen-soft-button=""
        onClick={(e) => {
          e.stopPropagation()
          onCancel()
        }}
        className="flex flex-shrink-0 cursor-pointer items-center justify-center"
        style={{ width: 18, height: 18, borderRadius: 999, background: 'none', border: 'none', color: MUTED }}
      >
        ×
      </button>
    </div>
  )
}

/** On a sent reply, inside its bubble: the quoted message's first line.
 *  `onJump`: the strip is a button that goes to the original (Home chat).
 *  The words are the bubble's own text colour at full strength (on your own
 *  bubble a fade fell under 4.5:1 on the accent fill); the strip is set
 *  apart by its line, its glyph and its smaller size. The line is cut in
 *  whole words, then "…", once the bubble is as wide as it goes. */
export function ThreadReplyQuote({ reply, onJump }: { reply: ParsedThreadReply; onJump?: () => void }): JSX.Element {
  const tip = useTip()
  const line = threadReplyFirstLine(reply.quote)
  const fitted = useFittedLine(line)
  return (
    <div
      data-thread-reply-quote=""
      title={tip(onJump ? `${reply.quote}\n\nShow the original` : reply.quote)}
      role={onJump ? 'button' : undefined}
      tabIndex={onJump ? 0 : undefined}
      data-reply-jump={onJump ? '' : undefined}
      onClick={
        onJump
          ? (e) => {
              e.stopPropagation()
              onJump()
            }
          : undefined
      }
      onKeyDown={
        onJump
          ? (e) => {
              if (e.key === 'Enter' || e.key === ' ') {
                e.preventDefault()
                onJump()
              }
            }
          : undefined
      }
      className={onJump ? 'flex min-w-0 cursor-pointer items-center gap-1.5' : 'flex min-w-0 items-center gap-1.5'}
      style={{
        marginBottom: 4,
        paddingLeft: 8,
        borderLeft: '2px solid currentColor',
        fontSize: '0.82em',
        whiteSpace: 'nowrap',
      }}
    >
      <ReplyGlyph size={11} />
      <span data-reply-quote-who="" className="max-w-[55%] flex-shrink-0 truncate">
        {reply.part ? `${reply.from} (part): ` : `${reply.from}: `}
      </span>
      {/* The slot's natural width is the whole line (a hidden, zero-height
          ::before holds it), never the cut text. The bubble sizes to its
          content, so a short reply grows the bubble, up to its max width,
          before the line is cut, instead of each cut narrowing the bubble
          down to "Name: …". */}
      <span
        data-reply-quote-text=""
        data-reply-quote-line={line}
        ref={fitted.ref}
        className="min-w-0 flex-1 overflow-hidden before:invisible before:block before:h-0 before:overflow-hidden before:content-[attr(data-reply-quote-line)]"
      >
        {fitted.text}
      </span>
    </div>
  )
}
