import { beforeEach, describe, expect, it, vi } from 'vitest'
import type { ServerScope } from '@/kessel/server-scope'

const h = vi.hoisted(() => ({
  calls: [] as Array<{ method: string; route: string; arg?: unknown }>,
  answer: null as unknown,
}))

vi.mock('@/lib/daemon-cli', () => ({
  daemonCliGet: vi.fn(async (_scope: unknown, route: string, params?: unknown) => {
    h.calls.push({ method: 'GET', route, arg: params })
    return h.answer
  }),
  daemonCliPost: vi.fn(async (_scope: unknown, route: string, body?: unknown) => {
    h.calls.push({ method: 'POST', route, arg: body })
    return h.answer
  }),
}))

import {
  CLOSED_STATUSES,
  CONTACT_ADDRESS,
  PRODUCT_FEEDBACK_REPLIES_FEATURE,
  PRODUCT_FEEDBACK_SCREENSHOT_FEATURE,
  fetchReplies,
  linkify,
  markRepliesRead,
  parseReplies,
  ticketChip,
  feedbackAsText,
  fetchScreenshotDraft,
  fetchSentScreenshot,
  forgetScreenshot,
  onlyDeletesLines,
  parseItem,
  parseSettings,
  refusalMessage,
  sendFeedback,
  sendReply,
  statusLine,
  stateChip,
  uploadScreenshot,
  utf8Bytes,
} from './product-feedback'

describe('product-feedback client', () => {
  it('parses the settings answer defensively', () => {
    const s = parseSettings({
      enabled: true,
      agents: false,
      agentDiagnostics: false,
      rememberDiagnostics: null,
      canEdit: true,
      canSend: false,
      why: 'needs_connect',
      message: 'pair first',
      endpoint: 'https://feedback.akzm.k2.dev',
      pending: 2,
      service: { state: 'unreachable', message: "K2's feedback service isn't reachable yet." },
    })
    expect(s).toEqual({
      enabled: true,
      agents: false,
      agentDiagnostics: false,
      agentReports: null,
      rememberDiagnostics: null,
      canEdit: true,
      canSend: false,
      why: 'needs_connect',
      message: 'pair first',
      endpoint: 'https://feedback.akzm.k2.dev',
      pending: 2,
      service: { state: 'unreachable', message: "K2's feedback service isn't reachable yet." },
    })
    expect(parseSettings(null).canSend).toBe(false)
    expect(parseSettings({ service: { state: 'weird' } }).service.state).toBe('unknown')
  })

  it('parses a row and drops one without an id', () => {
    expect(parseItem({ text: 'x' })).toBeNull()
    const it = parseItem({ id: 'pf_1', state: 'refused', category: 'nope', senderKind: 'agent', diagnostics: [{ id: 'versions', title: 'Versions', text: 'Daemon: 1' }] })
    expect(it?.state).toBe('refused')
    expect(it?.category).toBe('other')
    expect(it?.senderKind).toBe('agent')
    expect(it?.diagnostics).toEqual([{ id: 'versions', title: 'Versions', text: 'Daemon: 1' }])
  })

  it('reads the refusal message from the body, else the error', () => {
    const err = Object.assign(new Error('needs_connect'), { body: { error: 'needs_connect', message: 'This server is not paired.' } })
    expect(refusalMessage(err)).toBe('This server is not paired.')
    expect(refusalMessage(new Error('boom'))).toBe('boom')
  })

  it('copy as text addresses Alakazam and keeps the text', () => {
    const t = feedbackAsText({ category: 'bug', text: '  the tab froze \n', k2Version: '0.46.11' })
    expect(t).toBe(`To: ${CONTACT_ADDRESS}\nFeedback about K2 (bug)\nK2 0.46.11\n\nthe tab froze`)
  })

  it('an edit may only delete lines', () => {
    expect(onlyDeletesLines('a\nb\nc', 'a\nc')).toBe(true)
    expect(onlyDeletesLines('a\nb\nc', 'a\nb\nc')).toBe(true)
    expect(onlyDeletesLines('a\nb\nc', 'c\na')).toBe(false)
    expect(onlyDeletesLines('a\nb\nc', 'a\nx')).toBe(false)
  })

  it('state chips and byte counts', () => {
    expect(stateChip('failed')).toEqual({ label: 'Failed', tone: 'error' })
    expect(stateChip('sent').tone).toBe('ok')
    expect(utf8Bytes('é')).toBe(2)
  })
})

const scope = {} as ServerScope
const SHA = 'ab'.repeat(32)

