// @vitest-environment jsdom
// A person's message the agent hasn't got (thread-delivery-state-v1,
// 0.47.5; DESIGN.md waiting-messages-0476): one quiet line in the status
// line's place, shared by a run of waiting messages, under anyone's
// message; Retry only on your own "Not delivered", and only when all of it
// can go again.
import { readFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'
import { act, cleanup, fireEvent, waitFor } from '@testing-library/react'
import type { OverlayThreadItem, ThreadFileObject, ThreadTurn } from '@/components/SessionView/overlayThread'
import { SessionViewChromeContext, type SessionViewChromeValue } from '@/components/SessionView/sessionViewChrome'
import { ThreadOverlayPane } from '@/components/SessionView/ThreadOverlayPane'
import { primaryScope } from '@/kessel/server-scope'
import { OWNER_VIEWER, resetThreadViewersForTests, setThreadViewerForTests } from '@/lib/thread-viewer'
import { renderInRoom, testRoom } from '@/test-utils/room'
import { THREAD_DELIVERY_CSS, THREAD_UNDELIVERED_COLOR } from './ThreadDeliveryLine'
import { THREAD_ZEN_DESKTOP_TOKENS } from './ThreadZenKit'
import { deliveryLines, deliveryOf, deliveryTip, resendOf, turnWaitLeftMs } from './threadDelivery'

const room = testRoom({ tabs: {}, scope: primaryScope() })

const h = vi.hoisted(() => ({
  posts: [] as { route: string; body: Record<string, unknown> }[],
  refuse: null as string | null,
  thread: {
    items: [] as OverlayThreadItem[],
    conversationId: 'c',
    error: null as string | null,
    posting: false,
    post: async () => {},
    answer: async () => {},
    voidCard: async () => {},
    hasMore: false,
    loadingOlder: false,
    loaded: true,
    loadOlder: async () => {},
    turn: null as ThreadTurn | null,
    turnsReported: true,
    outbox: [] as OverlayThreadItem[],
    currentAddr: 'sales',
    pastAddresses: [] as string[],
  },
}))

vi.mock('@/components/SessionView/useOverlayThread', () => ({ useOverlayThread: () => h.thread }))
vi.mock('@/stores/settings', () => ({
  useSettingsStore: (sel: (s: { editor: { fontSize: number } }) => unknown) => sel({ editor: { fontSize: 13 } }),
}))
vi.mock('@/lib/daemon-cli', async () => {
  const { primaryOnly } = await import('@/test-utils/scope')
  return {
    daemonCliGet: primaryOnly(async () => ({ items: [] })),
    daemonCliPost: primaryOnly(async (route: string, body: Record<string, unknown>) => {
      h.posts.push({ route, body })
      if (route === 'thread/post' && h.refuse) return { ok: false, error: h.refuse }
      return { ok: true, id: 'again', seq: 99, body: body.text }
    }),
  }
})

const T0 = 1_762_700_000
const HELD = { state: 'held_at_prompt', since: 1_762_700_001_000 }
const WORDS = 'Waiting: the agent has a question open'

function post(id: string, at: number, login: string | null, extra: Record<string, unknown> = {}): OverlayThreadItem {
  const author = login ? { kind: 'user' as const, login } : { kind: 'owner' as const, login: 'owner' }
  return {
    collection: 'thread',
    seq: at - T0 + 1,
    id,
    doc: { id, kind: 'text', from: login ?? 'Rosita', via: 'compose', author, created_at: at, body: `words ${id}`, ...extra },
  }
}

const chrome = (openTerminal?: () => void): SessionViewChromeValue => ({ openTerminal }) as unknown as SessionViewChromeValue

function draw(items: OverlayThreadItem[], openTerminal?: () => void): ReturnType<typeof renderInRoom> {
  h.thread.items = items
  return renderInRoom(
    room,
    <SessionViewChromeContext.Provider value={chrome(openTerminal)}>
      <ThreadOverlayPane addr="sales" conversationId="c" />
    </SessionViewChromeContext.Provider>,
  )
}
const row = (id: string): HTMLElement => document.querySelector<HTMLElement>(`[data-zen-message="${id}"]`)!
const line = (id: string): string | null => row(id).querySelector('[data-thread-delivery-words]')?.textContent ?? null
const spoken = (): string => document.querySelector('[data-thread-delivery-live]')?.textContent ?? ''

beforeEach(() => {
  h.posts.length = 0
  h.refuse = null
  resetThreadViewersForTests()
  setThreadViewerForTests(room.scope, OWNER_VIEWER)
})
afterEach(() => {
  cleanup()
  resetThreadViewersForTests()
})

describe('what a message says', () => {
  it('reads only the states it knows, and nothing from a deleted message', () => {
    expect(deliveryOf({ delivery: HELD })).toEqual(HELD)
    expect(deliveryOf({ delivery: { state: 'failed' } })).toEqual({ state: 'failed', since: null })
    for (const raw of [undefined, null, 'held_at_prompt', [], {}, { state: 'later' }, { state: 'toString' }]) {
      expect(deliveryOf({ delivery: raw })).toBeNull()
    }
    expect(deliveryOf({ delivery: HELD, deleted: true })).toBeNull()
  })

  it('shares one line in a run, and never "Not delivered"', () => {
    const d = (state: string) => deliveryOf({ delivery: { state, since: 1 } })
    const rows = [
      { id: 'a', from: 'me', delivery: d('held_at_prompt') },
      { id: 'b', from: 'me', delivery: d('held_at_prompt') },
      { id: 'c', from: 'ana', delivery: d('held_at_prompt') },
      { id: 'd', from: 'ana', delivery: d('in_inbox') },
      { id: 'e', from: 'ana', delivery: d('failed') },
      { id: 'f', from: 'ana', delivery: d('failed') },
      { id: 'g', from: 'ana', delivery: null },
    ]
    expect([...deliveryLines(rows).keys()]).toEqual(['b', 'c', 'd', 'e', 'f'])
  })

  it('mixed waiting states share one line, with the words of the last', () => {
    const d = (state: string) => deliveryOf({ delivery: { state, since: 1 } })
    const lines = deliveryLines([
      { id: 'a', from: 'me', delivery: d('held_at_prompt') },
      { id: 'b', from: 'me', delivery: d('held_in_turn') },
      { id: 'c', from: 'me', delivery: d('in_inbox') },
    ])
    expect([...lines].map(([id, x]) => [id, x.state])).toEqual([['b', 'held_in_turn'], ['c', 'in_inbox']])
  })

  it('an inbox line is shared only for the same reason', () => {
    const inbox = (reason?: string) => deliveryOf({ delivery: { state: 'in_inbox', since: 1, ...(reason ? { reason } : {}) } })
    const of = (...d: ReturnType<typeof inbox>[]) => [...deliveryLines(d.map((delivery, i) => ({ id: String(i), from: 'me', delivery }))).keys()]
    expect(of(inbox('It slept.'), inbox('It slept.'))).toEqual(['1'])
    expect(of(inbox('It slept.'), inbox('It left.'))).toEqual(['0', '1'])
    expect(of(inbox(), inbox('It left.'))).toEqual(['0', '1'])
  })

  it('a reason only on a final state, as one line of at most 200 characters', () => {
    expect(deliveryOf({ delivery: { state: 'failed', since: 1, reason: ' Its folder\n can’t be written. ' } })?.reason).toBe('Its folder can’t be written.')
    for (const reason of [undefined, null, 5, '', '  ']) expect(deliveryOf({ delivery: { state: 'failed', since: 1, reason } })).toEqual({ state: 'failed', since: 1 })
    for (const state of ['held_at_prompt', 'held_in_turn']) expect(deliveryOf({ delivery: { state, since: 1, reason: 'why' } })?.reason).toBeUndefined()
    const cut = deliveryOf({ delivery: { state: 'in_inbox', since: 1, reason: 'é'.repeat(201) } })!.reason!
    expect([Array.from(cut).length, cut.endsWith('…')]).toEqual([200, true])
    expect(deliveryOf({ delivery: { state: 'in_inbox', since: 1, reason: 'é'.repeat(200) } })!.reason).toBe('é'.repeat(200))
  })

  it('held_in_turn waits two seconds from the first of: this app had it, `since`', () => {
    const turn = (since: number | null) => ({ state: 'held_in_turn' as const, since })
    expect(turnWaitLeftMs(turn(10_000), 10_000, 10_000)).toBe(2000)
    expect(turnWaitLeftMs(turn(7_999), 10_000, 10_000)).toBe(0)
    expect(turnWaitLeftMs(turn(9_000), 10_000, 10_000)).toBe(1000)
    // A server clock an hour ahead: never longer than two seconds here.
    expect(turnWaitLeftMs(turn(3_610_000), 10_000, 10_000)).toBe(2000)
    expect(turnWaitLeftMs(turn(3_610_000), 10_000, 12_000)).toBe(0)
    expect(turnWaitLeftMs(turn(null), 10_000, 11_500)).toBe(500)
    expect(turnWaitLeftMs({ state: 'held_at_prompt', since: 10_000 }, 10_000, 10_000)).toBe(0)
  })

  it('the hover text keeps the time and says since when', () => {
    expect(deliveryTip({ state: 'held_at_prompt', since: 5 }, '2m ago', () => '10:42')).toBe('2m ago · Waiting since 10:42')
    expect(deliveryTip({ state: 'failed', since: 5 }, '2m ago', () => '10:42')).toBe('2m ago')
  })
})

describe('the Thread', () => {
  it('says the message waits instead of Delivered, then the receipt comes back', () => {
    const { rerender } = draw([post('m1', T0, null, { delivery: HELD })])
    expect(line('m1')).toBe(WORDS)
    expect(row('m1').querySelector('[data-thread-receipt], [data-thread-time]')).toBeNull()
    expect(spoken()).toBe(WORDS)
    h.thread.items = [post('m1', T0, null)]
    rerender(
      <SessionViewChromeContext.Provider value={chrome()}>
        <ThreadOverlayPane addr="sales" conversationId="c" agentName="Sales" />
      </SessionViewChromeContext.Provider>,
    )
    expect(line('m1')).toBeNull()
    expect(row('m1').querySelector('[data-thread-receipt]')?.textContent).toBe('Delivered')
    expect(spoken()).toBe('')
  })

  it('an unknown state shows nothing, and the receipt stays', () => {
    draw([post('m1', T0, null, { delivery: { state: 'held_somewhere_new', since: 1 } })])
    expect(line('m1')).toBeNull()
    expect(row('m1').querySelector('[data-thread-receipt]')?.textContent).toBe('Delivered')
  })

  describe('held_in_turn', () => {
    const TURN = 'Waiting: the agent is still working'
    beforeEach(() => void vi.useFakeTimers({ toFake: ['setTimeout', 'clearTimeout', 'Date'] }))
    afterEach(() => void vi.useRealTimers())
    const receipt = (id: string) => row(id).querySelector('[data-thread-receipt]')

    it('shows after two seconds, with no button; until then no line and no receipt', () => {
      vi.setSystemTime(T0 * 1000)
      draw([post('m1', T0, null, { delivery: { state: 'held_in_turn', since: T0 * 1000 + 3_600_000 } })], () => {})
      expect([line('m1'), receipt('m1'), spoken()]).toEqual([null, null, ''])
      act(() => void vi.advanceTimersByTime(1_900))
      expect([line('m1'), receipt('m1')]).toEqual([null, null])
      act(() => void vi.advanceTimersByTime(200))
      expect([line('m1'), receipt('m1'), spoken()]).toEqual([TURN, null, TURN])
      expect(document.querySelector('[data-thread-show-question]')).toBeNull()
    })

    it('shows at once in a Thread opened later, as held_at_prompt always does', () => {
      vi.setSystemTime(T0 * 1000)
      draw([post('m1', T0 - 60, 'ana', { delivery: { state: 'held_in_turn', since: T0 * 1000 - 2_001 } }), post('m2', T0, null, { delivery: { state: 'held_at_prompt', since: T0 * 1000 } })])
      expect([line('m1'), line('m2')]).toEqual([TURN, WORDS])
    })

    it('one that isn’t due yet doesn’t take the line from the one before it', () => {
      vi.setSystemTime(T0 * 1000)
      draw([post('m1', T0, null, { delivery: HELD }), post('m2', T0 + 1, null, { delivery: { state: 'held_in_turn', since: T0 * 1000 } })])
      expect([line('m1'), line('m2')]).toEqual([WORDS, null])
      act(() => void vi.advanceTimersByTime(2_100))
      expect([line('m1'), line('m2')]).toEqual([null, TURN])
    })
  })

  it('a reason sits on its own quiet line under the status line, as plain text', () => {
    const why = 'Its folder can’t be written. <b>see</b> https://example.com'
    draw([
      post('m1', T0, null, { delivery: { state: 'in_inbox', since: 1, reason: 'The agent didn’t take it within 24 hours.' } }),
      post('m2', T0 + 1, null, { delivery: { state: 'failed', since: 1, reason: why } }),
    ])
    const el = row('m2').querySelector<HTMLElement>('[data-thread-delivery-reason]')!
    const status = row('m2').querySelector<HTMLElement>('[data-thread-meta="status"]')!
    expect(el.textContent).toBe(why)
    expect(el.children).toHaveLength(0)
    expect(status.contains(el)).toBe(false)
    expect(status.compareDocumentPosition(el) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy()
    expect(status.querySelector('[data-thread-retry-undelivered]')).not.toBeNull()
    // Quiet under the amber line; two lines, the rest as hover text.
    expect(el.style.color).toBe('var(--zen-text-muted)')
    expect(el.style.getPropertyValue('-webkit-line-clamp')).toBe('2')
    expect(el.title).toBe(why)
    expect(row('m1').querySelector('[data-thread-delivery-reason]')?.textContent).toBe('The agent didn’t take it within 24 hours.')
    expect(spoken()).toBe(`Not delivered. ${why}`)
  })

  it('no reason: no second line', () => {
    draw([post('m1', T0, null, { delivery: { state: 'failed', since: 1 } })])
    expect(document.querySelector('[data-thread-delivery-reason]')).toBeNull()
  })

  it('three in a row share one line, under the last', () => {
    draw([post('m1', T0, null, { delivery: HELD }), post('m2', T0 + 1, null, { delivery: HELD }), post('m3', T0 + 2, null, { delivery: HELD })])
    expect([line('m1'), line('m2'), line('m3')]).toEqual([null, null, WORDS])
  })

  it('shows under other people’s messages too, on their side, and reads only yours aloud', () => {
    draw([post('m1', T0, 'ana', { delivery: HELD })])
    expect(line('m1')).toBe(WORDS)
    expect(row('m1').querySelector<HTMLElement>('[data-thread-meta="status"]')!.style.alignSelf).toBe('flex-start')
    expect(spoken()).toBe('')
  })

  it('offers Show question only where this view can open the agent’s terminal', () => {
    draw([post('m1', T0, null, { delivery: HELD })])
    expect(document.querySelector('[data-thread-show-question]')).toBeNull()
    cleanup()
    const open = vi.fn()
    draw([post('m1', T0, null, { delivery: HELD })], open)
    fireEvent.click(document.querySelector('[data-thread-show-question]')!)
    expect(open).toHaveBeenCalledTimes(1)
  })
})

describe('Retry on "Not delivered"', () => {
  const FAILED = { state: 'failed', since: 1 }
  const file = (extra: Partial<ThreadFileObject> = {}): ThreadFileObject => ({ kind: 'file', state: 'ok', path: 'docs/a.pdf', name: 'a.pdf', ...extra })

  it('posts a new message with the files and leaves this one as it is', async () => {
    draw([post('m1', T0, null, { delivery: FAILED, attachments: [file({ line: 3 })] })])
    fireEvent.click(document.querySelector('[data-thread-retry-undelivered]')!)
    await waitFor(() => expect(document.querySelector('[data-thread-resent]')).not.toBeNull())
    const sent = h.posts.filter((p) => p.route === 'thread/post')
    expect(sent).toHaveLength(1)
    expect(sent[0].body).toMatchObject({ addr: 'sales', text: 'words m1', via: 'compose', attachments: [{ path: 'docs/a.pdf', line: 3 }] })
    expect(line('m1')).toBe('Not delivered')
  })

  it('a file that went meanwhile: the server’s reason names it, and Retry stays', async () => {
    h.refuse = 'docs/a.pdf is not a file in this workspace (missing, or a folder)'
    draw([post('m1', T0, null, { delivery: FAILED, attachments: [file()] })])
    fireEvent.click(document.querySelector('[data-thread-retry-undelivered]')!)
    await waitFor(() => expect(document.querySelector('[data-thread-retry-error]')?.textContent).toContain('docs/a.pdf is not a file'))
    expect(document.querySelector('[data-thread-retry-undelivered]')?.textContent).toBe('Retry')
    expect(document.querySelector('[data-thread-resent]')).toBeNull()
  })

  it('never on someone else’s message, and no Delete on any', () => {
    draw([post('m1', T0, 'ana', { delivery: FAILED })])
    expect(line('m1')).toBe('Not delivered')
    expect(document.querySelector('[data-thread-retry-undelivered], [data-thread-discard]')).toBeNull()
  })

  it('not when a file can’t be sent again', () => {
    for (const bad of [file({ state: 'gone' }), file({ state: 'hidden', path: undefined }), { kind: 'folder', path: 'docs' }]) {
      draw([post('m1', T0, null, { delivery: FAILED, attachments: [file(), bad] })])
      expect(line('m1')).toBe('Not delivered')
      expect(document.querySelector('[data-thread-retry-undelivered]')).toBeNull()
      cleanup()
    }
  })

  it('not when other parts can’t go again', () => {
    const doc = (extra: Record<string, unknown>) => post('m', T0, null, extra).doc
    expect(resendOf(doc({}), null)).toEqual({ text: 'words m' })
    expect(resendOf(doc({ widget: { widget: 'Notes', garden: 'g' } }), null)).toBeNull()
    expect(resendOf(doc({ context: { text: 'x', widget: 'w', garden: 'g', placement: 'p' } }), null)).toBeNull()
    expect(resendOf(doc({ body: 'use [k2v:api]' }), null)).toBeNull()
    expect(resendOf(doc({ body: '' }), null)).toBeNull()
    expect(resendOf(doc({ body: '↩ #4 sales:\n> hm\n\nyes', replyTo: { seq: 4 } }), { seq: 4, rest: 'yes' })).toEqual({
      text: 'yes',
      reply: { replyTo: 4, shown: '↩ #4 sales:\n> hm\n\nyes' },
    })
  })
})

describe('the line’s colours', () => {
  const tokens = THREAD_ZEN_DESKTOP_TOKENS as Record<string, string>

  it('"Not delivered" and "Not sent" take the warning colour; the rest the line’s own', () => {
    expect(THREAD_UNDELIVERED_COLOR).toBe('var(--zen-warn-text, var(--zen-text-muted))')
    expect(tokens['--zen-warn-text']).toBe('var(--color-status-warn-text, var(--color-status-needs-you))')
    expect(tokens['--zen-text-muted']).toBe('var(--color-text-muted)')
    const unsent = { ...post('p1', T0 + 9, null), pending: { clientMsgId: 'p1', state: 'failed' as const } }
    draw([post('m1', T0, null, { delivery: HELD }), post('m2', T0 + 1, 'ana', { delivery: { state: 'in_inbox', since: 1 } }), post('m3', T0 + 2, null, { delivery: { state: 'failed', since: 1 } }), unsent])
    const said = (id: string) => row(id).querySelector<HTMLElement>('[data-thread-delivery]')!.style.color
    expect([said('m1'), said('m2'), said('m3')]).toEqual(['', '', THREAD_UNDELIVERED_COLOR])
    const status = row('p1').querySelector<HTMLElement>('[data-thread-meta="status"]')!
    expect(status.textContent).toContain('Not sent')
    expect(status.style.color).toBe(THREAD_UNDELIVERED_COLOR)
  })

  it('its buttons have a hover state and a keyboard focus ring', () => {
    expect(THREAD_DELIVERY_CSS).toMatch(/\[data-thread-line-action\]:hover[^{]*\{ color: var\(--zen-text\); \}/)
    expect(THREAD_DELIVERY_CSS).toMatch(/\[data-thread-line-action\]:focus-visible \{ outline: 2px solid var\(--zen-focus-ring/)
    draw([post('m1', T0, null, { delivery: HELD }), post('m2', T0 + 1, null, { delivery: { state: 'failed', since: 1 } })], () => {})
    for (const sel of ['[data-thread-show-question]', '[data-thread-retry-undelivered]']) {
      const b = document.querySelector<HTMLButtonElement>(sel)!
      expect(b.hasAttribute('data-thread-line-action')).toBe(true)
      expect(b.style.outline).toBe('')
      expect(b.style.color).toBe('')
    }
  })

  // Every look a person can pick (a retired one resolves to one of these:
  // lib/style-resolve).
  it.each([
    ['glass', 'obsidian'],
    ['glass', 'veil'],
    ['glass', 'yellow'],
    ['terminal', 'charcoal'],
    ['terminal', 'paper'],
    ['terminal', 'yellow'],
  ])('small text reads at 4.5:1 on the Thread’s page (%s %s)', (style, id) => {
    const repo = resolve(__dirname, '../../../..')
    const json = JSON.parse(readFileSync(join(repo, 'styles', style, 'palettes', `${id}.json`), 'utf8')) as { color: Record<string, { $value: string }> }
    const value = (name: string): string => {
      const v = json.color[name]?.$value
      if (!v) throw new Error(`${style} ${id} has no ${name}`)
      const ref = /^var\(--color-([a-z0-9-]+)\)$/.exec(v)
      return ref ? value(ref[1]) : v
    }
    for (const ink of ['text-muted', 'status-warn-text']) {
      expect(contrast(luminance(value(ink)), luminance(value('bg')))).toBeGreaterThanOrEqual(4.5)
    }
  })
})

/** WCAG relative luminance of a `#rrggbb` or `oklch(L% C H)` colour. */
function luminance(c: string): number {
  const hex = /^#([0-9a-f]{6})$/i.exec(c)
  const weigh = ([r, g, b]: number[]): number => 0.2126 * r + 0.7152 * g + 0.0722 * b
  if (hex) {
    return weigh(
      [0, 2, 4].map((i) => {
        const s = parseInt(hex[1].slice(i, i + 2), 16) / 255
        return s <= 0.04045 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4
      }),
    )
  }
  const ok = /^oklch\(([\d.]+)% ([\d.]+) ([\d.]+)\)$/.exec(c)
  if (!ok) throw new Error(`not a colour this test reads: ${c}`)
  const [L, C, H] = [Number(ok[1]) / 100, Number(ok[2]), (Number(ok[3]) * Math.PI) / 180]
  const [a, b] = [C * Math.cos(H), C * Math.sin(H)]
  const l = (L + 0.3963377774 * a + 0.2158037573 * b) ** 3
  const m = (L - 0.1055613458 * a - 0.0638541728 * b) ** 3
  const s = (L - 0.0894841775 * a - 1.291485548 * b) ** 3
  return weigh(
    [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.707614701 * s].map(
      (v) => Math.min(1, Math.max(0, v)),
    ),
  )
}

function contrast(a: number, b: number): number {
  return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05)
}
