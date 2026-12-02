// @vitest-environment jsdom
// Composer Phase 1b — unit tests for the two load-bearing pure helpers:
//   1. Enter-vs-Shift+Enter send keybinding (`shouldSendOnKey`).
//   2. MsgResponse → status-lane mapping (`mapMsgResponseToStatus`).
// Both must fail loud — no silent fallthrough that renders a failure as
// "delivered".

import { describe, it, expect, beforeEach } from 'vitest'
import {
  type MsgResponse,
  applyComposeHistoryNav,
  composeThreadUnreachableText,
  applyComposeTextareaAutosize,
  composeHistoryKeyAction,
  composeEmptyEnterSequence,
  composeInterruptSequence,
  composerPermitted,
  mapMsgResponseToStatus,
  shouldSendOnKey,
  shouldShowTerminalComposeBar,
  composeTextareaHeight,
  composeTextareaOverflowY,
  composeMessagePlaceholder,
  fitComposePlaceholder,
  composeAgentNameFromProjects,
  extractImagePathsFromDraft,
  removePathFromDraft,
  COMPOSE_SLASH_COMMANDS,
  normalizeComposeSlashCommand,
  composeCanSend,
  composeSlashTypeaheadQuery,
  filterComposeSlashCommands,
  composeSlashMenuOpenFromDraft,
  consumeComposeSlashToken,
  composeSlashExactCommand,
  composeSlashSpaceCommit,
  composeSlashBackspaceClearsCommand,
  composeSlashInitialHighlight,
  composeSlashMenuKeyAction,
} from './terminalCompose'

// ── Enter = send, Shift+Enter = newline ──────────────────────────────

describe('shouldSendOnKey', () => {
  it('plain Enter sends', () => {
    expect(shouldSendOnKey({ key: 'Enter', shiftKey: false, isComposing: false })).toBe(true)
  })

  it('Shift+Enter does NOT send (newline)', () => {
    expect(shouldSendOnKey({ key: 'Enter', shiftKey: true, isComposing: false })).toBe(false)
  })

  it('Enter mid-IME-composition does NOT send', () => {
    expect(shouldSendOnKey({ key: 'Enter', shiftKey: false, isComposing: true })).toBe(false)
  })

  it('a non-Enter key never sends', () => {
    expect(shouldSendOnKey({ key: 'a', shiftKey: false, isComposing: false })).toBe(false)
    expect(shouldSendOnKey({ key: 'Tab', shiftKey: false, isComposing: false })).toBe(false)
  })
})

// ── Esc / Ctrl+C from compose cancel the turn (PTY bytes) ───────────

describe('composeInterruptSequence', () => {
  const idle = { ctrlKey: false, metaKey: false, altKey: false, isComposing: false }

  it('Escape injects ESC', () => {
    expect(composeInterruptSequence({ ...idle, key: 'Escape' })).toBe('\x1b')
  })

  it('Ctrl+C injects ETX', () => {
    expect(composeInterruptSequence({ ...idle, key: 'c', ctrlKey: true })).toBe('\x03')
    expect(composeInterruptSequence({ ...idle, key: 'C', ctrlKey: true })).toBe('\x03')
  })

  it('Ctrl+B injects STX', () => {
    expect(composeInterruptSequence({ ...idle, key: 'b', ctrlKey: true })).toBe('\x02')
    expect(composeInterruptSequence({ ...idle, key: 'B', ctrlKey: true })).toBe('\x02')
  })

  it('Cmd+B is not STX', () => {
    expect(composeInterruptSequence({ ...idle, key: 'b', metaKey: true })).toBeNull()
    expect(
      composeInterruptSequence({ ...idle, key: 'b', ctrlKey: true, metaKey: true }),
    ).toBeNull()
  })

  it('Cmd+C is copy — not interrupt', () => {
    expect(composeInterruptSequence({ ...idle, key: 'c', metaKey: true })).toBeNull()
    expect(
      composeInterruptSequence({ ...idle, key: 'c', ctrlKey: true, metaKey: true }),
    ).toBeNull()
  })

  it('does not fire mid-IME composition', () => {
    expect(composeInterruptSequence({ ...idle, key: 'Escape', isComposing: true })).toBeNull()
    expect(
      composeInterruptSequence({ ...idle, key: 'c', ctrlKey: true, isComposing: true }),
    ).toBeNull()
    expect(
      composeInterruptSequence({ ...idle, key: 'b', ctrlKey: true, isComposing: true }),
    ).toBeNull()
  })

  it('plain letters and Enter are not interrupts', () => {
    expect(composeInterruptSequence({ ...idle, key: 'a' })).toBeNull()
    expect(composeInterruptSequence({ ...idle, key: 'Enter' })).toBeNull()
  })
})