describe('product-feedback screenshot client (prd-feedback-screenshot-v1)', () => {
  beforeEach(() => {
    h.calls = []
    h.answer = null
  })

  it('names the feature key the daemon lists', () => {
    expect(PRODUCT_FEEDBACK_SCREENSHOT_FEATURE).toBe('product-feedback-screenshot-v1')
  })

  it('uploads a window picture with how it was taken, a file without', async () => {
    h.answer = { ok: true, draftId: 'pfs_1', sha256: SHA, bytes: 1200, width: 320, height: 200, source: 'window', capture: 'page', expiresAt: 99 }
    const d = await uploadScreenshot(scope, { image: 'iVBOR', source: 'window', capture: 'page' })
    expect(d).toEqual({ draftId: 'pfs_1', sha256: SHA, bytes: 1200, width: 320, height: 200, source: 'window', capture: 'page', expiresAt: 99 })
    expect(h.calls).toEqual([{ method: 'POST', route: 'product-feedback/screenshot', arg: { image: 'iVBOR', source: 'window', capture: 'page' } }])
    h.calls = []
    h.answer = { draftId: 'pfs_2', sha256: SHA, source: 'file', capture: null }
    const f = await uploadScreenshot(scope, { image: 'iVBOR', source: 'file' })
    expect(f.capture).toBeNull()
    expect(h.calls[0].arg).toEqual({ image: 'iVBOR', source: 'file' })
  })

  it('refuses an answer without a draft id or a real hash', async () => {
    h.answer = { draftId: 'pfs_1', sha256: 'nope' }
    await expect(uploadScreenshot(scope, { image: 'x', source: 'file' })).rejects.toThrow('without the screenshot')
    h.answer = { sha256: SHA }
    await expect(uploadScreenshot(scope, { image: 'x', source: 'file' })).rejects.toThrow('without the screenshot')
  })

  it('reads back the stored bytes of a draft or a row', async () => {
    h.answer = { dataUrl: 'data:image/png;base64,iVBOR', sha256: SHA, bytes: 5, width: 2, height: 1, source: 'window', capture: 'webview' }
    const d = await fetchScreenshotDraft(scope, 'pfs_1')
    expect(d).toEqual({ dataUrl: 'data:image/png;base64,iVBOR', sha256: SHA, bytes: 5, width: 2, height: 1, source: 'window', capture: 'webview' })
    await fetchSentScreenshot(scope, 'pf_1')
    expect(h.calls).toEqual([
      { method: 'GET', route: 'product-feedback/screenshot', arg: { draftId: 'pfs_1' } },
      { method: 'GET', route: 'product-feedback/screenshot', arg: { id: 'pf_1' } },
    ])
    h.answer = { dataUrl: 'data:image/jpeg;base64,xx', sha256: SHA }
    await expect(fetchScreenshotDraft(scope, 'pfs_1')).rejects.toThrow('without the picture')
  })

  it('forgets a draft (Remove)', async () => {
    h.answer = { ok: true, draftId: 'pfs_1', forgotten: true }
    expect(await forgetScreenshot(scope, 'pfs_1')).toBe(true)
    expect(h.calls).toEqual([{ method: 'POST', route: 'product-feedback/screenshot/forget', arg: { draftId: 'pfs_1' } }])
    h.answer = { ok: true, forgotten: false }
    expect(await forgetScreenshot(scope, 'pfs_1')).toBe(false)
  })

  it('send carries the confirmed screenshot only when given', async () => {
    h.answer = { id: 'pf_1', state: 'queued' }
    const base = { category: 'bug' as const, text: 't', contactEmail: null, client: 'desktop' as const, k2Version: null, locale: null, diagnostics: null }
    await sendFeedback(scope, base)
    await sendFeedback(scope, { ...base, screenshot: null })
    await sendFeedback(scope, { ...base, screenshot: { draftId: 'pfs_1', sha256: SHA } })
    expect(h.calls.map((c) => (c.arg as Record<string, unknown>).screenshot)).toEqual([undefined, undefined, { draftId: 'pfs_1', sha256: SHA }])
  })

  it('a row says whether it has a screenshot and whether the server keeps it', () => {
    const plain = parseItem({ id: 'pf_1' })
    expect(plain?.hasScreenshot).toBe(false)
    expect(plain?.screenshot).toBeNull()
    const it = parseItem({ id: 'pf_2', hasScreenshot: true, screenshot: { bytes: 10, width: 3, height: 2, source: 'window', capture: 'page', onBox: false } })
    expect(it?.hasScreenshot).toBe(true)
    expect(it?.screenshot).toEqual({ bytes: 10, width: 3, height: 2, source: 'window', capture: 'page', onBox: false })
    expect(parseItem({ id: 'pf_3', screenshot: { source: 'weird', capture: 'native' } })?.screenshot).toEqual({ bytes: 0, width: 0, height: 0, source: 'file', capture: null, onBox: false })
  })
})

