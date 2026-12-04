// The workspace tour's first agent: the lead agent when its row is listed,
// else the first row.

import { describe, expect, it } from 'vitest'
import type { FirstRunDoc } from '@/stores/first-run'
import { leadAgentOf, tourAgentRowId } from './first-agent'

const doc = (patch: Partial<FirstRunDoc>): FirstRunDoc => ({
  enabled: true,
  hidden: false,
  finished: false,
  rows: [],
  offer: null,
  kessel: null,
  kesselDefaults: null,
  ...patch,
})

describe('the first agent', () => {
  it('the lead agent’s row when it is listed, else the first row', () => {
    expect(tourAgentRowId(['a', 'lead', 'b'], 'lead')).toBe('lead')
    expect(tourAgentRowId(['a', 'b'], 'lead')).toBe('a')
    expect(tourAgentRowId(['a', 'b'], null)).toBe('a')
    expect(tourAgentRowId([], 'lead')).toBeNull()
  })

  it('reads the lead agent from the live seat, else the seat the switch-off status still sends', () => {
    expect(leadAgentOf(null)).toBeNull()
    expect(leadAgentOf(doc({}))).toBeNull()
    expect(leadAgentOf(doc({ kessel: { workspaceId: 'w1', name: 'Kay', path: '/x' } }))).toEqual({ id: 'w1', name: 'Kay' })
    expect(leadAgentOf(doc({ kesselSeat: { exists: true, workspaceId: 'w2', name: 'Kay' } }))).toEqual({ id: 'w2', name: 'Kay' })
    expect(leadAgentOf(doc({ kesselSeat: { exists: false, workspaceId: null, name: null } }))).toBeNull()
  })
})
