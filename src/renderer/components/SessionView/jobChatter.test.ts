/**
 * Job notices in Chatter (the owner, 12-07): the daemon writes a job's add,
 * secret share and removal to the Chatter collection (`via: job`), and a
 * failed run to the Thread. The client only filters by collection: the
 * Chat (Thread) view never shows the Chatter lines, the Chatter view never
 * shows the failure.
 */
import { describe, expect, it } from 'vitest'
import { PRODUCT_NAME } from '@/lib/brand'
import {
  applyChatterFrame,
  applyOverlayFrame,
  chatterItemsFromSnapshot,
  threadItemsFromSnapshot,
  type OverlayThreadItem,
} from './overlayThread'
import { chatterRow } from './ChatterOverlayPane'

const P = PRODUCT_NAME

function jobChatter(seq: number, body: string): OverlayThreadItem {
  const id = `jc${seq}`
  return {
    collection: 'chatter',
    seq,
    id,
    doc: { id, kind: 'chatter', from: P, to: '/w/sales', body, via: 'job', created_at: 1_700_000_000 + seq },
  }
}

const added = jobChatter(1, `${P}: job **collect** added by this workspace's agent: every 15m, runs \`true\` (timeout 10m).`)
const shared = jobChatter(2, `${P}: a secret was shared with job **collect** (env) by this workspace's agent.`)
const removed = jobChatter(3, `${P}: job **collect** removed by this workspace's agent.`)

const failed: OverlayThreadItem = {
  collection: 'thread',
  seq: 1,
  id: 'jf1',
  doc: {
    id: 'jf1',
    kind: 'text',
    from: 'k2',
    body: `${P}: job **nightly** failed (exit 3).`,
    via: 'k2-job',
    systemNotice: { kind: 'action', code: 'job.failed', subject: 'nightly' },
  },
}

describe('job notices: Chatter lines stay out of the Chat view', () => {
  it('a snapshot with job Chatter lines and a failure: the Thread view shows only the failure', () => {
    const raw = { conversation_id: 'c', items: [added, shared, failed, removed] }
    const thread = threadItemsFromSnapshot(raw)
    expect(thread.items.map((i) => i.id)).toEqual(['jf1'])
    const chatter = chatterItemsFromSnapshot(raw)
    expect(chatter.items.map((i) => i.id)).toEqual(['jc1', 'jc2', 'jc3'])
  })

  it('live frames: a job Chatter line never lands on the Thread view; a failure never in Chatter', () => {
    const onThread = applyOverlayFrame([failed], { collection: 'chatter', seq: 4, id: 'jc4', doc: removed.doc }, 1)
    expect(onThread).toEqual([failed])
    const inChatter = applyChatterFrame([added], { collection: 'thread', seq: 2, id: 'jf2', doc: failed.doc }, 1)
    expect(inChatter).toEqual([added])
    const more = applyChatterFrame([added], { collection: 'chatter', seq: 2, id: shared.id, doc: shared.doc }, 1)
    expect(more.map((i) => i.id)).toEqual(['jc1', 'jc2'])
  })

  it('a job Chatter line reads as from the product, never the workspace', () => {
    const row = chatterRow(added, '/w/sales')
    expect(row.author).toBe(P)
    expect(row.mine).toBe(false)
  })
})
