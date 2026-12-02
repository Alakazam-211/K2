// The email approval card (send_confirm, 0.46.20): the owner's draft view
// carries the draft's hash (`choice.general.draftSha256`), the client keeps
// it, and an answer sends it back as `draftSha256` (the proof Approve and
// send needs). A stub view carries none, and nothing is sent.

import { describe, expect, it } from 'vitest'
import { threadAnswerBody, threadItemsFromSnapshot } from './overlayThread'

function cardDoc(general: Record<string, unknown>) {
  return {
    id: 'card-1',
    kind: 'choice',
    from: 'billing',
    to: 'billing',
    created_at: 1_761_060_000,
    via: 'card',
    choice: {
      prompt: 'An email from billing is waiting for approval (to 1 recipient, subject hidden).',
      options: [{ label: 'Approve and send' }, { label: 'Deny' }],
      allow_custom: false,
      status: 'pending',
      general,
    },
  }
}

function itemOf(doc: unknown) {
  return threadItemsFromSnapshot({ conversation_id: 'c', items: [{ collection: 'thread', seq: 7, id: 'card-1', doc }] }).items[0]
}

describe('the email card draft hash', () => {
  it('keeps the draft view’s hash and sends it back with the answer', () => {
    const item = itemOf(cardDoc({ kind: 'send_confirm', message: 'out_1', draftSha256: 'ab'.repeat(32) }))
    expect(item.doc.choice?.general).toEqual({ kind: 'send_confirm', draftSha256: 'ab'.repeat(32) })
    const body = threadAnswerBody('billing', 'card-1', { answer: 'Approve and send', draftSha256: item.doc.choice?.general?.draftSha256 })
    expect(body.draftSha256).toBe('ab'.repeat(32))
  })

  it('a stub view carries no hash, and none is sent', () => {
    const item = itemOf(cardDoc({ kind: 'send_confirm', message: 'out_1' }))
    expect(item.doc.choice?.general).toEqual({ kind: 'send_confirm' })
    const body = threadAnswerBody('billing', 'card-1', { answer: 'Deny' })
    expect('draftSha256' in body).toBe(false)
  })
})