describe('composeEmptyEnterSequence', () => {
  const enter = { key: 'Enter', shiftKey: false, isComposing: false }

  it('empty Enter injects CR', () => {
    expect(composeEmptyEnterSequence({ ...enter, canSend: false })).toBe('\r')
  })

  it('does not steal a real send', () => {
    expect(composeEmptyEnterSequence({ ...enter, canSend: true })).toBeNull()
  })

  it('Shift+Enter and IME are not CR', () => {
    expect(composeEmptyEnterSequence({ ...enter, shiftKey: true, canSend: false })).toBeNull()
    expect(composeEmptyEnterSequence({ ...enter, isComposing: true, canSend: false })).toBeNull()
  })
})

// ── MsgResponse → status lane ────────────────────────────────────────

function resp(over: Partial<MsgResponse>): MsgResponse {
  return {
    success: false,
    target_session_id: null,
    attempts: 1,
    reason: null,
    hint: null,
    ...over,
  }
}

describe('mapMsgResponseToStatus', () => {
  it('success → delivered', () => {
    const s = mapMsgResponseToStatus(resp({ success: true, target_session_id: 'abc-123' }))
    expect(s.kind).toBe('delivered')
  })

  it('pty_died → pty_died (carries hint)', () => {
    const s = mapMsgResponseToStatus(resp({ reason: 'pty_died', hint: 'crashed' }))
    expect(s).toEqual({ kind: 'pty_died', hint: 'crashed' })
  })

  it('pty_stalled → pty_stalled (carries hint)', () => {
    const s = mapMsgResponseToStatus(resp({ reason: 'pty_stalled', hint: 'retry shortly' }))
    expect(s).toEqual({ kind: 'pty_stalled', hint: 'retry shortly' })
  })

  it('worker_join (dispatcher panic) → busy', () => {
    const s = mapMsgResponseToStatus(resp({ reason: 'worker_join', hint: 'join error' }))
    expect(s).toEqual({ kind: 'busy', reason: 'worker_join', hint: 'join error' })
  })

  it('an UNKNOWN failure reason collapses to busy — never silently delivered', () => {
    const s = mapMsgResponseToStatus(resp({ success: false, reason: 'some_future_code' }))
    expect(s.kind).toBe('busy')
    expect(s.kind).not.toBe('delivered')
  })

  it('a failure with a null reason still maps to busy (never delivered)', () => {
    const s = mapMsgResponseToStatus(resp({ success: false, reason: null }))
    expect(s.kind).toBe('busy')
  })
})

// ── Composer 1c (D4) — renderer-hide predicate ───────────────────────
// Rosson 2026-10-16: people who log in can always message agents, so the
// composer shows for the owner and every login; the per-agent "Let agents on
// other servers message this agent" switch is not an input. Only a view-only
// room hides it.

describe('composerPermitted', () => {
  it('shows for any room that can send (owner or a Member/Admin login)', () => {
    expect(composerPermitted({ readOnly: false })).toBe(true)
  })

  it('hides only in a view-only room', () => {
    expect(composerPermitted({ readOnly: true })).toBe(false)
  })

  it('takes no switch input: the federation switch never hides the composer', () => {
    expect(composerPermitted.length).toBe(1)
    // A caller that still passes the old switch fields gets the same answer.
    const legacy = { readOnly: false, allowRemoteInstruct: false, perWorkspaceAllow: false }
    expect(composerPermitted(legacy)).toBe(true)
  })
})

import {
  clampComposeCaret,
  clearComposeCaret,
  composeCaretStorageKey,
  composeCaretTextHash,
  legacyComposeCaretStorageKey,
  readComposeCaret,
  writeComposeCaret,
} from './terminalCompose'
import { insertIntoDraft } from './TerminalComposeBar'

