// @vitest-environment jsdom
//
// Send feedback to K2 (prd-k2-product-feedback-v1 PF3, PF5, PF7, PF25–PF27):
// the top-bar button (Help's size and classes, right of Help), and the
// dialog against a mocked daemon:
//   - nothing about the computer is collected until the box is ticked;
//   - ticking collects once; "Leave out" drops a section from what is sent,
//     and the send names the preview by its draft id;
//   - a server that can't send says why and offers Copy as text;
//   - the Sent tab lists rows with their state and refetches on the event;
//   - the makers' news (product-feedback-replies-v1, 0.46.20): under their row
//     with the status, status changes and answers in time order, https://
//     links only, marked read once shown, a reply box on an open report,
//     "Still happening" sends a feedback that follows the ticket, and the
//     button's badge counts the unread ones.

import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest'

const h = vi.hoisted(() => ({
  settings: {} as Record<string, unknown>,
  calls: [] as Array<{ method: string; route: string; body?: unknown }>,
  items: [] as unknown[],
  replies: { tickets: [] as unknown[], unread: 0 } as Record<string, unknown>,
  statusHandler: null as null | ((e: unknown) => void),
  sendReply: null as null | Record<string, unknown>,
}))

vi.mock('@tauri-apps/api/core', () => ({ invoke: vi.fn(async () => null) }))
vi.mock('@tauri-apps/api/app', () => ({ getVersion: vi.fn(async () => '0.46.11-test') }))
vi.mock('@/lib/is-web', () => ({ isWebClient: () => false }))
vi.mock('@/kessel/server-scope', () => ({
  primaryScope: () => ({
    id: 'primary',
    isPrimary: true,
    hostKey: 'local',
    isRemote: false,
    label: 'This computer',
    serverSupports: () => true,
  }),
}))
vi.mock('@/stores/session-events', () => ({
  onProductFeedbackStatus: (_scope: unknown, fn: (e: unknown) => void) => {
    h.statusHandler = fn
    return () => {
      h.statusHandler = null
    }
  },
}))
vi.mock('@/lib/open-external-link', () => ({ openExternalLink: vi.fn(() => true) }))
vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string, params?: unknown) => {
    h.calls.push({ method: 'GET', route, body: params })
    if (route === 'product-feedback/settings') return h.settings
    if (route === 'product-feedback/list') return { items: h.items, all: false }
    if (route === 'product-feedback/replies') return h.replies
    throw new Error(`unexpected GET ${route}`)
  }),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body?: unknown) => {
    h.calls.push({ method: 'POST', route, body })
    if (route === 'product-feedback/diagnostics') {
      return {
        draftId: 'pfd_1',
        bytes: 40,
        sections: [
          { id: 'versions', title: 'Versions', text: 'Daemon: 0.46.11', bytes: 15 },
          { id: 'log-tail', title: "End of K2's log", text: 'line 1\nline 2', bytes: 13 },
        ],
      }
    }
    if (route === 'product-feedback/send') return h.sendReply ?? { id: 'pf_0123456789012345678901', state: 'queued' }
    if (route === 'product-feedback/settings') return { ...h.settings, ...(body as object) }
    if (route === 'product-feedback/replies/read') {
      const ids = (body as { replyIds: string[] }).replyIds
      for (const t of h.replies.tickets as Array<{ replies: Array<{ replyId: string; unread: boolean }> }>) {
        for (const r of t.replies) if (ids.includes(r.replyId)) r.unread = false
      }
      return { marked: ids.length, unread: 0 }
    }
    if (route === 'product-feedback/reply') {
      const b = body as { id: string; text: string }
      for (const t of h.replies.tickets as Array<{ clientId: string; answers: unknown[] }>) {
        if (t.clientId === b.id) t.answers = [...(t.answers ?? []), { messageId: 'pfm_new', createdAt: 30, text: b.text, state: 'queued' }]
      }
      return { ok: true, id: b.id, messageId: 'pfm_new', state: 'queued' }
    }
    throw new Error(`unexpected POST ${route}`)
  }),
}))

