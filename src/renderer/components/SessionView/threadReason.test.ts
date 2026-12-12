import { describe, expect, it } from 'vitest'
import { DaemonHttpError } from '@/lib/daemon-http-error'
import { THREAD_POST_WORDS, THREAD_READ_WORDS, THREAD_REASONS, threadReasonGiven, threadReasonOf } from './threadReason'
import { postRefusalWords } from './overlayThread'

const refusal = (status: number, details: Record<string, unknown> | null) =>
  new DaemonHttpError('raw server words', status, typeof details?.code === 'string' ? details.code : null, details)

describe('threadReasonOf (thread-reasons-v1)', () => {
  it('takes the server’s key when it is one of the list', () => {
    expect(threadReasonOf(refusal(500, { code: 'store', reason: 'server_problem' }))).toBe('server_problem')
    expect(threadReasonOf(refusal(409, { code: 'imported_read_only', reason: 'read_only' }))).toBe('read_only')
    expect(threadReasonGiven(refusal(403, { code: 'x', reason: 'not_allowed' }))).toBe('not_allowed')
  })

  it('places an older server’s refusal by its status, and a key it doesn’t know the same way', () => {
    expect(threadReasonOf(refusal(404, null))).toBe('not_found')
    expect(threadReasonOf(refusal(403, { code: 'skin_room' }))).toBe('not_allowed')
    expect(threadReasonOf(refusal(503, null))).toBe('busy')
    expect(threadReasonOf(refusal(500, { reason: 'something_new' }))).toBe('server_problem')
    expect(threadReasonOf(refusal(400, null))).toBe('not_accepted')
    expect(threadReasonGiven(refusal(500, null))).toBeNull()
  })

  it('no answer at all is offline', () => {
    expect(threadReasonOf(new TypeError('Failed to fetch'))).toBe('offline')
  })

  it('every key has words for a read and a post, and none is a raw error', () => {
    for (const r of THREAD_REASONS) {
      expect(THREAD_READ_WORDS[r]).toMatch(/\.$/)
      expect(THREAD_POST_WORDS[r]).toMatch(/^Not sent/)
    }
  })

  it('a refused post is worded only when the server said why', () => {
    expect(postRefusalWords(refusal(403, { code: 'forbidden', reason: 'not_allowed' }))).toBe(THREAD_POST_WORDS.not_allowed)
    expect(postRefusalWords(refusal(403, { code: 'forbidden' }))).toBeNull()
  })
})