describe('compose caret persistence', () => {
  const key = 'local|k2:composer:draft:agent:caret-test:thread'

  beforeEach(() => {
    clearComposeCaret(key)
  })

  it('defaults to the end of the draft when nothing is stored', () => {
    expect(readComposeCaret(key, 'abcdefgh')).toEqual({ start: 8, end: 8 })
  })

  it('is kept beside the draft, not under the old shared per-agent key', () => {
    expect(composeCaretStorageKey(key)).toBe(`${key}:caret`)
    expect(legacyComposeCaretStorageKey('agent:caret-test')).toBe('k2:composer:caret:agent:caret-test')
  })

  it('round-trips a mid-draft caret for the same words', () => {
    writeComposeCaret(key, 3, 5, 'abcdefghij')
    expect(readComposeCaret(key, 'abcdefghij')).toEqual({ start: 3, end: 5 })
  })

  it('a caret saved for other words is never put back (the end instead)', () => {
    writeComposeCaret(key, 0, 0, 'abcdefghij')
    // Shorter, longer, and the same length with other words.
    expect(readComposeCaret(key, 'abcd')).toEqual({ start: 4, end: 4 })
    expect(readComposeCaret(key, 'abcdefghijk')).toEqual({ start: 11, end: 11 })
    expect(readComposeCaret(key, 'zyxwvutsrq')).toEqual({ start: 10, end: 10 })
  })

  it('an old record without its words is ignored', () => {
    localStorage.setItem(composeCaretStorageKey(key), JSON.stringify({ start: 0, end: 0 }))
    expect(readComposeCaret(key, 'hello')).toEqual({ start: 5, end: 5 })
  })

  it('an empty box saves no caret, and clears one', () => {
    writeComposeCaret(key, 2, 2, 'hello')
    expect(localStorage.getItem(composeCaretStorageKey(key))).not.toBeNull()
    writeComposeCaret(key, 0, 0, '')
    expect(localStorage.getItem(composeCaretStorageKey(key))).toBeNull()
  })

  it('the hash tells apart words of the same length', () => {
    expect(composeCaretTextHash('abc')).not.toBe(composeCaretTextHash('abd'))
    expect(composeCaretTextHash('abc')).toBe(composeCaretTextHash('abc'))
  })

  it('clamps negative / NaN offsets', () => {
    expect(clampComposeCaret(-2, 5)).toBe(0)
    expect(clampComposeCaret(99, 5)).toBe(5)
    expect(clampComposeCaret(Number.NaN, 5)).toBe(5)
  })
})

describe('extractImagePathsFromDraft / removePathFromDraft', () => {
  it('finds quoted and bare image paths, skips pdf/txt', () => {
    expect(
      extractImagePathsFromDraft("see '/tmp/Screen Shot.png' and /opt/a.jpg notes.txt /x.pdf"),
    ).toEqual(['/tmp/Screen Shot.png', '/opt/a.jpg'])
  })

  it('removes a quoted path from the draft', () => {
    expect(removePathFromDraft("look at '/tmp/a.png' please", '/tmp/a.png')).toBe(
      'look at please',
    )
  })
})

describe('COMPOSE_SLASH_COMMANDS / normalizeComposeSlashCommand', () => {
  it('lists only /compact and /goal', () => {
    expect(COMPOSE_SLASH_COMMANDS.map((c) => c.command)).toEqual(['/compact', '/goal'])
  })

  it('normalizes optional slash and case to canonical forms', () => {
    expect(normalizeComposeSlashCommand('/compact')).toBe('/compact')
    expect(normalizeComposeSlashCommand('COMPACT')).toBe('/compact')
    expect(normalizeComposeSlashCommand('  /Compact  ')).toBe('/compact')
    expect(normalizeComposeSlashCommand('/GOAL')).toBe('/goal')
    expect(normalizeComposeSlashCommand('goal')).toBe('/goal')
  })

  it('empty / whitespace is no command', () => {
    expect(normalizeComposeSlashCommand('')).toBeNull()
    expect(normalizeComposeSlashCommand('   ')).toBeNull()
    expect(normalizeComposeSlashCommand(null)).toBeNull()
    expect(normalizeComposeSlashCommand(undefined)).toBeNull()
  })

  it('unknown commands are rejected (not normalized)', () => {
    expect(normalizeComposeSlashCommand('/exit')).toBeNull()
    expect(normalizeComposeSlashCommand('/loop')).toBeNull()
    expect(normalizeComposeSlashCommand('/compact now')).toBeNull()
    expect(normalizeComposeSlashCommand('garbage')).toBeNull()
  })
})

describe('composeSlashTypeaheadQuery', () => {
  it('opens only on a leading first-token slash', () => {
    expect(composeSlashTypeaheadQuery('/')).toBe('/')
    expect(composeSlashTypeaheadQuery('/comp')).toBe('/comp')
    expect(composeSlashTypeaheadQuery('/compact')).toBe('/compact')
    expect(composeSlashTypeaheadQuery('/c')).toBe('/c')
  })

  it('does not open mid-sentence, with a leading space, or after whitespace', () => {
    expect(composeSlashTypeaheadQuery('hello')).toBeNull()
    expect(composeSlashTypeaheadQuery(' /c')).toBeNull()
    expect(composeSlashTypeaheadQuery('/c more')).toBeNull()
    expect(composeSlashTypeaheadQuery('see /compact')).toBeNull()
    expect(composeSlashTypeaheadQuery('/compact please')).toBeNull()
    expect(composeSlashTypeaheadQuery('')).toBeNull()
  })
})