import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react'
import SendFeedbackButton from './SendFeedbackButton'
import SendFeedbackDialog from './SendFeedbackDialog'
import { FeedbackIcon, TOP_BAR_ICON_ACTIVE_CLASS, TOP_BAR_ICON_REST_CLASS } from '@/components/icons/K2Icons'
import { openSendFeedback, useSendFeedbackStore } from '@/stores/send-feedback'
import { resetRepliesBadgeForTests, useFeedbackRepliesStore } from '@/stores/feedback-replies'
import { openExternalLink } from '@/lib/open-external-link'

;(globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true

const CAN_SEND = {
  enabled: true,
  agents: true,
  agentDiagnostics: false,
  rememberDiagnostics: false,
  canEdit: true,
  canSend: true,
  why: null,
  message: null,
  endpoint: 'https://feedback.akzm.k2.dev',
  pending: 0,
  service: { state: 'unknown' },
}

beforeEach(() => {
  h.settings = { ...CAN_SEND }
  h.calls = []
  h.items = []
  h.replies = { tickets: [], unread: 0 }
  h.statusHandler = null
  h.sendReply = null
  resetRepliesBadgeForTests()
  vi.mocked(openExternalLink).mockClear()
  useSendFeedbackStore.setState({ open: true, tab: 'send', openedFrom: 'Agents' })
})

afterEach(() => {
  cleanup()
  useSendFeedbackStore.setState({ open: false, tab: 'send', openedFrom: null })
})

const posts = (route: string): unknown[] => h.calls.filter((c) => c.method === 'POST' && c.route === route).map((c) => c.body)

describe('the top-bar button', () => {
  it('draws message-square at Help\'s size and classes, labelled, and opens the dialog', () => {
    useSendFeedbackStore.setState({ open: false })
    render(<SendFeedbackButton />)
    const b = screen.getByRole('button', { name: 'Send feedback to K2' })
    expect(b.getAttribute('title')).toBe('Send feedback to K2')
    const svg = b.querySelector('svg')
    expect(svg?.getAttribute('data-k2-icon')).toBe('feedback')
    expect(svg?.getAttribute('width')).toBe('16')
    for (const cls of ['h-6', 'w-6', ...TOP_BAR_ICON_REST_CLASS.split(' ')]) expect([cls, b.classList.contains(cls)]).toEqual([cls, true])
    fireEvent.click(b)
    expect(useSendFeedbackStore.getState().open).toBe(true)
    expect(b.getAttribute('aria-pressed')).toBe('true')
    for (const cls of TOP_BAR_ICON_ACTIVE_CLASS.split(' ')) expect([cls, b.classList.contains(cls)]).toEqual([cls, true])
  })

  it('the icon is one squared path', () => {
    render(<FeedbackIcon />)
    expect(document.querySelectorAll('svg path')).toHaveLength(1)
  })
})

describe('opened with words in it already', () => {
  it('shows them for the person to change, and sends nothing by itself', () => {
    useSendFeedbackStore.setState({ open: false })
    openSendFeedback('Learn your way around', 'Guided tour “Tour the app”, step 2 of 6:\n')
    render(<SendFeedbackDialog />)
    const field = screen.getByTestId('send-feedback-text') as HTMLTextAreaElement
    expect(field.value).toBe('Guided tour “Tour the app”, step 2 of 6:\n')
    fireEvent.change(field, { target: { value: '' } })
    expect(field.value).toBe('')
    expect(h.calls.filter((c) => c.method === 'POST')).toEqual([])
    cleanup()
    // The next opening starts empty.
    openSendFeedback()
    render(<SendFeedbackDialog />)
    expect((screen.getByTestId('send-feedback-text') as HTMLTextAreaElement).value).toBe('')
  })
})

describe('the dialog', () => {
  it('collects nothing until the box is ticked, then sends what is left in', async () => {
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(h.calls.some((c) => c.route === 'product-feedback/settings')).toBe(true))
    expect(screen.getByTestId('send-feedback-whats-sent').textContent).toBe(
      'Sent to Alakazam Labs with your K2 and OS versions. Nothing else from your computer unless you tick the box below.',
    )
    expect(screen.getByTestId('send-feedback-through').textContent).toBe('Sent through This computer')
    const diag = screen.getByTestId('send-feedback-diagnostics') as HTMLInputElement
    expect(diag.checked).toBe(false)
    expect(posts('product-feedback/diagnostics')).toEqual([])

    fireEvent.change(screen.getByTestId('send-feedback-text'), { target: { value: 'The Wiki tab froze.' } })
    await act(async () => {
      fireEvent.click(diag)
    })
    await waitFor(() => expect(posts('product-feedback/diagnostics')).toHaveLength(1))
    expect(posts('product-feedback/diagnostics')[0]).toEqual({
      client: 'desktop',
      page: 'Agents',
      k2Version: '0.46.11-test',
      includeClientFaults: true,
    })
    await waitFor(() => expect((screen.getByTestId('send-feedback-preview-toggle') as HTMLButtonElement).disabled).toBe(false))
    fireEvent.click(screen.getByTestId('send-feedback-preview-toggle'))
    expect(screen.getByTestId('send-feedback-preview').textContent).toContain('Daemon: 0.46.11')
    fireEvent.click(screen.getByTestId('send-feedback-leave-out-log-tail'))
    // The remember box appears once the first is ticked (PF27).
    expect(screen.getByTestId('send-feedback-remember')).toBeTruthy()

    await act(async () => {
      fireEvent.click(screen.getByTestId('send-feedback-send'))
    })
    await waitFor(() => expect(posts('product-feedback/send')).toHaveLength(1))
    expect(posts('product-feedback/send')[0]).toEqual({
      category: 'bug',
      text: 'The Wiki tab froze.',
      client: 'desktop',
      k2Version: '0.46.11-test',
      locale: navigator.language,
      diagnostics: { draftId: 'pfd_1', drop: ['log-tail'], edited: {} },
    })
    expect(posts('product-feedback/diagnostics')).toHaveLength(1)
    await waitFor(() => expect(useSendFeedbackStore.getState().tab).toBe('sent'))
  })

  it('starts with the ask-your-agent hint, and the picker is Bug, Idea, Other (no Praise)', async () => {
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(screen.getByTestId('send-feedback-ask-agent').textContent).toBe(
      'Or ask your agent: in its chat, say \u201cSend this issue as feedback to K2\u201d and it sends the feedback to us itself, with k2 send-feedback.',
    ))
    const picker = screen.getByTestId('send-feedback-category')
    expect(Array.from(picker.querySelectorAll('button')).map((b) => b.textContent)).toEqual(['Bug', 'Idea', 'Other'])
  })

  it('no ask-your-agent hint while the owner keeps agents off', async () => {
    h.settings = { ...CAN_SEND, agents: false }
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(h.calls.some((c) => c.route === 'product-feedback/settings')).toBe(true))
    expect(screen.queryByTestId('send-feedback-ask-agent')).toBeNull()
  })

  it('without the tick, the send carries no diagnostics', async () => {
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(h.calls.some((c) => c.route === 'product-feedback/settings')).toBe(true))
    fireEvent.change(screen.getByTestId('send-feedback-text'), { target: { value: 'An idea' } })
    await act(async () => {
      fireEvent.click(screen.getByTestId('send-feedback-send'))
    })
    await waitFor(() => expect(posts('product-feedback/send')).toHaveLength(1))
    expect((posts('product-feedback/send')[0] as Record<string, unknown>).diagnostics).toBeUndefined()
    expect(posts('product-feedback/diagnostics')).toEqual([])
  })

  it('a server that can\'t send says why and offers Copy as text', async () => {
    // A daemon before 0.47.6 answered canSend: false for no Connect pairing.
    h.settings = { ...CAN_SEND, canSend: false, why: 'needs_connect', message: "This server isn't paired with K2 Connect." }
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(screen.getByTestId('send-feedback-unavailable').textContent).toContain("isn't paired with K2 Connect"))
    expect(screen.getByTestId('send-feedback-unavailable').textContent).toContain('hello@alakazamlabs.com')
    fireEvent.change(screen.getByTestId('send-feedback-text'), { target: { value: 'kept' } })
    expect((screen.getByTestId('send-feedback-send') as HTMLButtonElement).disabled).toBe(true)
    expect((screen.getByTestId('send-feedback-copy') as HTMLButtonElement).disabled).toBe(false)
  })

  it('a server not paired with Connect still sends: it is saved and waits, and says so', async () => {
    h.settings = {
      ...CAN_SEND,
      canSend: true,
      why: 'needs_connect',
      message: "This server isn't paired with K2 Connect yet, so it can't prove which server it is. Your feedback is saved here and is sent once this server is paired (k2 connect status).",
    }
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(screen.getByTestId('send-feedback-service').textContent).toContain('saved here and is sent once'))
    expect(screen.queryByTestId('send-feedback-unavailable')).toBeNull()
    fireEvent.change(screen.getByTestId('send-feedback-text'), { target: { value: 'from an unpaired server' } })
    expect((screen.getByTestId('send-feedback-send') as HTMLButtonElement).disabled).toBe(false)
    h.sendReply = {
      id: 'pf_0123456789012345678901',
      state: 'queued',
      held: 'needs_connect',
      message: 'Your feedback is saved here and is sent once this server is paired.',
    }
    await act(async () => {
      fireEvent.click(screen.getByTestId('send-feedback-send'))
    })
    // The dialog shows the Sent tab after a send; the note is on Send.
    await waitFor(() => expect(useSendFeedbackStore.getState().tab).toBe('sent'))
    act(() => useSendFeedbackStore.setState({ tab: 'send' }))
    await waitFor(() => expect(screen.getByTestId('send-feedback-thanks').textContent).toContain('sent once this server is paired'))
  })

  it('the service not reachable yet is said plainly', async () => {
    h.settings = { ...CAN_SEND, service: { state: 'unreachable', message: "K2's feedback service isn't reachable yet. Your feedback is saved on this server and sends when it is." } }
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(screen.getByTestId('send-feedback-service').textContent).toContain("isn't reachable yet"))
    expect((screen.getByTestId('send-feedback-send') as HTMLButtonElement).disabled).toBe(true)
    fireEvent.change(screen.getByTestId('send-feedback-text'), { target: { value: 'still saved' } })
    expect((screen.getByTestId('send-feedback-send') as HTMLButtonElement).disabled).toBe(false)
  })

  it('a remembered choice starts ticked and collects at once', async () => {
    h.settings = { ...CAN_SEND, rememberDiagnostics: true }
    render(<SendFeedbackDialog />)
    await waitFor(() => expect((screen.getByTestId('send-feedback-diagnostics') as HTMLInputElement).checked).toBe(true))
    await waitFor(() => expect(posts('product-feedback/diagnostics')).toHaveLength(1))
  })

  it('the Sent tab shows each row and refetches on the event', async () => {
    h.items = [
      { id: 'pf_a', createdAt: 1, category: 'bug', text: 'first', state: 'queued', mine: true, errorMessage: "K2's feedback service isn't reachable yet." },
      { id: 'pf_b', createdAt: 2, category: 'idea', text: 'second', state: 'failed', mine: true },
    ]
    useSendFeedbackStore.setState({ tab: 'sent' })
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(screen.getAllByTestId('send-feedback-row')).toHaveLength(2))
    const rows = screen.getAllByTestId('send-feedback-row')
    expect(rows.map((r) => r.getAttribute('data-state'))).toEqual(['queued', 'failed'])
    expect(rows[0].textContent).toContain("isn't reachable yet")
    expect(rows[1].textContent).toContain('Retry')
    const lists = h.calls.filter((c) => c.route === 'product-feedback/list').length
    h.items = [{ id: 'pf_a', createdAt: 1, category: 'bug', text: 'first', state: 'sent', mine: true }]
    await act(async () => {
      h.statusHandler?.({ kind: 'product_feedback_status', id: 'pf_a', state: 'sent', error: null })
    })
    await waitFor(() => expect(h.calls.filter((c) => c.route === 'product-feedback/list').length).toBe(lists + 1))
    await waitFor(() => expect(screen.getAllByTestId('send-feedback-row')[0].getAttribute('data-state')).toBe('sent'))
  })
})