describe('the makers\' news (product-feedback-replies-v1)', () => {
  beforeEach(() => {
    h.calls = []
    h.answer = null
  })

  it('names the feature key the daemon lists', () => {
    expect(PRODUCT_FEEDBACK_REPLIES_FEATURE).toBe('product-feedback-replies-v1')
  })

  it('reads the answer defensively: messages, status changes and answers; unread from the replies', () => {
    const r = parseReplies({
      tickets: [
        {
          ticketId: 't-1',
          clientId: 'pf_1',
          status: 'fixed',
          statusLine: 'Fixed in 0.46.21',
          closed: true,
          canReply: false,
          unread: 99,
          feedback: { id: 'pf_1', category: 'weird', text: 'it broke', createdAt: 5 },
          replies: [
            { replyId: 'r-1', kind: 'reply', createdAt: 9, author: '', text: 'Which version?', status: 'need_more_info', unread: true },
            { replyId: '', text: 'no id' },
            { replyId: 'r-2', text: '' },
            { replyId: 'r-3', createdAt: 'x', text: 'ok', status: 'shipped', unread: 'yes' },
            { replyId: 'r-5', kind: 'status', createdAt: 12, author: 'x', text: 'x', status: 'fixed', version: '0.46.21', unread: true },
          ],
          answers: [
            { messageId: 'pfm_1', createdAt: 10, text: '0.46.20', state: 'sent' },
            { messageId: '', text: 'no id' },
            { messageId: 'pfm_2', createdAt: 11, text: 'more', state: 'weird', errorMessage: 'waiting' },
          ],
        },
        { ticketId: '', replies: [{ replyId: 'r', text: 'x' }] },
        { ticketId: 't-empty', replies: [] },
        { ticketId: 't-2', status: 'shipped', replies: [{ replyId: 'r-4', text: 'hi' }] },
        { ticketId: 't-3', status: null, canReply: true, replies: [], answers: [{ messageId: 'pfm_3', createdAt: 1, text: 'first', state: 'queued' }] },
        'junk',
      ],
    })
    expect(r.tickets.map((t) => t.ticketId)).toEqual(['t-1', 't-2', 't-3'])
    const t = r.tickets[0]
    expect(t.replies.map((x) => x.replyId)).toEqual(['r-1', 'r-3', 'r-5'])
    expect(t.replies[0]).toEqual({
      replyId: 'r-1',
      kind: 'reply',
      createdAt: 9,
      author: 'K2 team',
      text: 'Which version?',
      status: 'need_more_info',
      statusLine: 'Needs more from you',
      unread: true,
    })
    expect(t.replies[1]).toMatchObject({ kind: 'reply', createdAt: 0, status: 'unknown', unread: false })
    expect(t.replies[2]).toEqual({
      replyId: 'r-5',
      kind: 'status',
      createdAt: 12,
      author: '',
      text: '',
      status: 'fixed',
      statusLine: 'Fixed in 0.46.21',
      unread: true,
    })
    expect(t.answers).toEqual([
      { messageId: 'pfm_1', createdAt: 10, text: '0.46.20', state: 'sent', errorMessage: null },
      { messageId: 'pfm_2', createdAt: 11, text: 'more', state: 'queued', errorMessage: 'waiting' },
    ])
    expect(t).toMatchObject({ status: 'fixed', statusLine: 'Fixed in 0.46.21', closed: true, canReply: false, unread: 2 })
    expect(t.feedback).toEqual({ id: 'pf_1', category: 'other', text: 'it broke', createdAt: 5 })
    expect(r.tickets[1]).toMatchObject({ status: 'unknown', statusLine: 'Updated', closed: false, feedback: null, clientId: '' })
    expect(r.tickets[2]).toMatchObject({ status: null, statusLine: null, canReply: true, replies: [] })
    expect(r.unread).toBe(2)
    expect(parseReplies(null)).toEqual({ tickets: [], unread: 0, blockedMessage: null })
    expect(parseReplies({ tickets: [], fetch: { blocked: true, message: 'Blocked: write to us.' } }).blockedMessage).toBe('Blocked: write to us.')
    expect(parseReplies({ tickets: [], fetch: { blocked: false, message: 'x' } }).blockedMessage).toBeNull()
  })

  it('words and tones a status as the person reads it', () => {
    expect(statusLine('fixed', '0.46.21')).toBe('Fixed in 0.46.21')
    expect(statusLine('planned', null)).toBe('Planned')
    expect(statusLine('need_more_info')).toBe('Needs more from you')
    expect(ticketChip({ status: 'fixed', statusLine: 'Fixed in 0.46.21' })).toEqual({ label: 'Fixed in 0.46.21', tone: 'ok' })
    expect(ticketChip({ status: 'need_more_info', statusLine: null })).toEqual({ label: 'Needs more from you', tone: 'warn' })
    expect(ticketChip({ status: 'wont_fix', statusLine: 'Won’t fix' }).tone).toBe('muted')
    expect(ticketChip({ status: null, statusLine: null }).label).toBe('No answer yet')
    expect(CLOSED_STATUSES).toEqual(['fixed', 'wont_fix', 'duplicate'])
  })

  it('answers with exactly {id, text} and reads the message id back', async () => {
    h.answer = { ok: true, id: 'pf_1', messageId: 'pfm_9', state: 'queued' }
    await expect(sendReply(scope, 'pf_1', 'more detail')).resolves.toEqual({ messageId: 'pfm_9', state: 'queued' })
    expect(h.calls).toEqual([{ method: 'POST', route: 'product-feedback/reply', arg: { id: 'pf_1', text: 'more detail' } }])
    h.calls = []
    h.answer = { ok: true }
    await expect(sendReply(scope, 'pf_1', 'x')).rejects.toThrow('without a message id')
  })

  it('makes only https links with a host clickable, trailing punctuation left as text', () => {
    expect(linkify('See https://k2.dev/notes. Thanks!')).toEqual([
      { kind: 'text', text: 'See ' },
      { kind: 'link', text: 'https://k2.dev/notes', href: 'https://k2.dev/notes' },
      { kind: 'text', text: '. Thanks!' },
    ])
    for (const t of ['http://k2.dev', 'javascript:alert(1)', 'file:///etc/passwd', 'mailto:a@b.co', 'https://', 'k2.dev']) {
      expect(linkify(t).filter((p) => p.kind === 'link'), t).toEqual([])
      expect(linkify(t).map((p) => p.text).join(''), t).toBe(t)
    }
    expect(linkify('(https://a.test/x?y=1), https://b.test')).toEqual([
      { kind: 'text', text: '(' },
      { kind: 'link', text: 'https://a.test/x?y=1', href: 'https://a.test/x?y=1' },
      { kind: 'text', text: '), ' },
      { kind: 'link', text: 'https://b.test', href: 'https://b.test' },
    ])
    expect(linkify('<https://a.test">x')).toEqual([
      { kind: 'text', text: '<' },
      { kind: 'link', text: 'https://a.test', href: 'https://a.test' },
      { kind: 'text', text: '">x' },
    ])
    expect(linkify('')).toEqual([])
  })

  it('reads with open and unread only when asked, and marks read by id', async () => {
    h.answer = { tickets: [], unread: 0 }
    await fetchReplies(scope)
    await fetchReplies(scope, { open: true, unread: true })
    expect(h.calls).toEqual([
      { method: 'GET', route: 'product-feedback/replies', arg: {} },
      { method: 'GET', route: 'product-feedback/replies', arg: { open: '1', unread: '1' } },
    ])
    h.calls = []
    expect(await markRepliesRead(scope, [])).toBe(0)
    expect(h.calls).toEqual([])
    h.answer = { marked: 2, unread: 1 }
    expect(await markRepliesRead(scope, ['r-1', 'r-2'])).toBe(1)
    expect(h.calls).toEqual([{ method: 'POST', route: 'product-feedback/replies/read', arg: { replyIds: ['r-1', 'r-2'] } }])
  })

  it('send carries follows only when given', async () => {
    h.answer = { id: 'pf_1', state: 'queued' }
    const base = { category: 'bug' as const, text: 't', contactEmail: null, client: 'desktop' as const, k2Version: null, locale: null, diagnostics: null }
    await sendFeedback(scope, base)
    await sendFeedback(scope, { ...base, follows: null })
    await sendFeedback(scope, { ...base, follows: 't-1' })
    expect(h.calls.map((c) => (c.arg as Record<string, unknown>).follows)).toEqual([undefined, undefined, 't-1'])
  })
})