describe('filterComposeSlashCommands', () => {
  it('shows both commands for empty / lone slash', () => {
    expect(filterComposeSlashCommands('/').map((c) => c.command)).toEqual([
      '/compact',
      '/goal',
    ])
    expect(filterComposeSlashCommands('').map((c) => c.command)).toEqual([
      '/compact',
      '/goal',
    ])
  })

  it('filters by case-insensitive prefix, with or without repeating the slash', () => {
    expect(filterComposeSlashCommands('/c').map((c) => c.command)).toEqual(['/compact'])
    expect(filterComposeSlashCommands('/C').map((c) => c.command)).toEqual(['/compact'])
    expect(filterComposeSlashCommands('/g').map((c) => c.command)).toEqual(['/goal'])
    expect(filterComposeSlashCommands('comp').map((c) => c.command)).toEqual(['/compact'])
    expect(filterComposeSlashCommands('/comp').map((c) => c.command)).toEqual(['/compact'])
  })

  it('unknown prefixes including /exit yield no matches', () => {
    expect(filterComposeSlashCommands('/x')).toEqual([])
    expect(filterComposeSlashCommands('/exit')).toEqual([])
    expect(filterComposeSlashCommands('/e')).toEqual([])
  })
})

describe('composeSlashMenuOpenFromDraft', () => {
  it('is open for / and matching prefixes, closed for /x and non-queries', () => {
    expect(composeSlashMenuOpenFromDraft('/')).toBe(true)
    expect(composeSlashMenuOpenFromDraft('/c')).toBe(true)
    expect(composeSlashMenuOpenFromDraft('/x')).toBe(false)
    expect(composeSlashMenuOpenFromDraft('/exit')).toBe(false)
    expect(composeSlashMenuOpenFromDraft('see /compact')).toBe(false)
    expect(composeSlashTypeaheadQuery('/tmp/foo')).toBe('/tmp/foo')
    expect(composeSlashMenuOpenFromDraft('/tmp/foo')).toBe(false)
  })
})

describe('consumeComposeSlashToken', () => {
  it('consumes the first /token and trims leftover leading space', () => {
    expect(consumeComposeSlashToken('/c')).toBe('')
    expect(consumeComposeSlashToken('/compact')).toBe('')
    expect(consumeComposeSlashToken('/compact please')).toBe('please')
    expect(consumeComposeSlashToken('/compact  please')).toBe('please')
    expect(consumeComposeSlashToken('/goal hello')).toBe('hello')
  })

  it('leaves a non-slash draft untouched', () => {
    expect(consumeComposeSlashToken('hello')).toBe('hello')
    expect(consumeComposeSlashToken('')).toBe('')
    expect(consumeComposeSlashToken('see /compact')).toBe('see /compact')
  })
})

describe('composeSlashExactCommand / space-commit', () => {
  it('returns the canonical command only for an exact unique token', () => {
    expect(composeSlashExactCommand('/compact')).toBe('/compact')
    expect(composeSlashExactCommand('/goal')).toBe('/goal')
    expect(composeSlashExactCommand('/COMPACT')).toBe('/compact')
    expect(composeSlashExactCommand('/compact please')).toBe('/compact')
    expect(composeSlashExactCommand('/c')).toBeNull()
    expect(composeSlashExactCommand('/')).toBeNull()
    expect(composeSlashExactCommand('/exit')).toBeNull()
  })

  it('space-commits exact /compact or /goal and leaves the remainder', () => {
    expect(composeSlashSpaceCommit('/compact ')).toEqual({
      command: '/compact',
      remainder: '',
    })
    expect(composeSlashSpaceCommit('/compact please')).toEqual({
      command: '/compact',
      remainder: 'please',
    })
    expect(composeSlashSpaceCommit('/goal hello')).toEqual({
      command: '/goal',
      remainder: 'hello',
    })
  })

  it('does not space-commit a non-exact prefix; caller leaves /c in the draft', () => {
    expect(composeSlashSpaceCommit('/c ')).toBeNull()
    expect(composeSlashSpaceCommit('/exit ')).toBeNull()
    expect(composeSlashSpaceCommit('/compact')).toBeNull()
  })
})