const TICKET = 't-1'
function ticket(over: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    ticketId: TICKET,
    clientId: 'pf_a',
    status: 'fixed',
    statusLine: 'Fixed in 0.46.21',
    closed: true,
    canReply: false,
    unread: 1,
    feedback: { id: 'pf_a', category: 'bug', text: 'first', createdAt: 1 },
    replies: [
      { replyId: 'r-1', kind: 'reply', createdAt: 10, author: 'Ada', text: 'Looking into it.', status: 'received', unread: false },
      {
        replyId: 'r-2',
        kind: 'reply',
        createdAt: 20,
        author: 'Staff',
        text: 'Fixed, notes at https://k2.dev/notes. Not http://plain.test or javascript:alert(1).',
        status: 'fixed',
        statusLine: 'Fixed in 0.46.21',
        unread: true,
      },
    ],
    answers: [],
    ...over,
  }
}

describe('the makers\' news in the Sent tab', () => {
  it('shows them under their row with the status, links https only, and marks the shown ones read', async () => {
    h.items = [{ id: 'pf_a', createdAt: 1, category: 'bug', text: 'first', state: 'sent', mine: true }]
    h.replies = { tickets: [ticket()], unread: 1 }
    useSendFeedbackStore.setState({ tab: 'sent' })
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(screen.getAllByTestId('send-feedback-reply')).toHaveLength(2))
    const row = screen.getByTestId('send-feedback-row')
    expect(row.querySelector('[data-testid="send-feedback-replies"]')?.getAttribute('data-ticket')).toBe(TICKET)
    expect(screen.getByTestId('send-feedback-ticket-status').textContent).toBe('Fixed in 0.46.21')
    // Only the https link is a link.
    const links = Array.from(row.querySelectorAll('a'))
    expect(links.map((a) => a.getAttribute('href'))).toEqual(['https://k2.dev/notes'])
    expect(screen.getAllByTestId('send-feedback-reply-text')[1].textContent).toBe(
      'Fixed, notes at https://k2.dev/notes. Not http://plain.test or javascript:alert(1).',
    )
    fireEvent.click(links[0])
    expect(vi.mocked(openExternalLink)).toHaveBeenCalledWith('https://k2.dev/notes')
    // Shown is read: one POST naming the unread one; it stays marked new here.
    await waitFor(() => expect(posts('product-feedback/replies/read')).toEqual([{ replyIds: ['r-2'] }]))
    await waitFor(() => expect(useFeedbackRepliesStore.getState().unread).toBe(0))
    const replies = screen.getAllByTestId('send-feedback-reply')
    expect(replies.map((r) => r.getAttribute('data-new'))).toEqual(['false', 'true'])
    // Closed: Still happening once, under the report; no reply box.
    expect(screen.getAllByTestId('send-feedback-still-happening')).toHaveLength(1)
    expect(row.querySelector('[data-testid="send-feedback-replies"] [data-testid="send-feedback-still-happening"]')).toBeTruthy()
    expect(screen.queryByTestId('send-feedback-reply-box')).toBeNull()
  })

  it('a status change and this server\'s answers show in time order, each answer with its state', async () => {
    h.items = [{ id: 'pf_a', createdAt: 1, category: 'bug', text: 'first', state: 'sent', mine: true }]
    h.replies = {
      tickets: [
        ticket({
          status: 'need_more_info',
          statusLine: 'Needs more from you',
          closed: false,
          canReply: true,
          replies: [
            { replyId: 'r-1', kind: 'reply', createdAt: 10, author: 'Staff', text: 'Which version?', status: 'need_more_info', unread: false },
            { replyId: 'r-s', kind: 'status', createdAt: 40, status: 'planned', statusLine: 'Planned for 0.47.0', unread: false },
          ],
          answers: [
            { messageId: 'pfm_1', createdAt: 20, text: '0.46.20', state: 'sent' },
            { messageId: 'pfm_2', createdAt: 30, text: 'and on Linux', state: 'queued', errorMessage: "the service isn't reachable yet" },
          ],
        }),
      ],
      unread: 0,
    }
    useSendFeedbackStore.setState({ tab: 'sent' })
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(screen.getAllByTestId('send-feedback-answer')).toHaveLength(2))
    const box = screen.getByTestId('send-feedback-replies')
    const order = Array.from(box.querySelectorAll('[data-testid]'))
      .map((e) => e.getAttribute('data-testid'))
      .filter((t) => t === 'send-feedback-reply' || t === 'send-feedback-answer' || t === 'send-feedback-status-change')
    expect(order).toEqual(['send-feedback-reply', 'send-feedback-answer', 'send-feedback-answer', 'send-feedback-status-change'])
    expect(screen.getByTestId('send-feedback-status-change').textContent).toContain('Status: Planned for 0.47.0')
    const answers = screen.getAllByTestId('send-feedback-answer')
    expect(answers.map((a) => a.getAttribute('data-state'))).toEqual(['sent', 'queued'])
    expect(answers[1].textContent).toContain("waiting: the service isn't reachable yet")
    expect(screen.queryByTestId('send-feedback-still-happening')).toBeNull()
  })

  it('the reply box answers an open report and shows the answer', async () => {
    h.items = [{ id: 'pf_a', createdAt: 1, category: 'bug', text: 'first', state: 'sent', mine: true }]
    h.replies = {
      tickets: [ticket({ status: 'need_more_info', statusLine: 'Needs more from you', closed: false, canReply: true, unread: 0 })],
      unread: 0,
    }
    useSendFeedbackStore.setState({ tab: 'sent' })
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(screen.getByTestId('send-feedback-reply-box')).toBeTruthy())
    const send = screen.getByTestId('send-feedback-reply-send') as HTMLButtonElement
    expect(send.disabled).toBe(true)
    fireEvent.change(screen.getByTestId('send-feedback-reply-input'), { target: { value: '0.46.20 on macOS' } })
    expect(send.disabled).toBe(false)
    await act(async () => {
      fireEvent.click(send)
    })
    await waitFor(() => expect(posts('product-feedback/reply')).toEqual([{ id: 'pf_a', text: '0.46.20 on macOS' }]))
    await waitFor(() => expect(screen.getAllByTestId('send-feedback-answer')).toHaveLength(1))
    expect(screen.getByTestId('send-feedback-answer').textContent).toContain('0.46.20 on macOS')
    expect((screen.getByTestId('send-feedback-reply-input') as HTMLTextAreaElement).value).toBe('')
  })

  it('says so when the makers blocked this server (it stopped asking)', async () => {
    h.replies = { tickets: [], unread: 0, fetch: { blocked: true, message: 'They blocked this server. Write to them.' } }
    useSendFeedbackStore.setState({ tab: 'sent' })
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(screen.getByTestId('send-feedback-blocked').textContent).toBe('They blocked this server. Write to them.'))
  })

  it('the tab says how many are new, and nothing is marked read on the Send tab', async () => {
    h.replies = { tickets: [ticket()], unread: 1 }
    render(<SendFeedbackDialog />)
    await waitFor(() =>
      expect(Array.from(screen.getByTestId('send-feedback-tabs').querySelectorAll('button')).map((b) => b.textContent)).toEqual([
        'Send',
        'Sent (1)',
      ]),
    )
    expect(posts('product-feedback/replies/read')).toEqual([])
  })

  it('Still happening sends a new feedback that follows the ticket', async () => {
    h.items = [{ id: 'pf_a', createdAt: 1, category: 'bug', text: 'first', state: 'sent', mine: true }]
    h.replies = { tickets: [ticket()], unread: 1 }
    useSendFeedbackStore.setState({ tab: 'sent' })
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(screen.getByTestId('send-feedback-still-happening')).toBeTruthy())
    fireEvent.click(screen.getByTestId('send-feedback-still-happening'))
    expect(useSendFeedbackStore.getState().tab).toBe('send')
    await waitFor(() => expect(screen.getByTestId('send-feedback-follows').textContent).toContain('closed (fixed in 0.46.21)'))
    fireEvent.change(screen.getByTestId('send-feedback-text'), { target: { value: 'It froze again today.' } })
    await act(async () => {
      fireEvent.click(screen.getByTestId('send-feedback-send'))
    })
    await waitFor(() => expect(posts('product-feedback/send')).toHaveLength(1))
    expect(posts('product-feedback/send')[0]).toMatchObject({ text: 'It froze again today.', follows: TICKET })
  })

  it('"Send it as new feedback instead" drops the link', async () => {
    h.items = [{ id: 'pf_a', createdAt: 1, category: 'bug', text: 'first', state: 'sent', mine: true }]
    h.replies = { tickets: [ticket()], unread: 0 }
    useSendFeedbackStore.setState({ tab: 'sent' })
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(screen.getByTestId('send-feedback-still-happening')).toBeTruthy())
    fireEvent.click(screen.getByTestId('send-feedback-still-happening'))
    await waitFor(() => expect(screen.getByTestId('send-feedback-follows-clear')).toBeTruthy())
    fireEvent.click(screen.getByTestId('send-feedback-follows-clear'))
    expect(screen.queryByTestId('send-feedback-follows')).toBeNull()
    fireEvent.change(screen.getByTestId('send-feedback-text'), { target: { value: 'unrelated' } })
    await act(async () => {
      fireEvent.click(screen.getByTestId('send-feedback-send'))
    })
    await waitFor(() => expect(posts('product-feedback/send')).toHaveLength(1))
    expect((posts('product-feedback/send')[0] as Record<string, unknown>).follows).toBeUndefined()
  })

  it('a reply whose feedback this server no longer lists is shown on its own', async () => {
    h.items = []
    h.replies = { tickets: [ticket({ clientId: 'pf_gone', feedback: null, closed: false, status: 'planned', statusLine: 'Planned for 0.47.0' })], unread: 1 }
    useSendFeedbackStore.setState({ tab: 'sent' })
    render(<SendFeedbackDialog />)
    await waitFor(() => expect(screen.getByTestId('send-feedback-ticket')).toBeTruthy())
    expect(screen.getByTestId('send-feedback-ticket').textContent).toContain('Feedback sent from this server earlier')
    expect(screen.getByTestId('send-feedback-ticket-status').textContent).toBe('Planned for 0.47.0')
    expect(screen.queryByTestId('send-feedback-still-happening')).toBeNull()
  })

  it('the button counts unread replies, asks the server to fetch on the first read, and opens the Sent tab', async () => {
    useSendFeedbackStore.setState({ open: false, tab: 'send' })
    h.replies = { tickets: [ticket(), ticket({ ticketId: 't-2', clientId: 'pf_b' })], unread: 2 }
    render(<SendFeedbackButton />)
    await waitFor(() => expect(screen.getByTestId('send-feedback-badge').textContent).toBe('2'))
    const first = h.calls.find((c) => c.route === 'product-feedback/replies')
    expect(first?.body).toEqual({ open: '1' })
    const b = screen.getByTestId('send-feedback-button')
    expect(b.getAttribute('aria-label')).toBe('Send feedback to K2 (2 new replies)')
    fireEvent.click(b)
    expect(useSendFeedbackStore.getState()).toMatchObject({ open: true, tab: 'sent' })
    // A reply arrives: the event reads the count again (no open=1 this time).
    h.replies = { tickets: [ticket(), ticket({ ticketId: 't-2', clientId: 'pf_b' }), ticket({ ticketId: 't-3', clientId: 'pf_c' })], unread: 3 }
    await act(async () => {
      h.statusHandler?.({ kind: 'product_feedback_status', id: 'pf_c', state: 'sent', error: null })
    })
    await waitFor(() => expect(screen.getByTestId('send-feedback-badge').textContent).toBe('3'))
    const reads = h.calls.filter((c) => c.route === 'product-feedback/replies')
    expect(reads[reads.length - 1].body).toEqual({})
  })

  it('no badge with nothing unread', async () => {
    useSendFeedbackStore.setState({ open: false })
    h.replies = { tickets: [ticket({ replies: [{ replyId: 'r', kind: 'reply', createdAt: 1, author: 'a', text: 'x', status: 'received', unread: false }] })], unread: 0 }
    render(<SendFeedbackButton />)
    await waitFor(() => expect(h.calls.some((c) => c.route === 'product-feedback/replies')).toBe(true))
    expect(screen.queryByTestId('send-feedback-badge')).toBeNull()
    expect(screen.getByRole('button', { name: 'Send feedback to K2' })).toBeTruthy()
  })
})