describe('composeSlashInitialHighlight', () => {
  const matches = [{ command: '/compact' }, { command: '/goal' }]

  it('starts on the already-selected command, not always the first row', () => {
    expect(composeSlashInitialHighlight(matches, '/goal')).toBe(1)
    expect(composeSlashInitialHighlight(matches, '/compact')).toBe(0)
  })

  it('falls back to 0 when nothing is selected or the selection is filtered out', () => {
    expect(composeSlashInitialHighlight(matches, null)).toBe(0)
    expect(composeSlashInitialHighlight([{ command: '/compact' }], '/goal')).toBe(0)
  })
})

describe('composeSlashBackspaceClearsCommand', () => {
  it('clears when the draft is empty and a command is selected', () => {
    expect(
      composeSlashBackspaceClearsCommand({
        draft: '',
        command: '/compact',
        key: 'Backspace',
      }),
    ).toBe(true)
    expect(
      composeSlashBackspaceClearsCommand({
        draft: '',
        command: '/goal',
        key: 'Delete',
      }),
    ).toBe(true)
  })

  it('does not clear while there is still text, no command, or other keys', () => {
    expect(
      composeSlashBackspaceClearsCommand({
        draft: '/',
        command: '/compact',
        key: 'Backspace',
      }),
    ).toBe(false)
    expect(
      composeSlashBackspaceClearsCommand({
        draft: '',
        command: null,
        key: 'Backspace',
      }),
    ).toBe(false)
    expect(
      composeSlashBackspaceClearsCommand({
        draft: '',
        command: '/compact',
        key: 'Enter',
      }),
    ).toBe(false)
    expect(
      composeSlashBackspaceClearsCommand({
        draft: '',
        command: '/compact',
        key: 'Backspace',
        isComposing: true,
      }),
    ).toBe(false)
  })
})

describe('composeSlashMenuKeyAction', () => {
  it('Enter with matches selects (does not send)', () => {
    expect(
      composeSlashMenuKeyAction({
        menuOpen: true,
        matchCount: 2,
        highlight: 0,
        key: 'Enter',
      }),
    ).toEqual({ kind: 'select' })
    expect(
      composeSlashMenuKeyAction({
        menuOpen: true,
        matchCount: 1,
        highlight: 0,
        key: 'Enter',
        isComposing: true,
      }),
    ).toBeNull()
    expect(
      composeSlashMenuKeyAction({
        menuOpen: true,
        matchCount: 1,
        highlight: 0,
        key: 'Enter',
        shiftKey: true,
      }),
    ).toBeNull()
  })

  it('Enter with 0 matches or menu closed does not steal send', () => {
    expect(
      composeSlashMenuKeyAction({
        menuOpen: true,
        matchCount: 0,
        highlight: 0,
        key: 'Enter',
      }),
    ).toBeNull()
    expect(
      composeSlashMenuKeyAction({
        menuOpen: false,
        matchCount: 2,
        highlight: 0,
        key: 'Enter',
      }),
    ).toBeNull()
  })

  it('arrows move highlight with clamp and no wrap (not send-history)', () => {
    expect(
      composeSlashMenuKeyAction({
        menuOpen: true,
        matchCount: 2,
        highlight: 0,
        key: 'ArrowDown',
      }),
    ).toEqual({ kind: 'move', highlight: 1 })
    expect(
      composeSlashMenuKeyAction({
        menuOpen: true,
        matchCount: 2,
        highlight: 1,
        key: 'ArrowDown',
      }),
    ).toEqual({ kind: 'move', highlight: 1 })
    expect(
      composeSlashMenuKeyAction({
        menuOpen: true,
        matchCount: 2,
        highlight: 1,
        key: 'ArrowUp',
      }),
    ).toEqual({ kind: 'move', highlight: 0 })
    expect(
      composeSlashMenuKeyAction({
        menuOpen: true,
        matchCount: 2,
        highlight: 0,
        key: 'ArrowUp',
      }),
    ).toEqual({ kind: 'move', highlight: 0 })
    expect(
      composeSlashMenuKeyAction({
        menuOpen: false,
        matchCount: 2,
        highlight: 0,
        key: 'ArrowUp',
      }),
    ).toBeNull()
  })

  it('Escape closes the menu', () => {
    expect(
      composeSlashMenuKeyAction({
        menuOpen: true,
        matchCount: 2,
        highlight: 0,
        key: 'Escape',
      }),
    ).toEqual({ kind: 'close' })
  })
})

describe('composeCanSend', () => {
  it('empty draft + /compact can send', () => {
    expect(composeCanSend({ draft: '', sending: false, command: '/compact' })).toBe(true)
  })

  it('empty draft + no command cannot send', () => {
    expect(composeCanSend({ draft: '', sending: false })).toBe(false)
    expect(composeCanSend({ draft: '   ', sending: false, command: null })).toBe(false)
  })

  it('sending is never sendable', () => {
    expect(composeCanSend({ draft: 'hi', sending: true })).toBe(false)
    expect(composeCanSend({ draft: '', sending: true, command: '/compact' })).toBe(false)
  })

  it('non-empty draft can send without a command', () => {
    expect(composeCanSend({ draft: 'hi', sending: false })).toBe(true)
  })
})

describe('insertIntoDraft', () => {
  it('appends with a separating space', () => {
    expect(insertIntoDraft('look at', '/tmp/a.txt ', null)).toBe('look at /tmp/a.txt ')
  })

  it('inserts at caret', () => {
    expect(insertIntoDraft('ab', '/x ', 1)).toBe('a /x b')
  })

  it('replaces empty draft', () => {
    expect(insertIntoDraft('', '/tmp/a.txt ', null)).toBe('/tmp/a.txt ')
  })
})

// ── Soft-resync: keep compose bar mounted while sessionId is known ───
// Soft-resync flips phase ready → connecting briefly. Unmounting the bar
// would drop focus even though the draft is localStorage-backed.

describe('composeTextareaHeight', () => {
  it('keeps an empty draft at one line even if placeholder scrollHeight is huge', () => {
    expect(composeTextareaHeight({ value: '', scrollHeight: 160, fontSize: 12 })).toBe(
      Math.round(12 * 1.4 + 8),
    )
    expect(composeTextareaHeight({ value: '', scrollHeight: 400, fontSize: 15 })).toBe(
      Math.round(15 * 1.4 + 8),
    )
  })

  it('grows with real content up to the cap', () => {
    expect(composeTextareaHeight({ value: 'hi', scrollHeight: 40, fontSize: 12 })).toBe(40)
    expect(composeTextareaHeight({ value: 'hi\n\n\n', scrollHeight: 400, fontSize: 12 })).toBe(160)
  })
})

describe('composeTextareaOverflowY', () => {
  it('hides the gutter below the cap and restores it at the cap', () => {
    expect(composeTextareaOverflowY({ value: 'hi', scrollHeight: 40, fontSize: 12 })).toBe(
      'hidden',
    )
    expect(composeTextareaOverflowY({ value: 'hi', scrollHeight: 159, fontSize: 12 })).toBe(
      'hidden',
    )
    expect(composeTextareaOverflowY({ value: 'hi\n\n\n', scrollHeight: 160, fontSize: 12 })).toBe(
      'auto',
    )
    expect(composeTextareaOverflowY({ value: 'hi\n\n\n', scrollHeight: 400, fontSize: 12 })).toBe(
      'auto',
    )
  })

  it('keeps an empty draft hidden even when scrollHeight is already the cap', () => {
    expect(composeTextareaOverflowY({ value: '', scrollHeight: 160, fontSize: 12 })).toBe('hidden')
    expect(composeTextareaOverflowY({ value: '', scrollHeight: 400, fontSize: 15 })).toBe('hidden')
  })
})

describe('applyComposeTextareaAutosize', () => {
  it('reads scrollHeight with the gutter hidden and height 0, then restores overflow only at the cap', () => {
    let scrollHeight = 40
    const style = { height: '28px', overflowY: 'auto' }
    const el = {
      value: 'hello',
      style,
      get scrollHeight() {
        expect(style.overflowY).toBe('hidden')
        expect(style.height).toBe('0px')
        return scrollHeight
      },
    }
    applyComposeTextareaAutosize(el, 12)
    expect(style.height).toBe('40px')
    expect(style.overflowY).toBe('hidden')

    scrollHeight = 400
    applyComposeTextareaAutosize(el, 12)
    expect(style.height).toBe('160px')
    expect(style.overflowY).toBe('auto')
  })

  it('does not read scrollHeight for an empty draft', () => {
    const el = {
      value: '',
      style: { height: '160px', overflowY: 'auto' },
      get scrollHeight(): number {
        throw new Error('empty draft must ignore scrollHeight')
      },
    }
    applyComposeTextareaAutosize(el, 12)
    expect(el.style.height).toBe(`${Math.round(12 * 1.4 + 8)}px`)
    expect(el.style.overflowY).toBe('hidden')
  })

  // Rosson 2026-10-24: in a ticket's discussion every keystroke jumped the
  // list up to the top of the last message. Reading `scrollHeight` with the
  // field at 0 laid the page out with the box collapsed; the list above
  // grew, the browser clamped its scrollTop, and the box growing back left
  // the bottom of the list hidden by the box's height.
  it('holds the box at its height while measuring, so a list above keeps its scroll', () => {
    // A page 600 tall: the message list above takes what the box leaves.
    const page = 600
    const content = 2000
    const list = { scrollTop: 0 }
    let fieldHeight = 80
    const box = {
      style: { minHeight: '' },
      get offsetHeight(): number {
        return Math.max(fieldHeight, Number.parseFloat(box.style.minHeight) || 0)
      },
    }
    // A layout pass: the browser clamps the list to its new maximum.
    const layout = (): void => {
      list.scrollTop = Math.min(list.scrollTop, content - (page - box.offsetHeight))
    }
    const style = {
      overflowY: 'hidden',
      get height(): string {
        return `${fieldHeight}px`
      },
      set height(v: string) {
        fieldHeight = Number.parseFloat(v)
      },
    }
    const el = {
      value: 'one\ntwo\nthree\nfour',
      style,
      parentElement: box,
      get scrollHeight(): number {
        layout()
        return 80
      },
    }
    const bottom = content - (page - 80)
    list.scrollTop = bottom
    for (let i = 0; i < 5; i++) applyComposeTextareaAutosize(el, 13)
    expect(list.scrollTop).toBe(bottom)
    expect(style.height).toBe('80px')
    expect(box.style.minHeight).toBe('')
  })

  it('puts back a min-height the box already had', () => {
    const box = { style: { minHeight: '40px' }, offsetHeight: 52 }
    const seen: string[] = []
    const el = {
      value: 'hello',
      style: { height: '28px', overflowY: 'hidden' },
      parentElement: box,
      get scrollHeight(): number {
        seen.push(box.style.minHeight)
        return 28
      },
    }
    applyComposeTextareaAutosize(el, 12)
    expect(seen).toEqual(['52px'])
    expect(box.style.minHeight).toBe('40px')
  })
})

describe('shouldShowTerminalComposeBar', () => {
  it('shows on ready with sessionId', () => {
    expect(
      shouldShowTerminalComposeBar({ kind: 'ready', sessionId: 'sess-abc' }),
    ).toBe(true)
  })

  it('shows on idle / spawning so first paint reserves bar height', () => {
    expect(shouldShowTerminalComposeBar({ kind: 'idle' })).toBe(true)
    expect(shouldShowTerminalComposeBar({ kind: 'spawning' })).toBe(true)
    expect(shouldShowTerminalComposeBar({ kind: 'connecting' })).toBe(true)
    expect(shouldShowTerminalComposeBar({ kind: 'error' })).toBe(true)
  })

  it('shows on connecting with sessionId (soft-resync reconnect)', () => {
    expect(
      shouldShowTerminalComposeBar({ kind: 'connecting', sessionId: 'sess-abc' }),
    ).toBe(true)
  })

  it('hides on exited even when sessionId is present', () => {
    expect(
      shouldShowTerminalComposeBar({ kind: 'exited', sessionId: 'sess-abc' }),
    ).toBe(false)
  })
})

describe('composeMessagePlaceholder', () => {
  it('uses the workspace agent name', () => {
    expect(composeMessagePlaceholder('sales')).toBe('Message sales')
  })

  it('trims whitespace', () => {
    expect(composeMessagePlaceholder('  K2  ')).toBe('Message K2')
  })

  it('falls back when the name is missing', () => {
    expect(composeMessagePlaceholder('')).toBe('Message the agent')
    expect(composeMessagePlaceholder('   ')).toBe('Message the agent')
    expect(composeMessagePlaceholder(null)).toBe('Message the agent')
    expect(composeMessagePlaceholder(undefined)).toBe('Message the agent')
  })
})

describe('fitComposePlaceholder', () => {
  // 10px a character.
  const m = (t: string): number => t.length * 10

  it('keeps a placeholder that fits, or one not measured yet', () => {
    expect(fitComposePlaceholder('Message Atlas', 200, m)).toBe('Message Atlas')
    expect(fitComposePlaceholder('Message Design System', 0, m)).toBe('Message Design System')
  })

  it('cuts a long one to one line with an ellipsis, never a trailing space', () => {
    // 120px: 12 characters with the ellipsis.
    expect(fitComposePlaceholder('Message Design System', 120, m)).toBe('Message Des…')
    expect(m(fitComposePlaceholder('Message Design System', 120, m))).toBeLessThanOrEqual(120)
    expect(fitComposePlaceholder('Message Design System', 90, m)).toBe('Message…')
    expect(fitComposePlaceholder('Message Design System', 5, m)).toBe('…')
  })
})

describe('composeAgentNameFromProjects', () => {
  const projects = [
    {
      path: '/ws/sales',
      name: 'sales',
      workspaces: [{ worktreePath: '/ws/sales-wt' }],
    },
    { path: '/ws/k2', name: 'K2' },
  ]

  it('matches the project path', () => {
    expect(composeAgentNameFromProjects(projects, '/ws/sales')).toBe('sales')
  })

  it('matches a worktree path to the parent workspace name', () => {
    expect(composeAgentNameFromProjects(projects, '/ws/sales-wt')).toBe('sales')
  })

  it('returns empty when the path is unknown', () => {
    expect(composeAgentNameFromProjects(projects, '/ws/nope')).toBe('')
    expect(composeAgentNameFromProjects(projects, '')).toBe('')
  })
})

// ── Compose send-history caret / key helper ──────────────────────────
// ArrowUp only when caret is collapsed at offset 0. Mid-draft Up must
// NOT claim the key. Down at index -1 restores the pre-Up draft.

describe('composeHistoryKeyAction', () => {
  it('ArrowUp at collapsed offset 0 recalls older', () => {
    expect(
      composeHistoryKeyAction({ key: 'ArrowUp', selectionStart: 0, selectionEnd: 0 }),
    ).toBe('older')
  })

  it('ArrowUp mid-draft does NOT recall (caret can move)', () => {
    expect(
      composeHistoryKeyAction({ key: 'ArrowUp', selectionStart: 3, selectionEnd: 3 }),
    ).toBeNull()
  })

  it('ArrowUp with a selection at 0 does NOT recall', () => {
    expect(
      composeHistoryKeyAction({ key: 'ArrowUp', selectionStart: 0, selectionEnd: 4 }),
    ).toBeNull()
  })

  it('ArrowDown reports newer (caller no-ops at draft index -1)', () => {
    expect(
      composeHistoryKeyAction({ key: 'ArrowDown', selectionStart: 0, selectionEnd: 0 }),
    ).toBe('newer')
    expect(
      composeHistoryKeyAction({ key: 'ArrowDown', selectionStart: 2, selectionEnd: 2 }),
    ).toBe('newer')
  })

  it('non-arrow keys are ignored', () => {
    expect(
      composeHistoryKeyAction({ key: 'Enter', selectionStart: 0, selectionEnd: 0 }),
    ).toBeNull()
  })
})

describe('applyComposeHistoryNav', () => {
  const items = ['newest', 'older', 'oldest']

  it('first Up from draft index -1 shows newest', () => {
    const next = applyComposeHistoryNav({
      action: 'older',
      index: -1,
      draft: 'wip',
      items,
    })
    expect(next).toEqual({ index: 0, text: 'newest', preventDefault: true })
  })

  it('further Up walks older, then pins at oldest', () => {
    const mid = applyComposeHistoryNav({
      action: 'older',
      index: 0,
      draft: 'wip',
      items,
    })
    expect(mid).toEqual({ index: 1, text: 'older', preventDefault: true })
    const end = applyComposeHistoryNav({
      action: 'older',
      index: 2,
      draft: 'wip',
      items,
    })
    expect(end).toEqual({ index: 2, text: 'oldest', preventDefault: true })
  })

  it('Down from newest restores the pre-Up draft', () => {
    const next = applyComposeHistoryNav({
      action: 'newer',
      index: 0,
      draft: 'wip',
      items,
    })
    expect(next).toEqual({ index: -1, text: 'wip', preventDefault: true })
  })

  it('Down at draft index -1 does not preventDefault', () => {
    const next = applyComposeHistoryNav({
      action: 'newer',
      index: -1,
      draft: 'wip',
      items,
    })
    expect(next.preventDefault).toBe(false)
    expect(next.index).toBe(-1)
    expect(next.text).toBe('wip')
  })

  it('empty history never claims the key', () => {
    const up = applyComposeHistoryNav({
      action: 'older',
      index: -1,
      draft: '',
      items: [],
    })
    expect(up.preventDefault).toBe(false)
    expect(up.index).toBe(-1)
  })
})

describe('composeThreadUnreachableText', () => {
  it('names the agent and the reason, with one full stop', () => {
    expect(composeThreadUnreachableText('reviewer', "your-server.k2.dev didn't answer")).toBe(
      "Can't reach reviewer's Thread: your-server.k2.dev didn't answer.",
    )
    expect(composeThreadUnreachableText('reviewer', 'already ends.')).toBe("Can't reach reviewer's Thread: already ends.")
  })

  it('plain words with no name or reason', () => {
    expect(composeThreadUnreachableText('', null)).toBe("Can't reach the agent's Thread: its address never came.")
  })
})
