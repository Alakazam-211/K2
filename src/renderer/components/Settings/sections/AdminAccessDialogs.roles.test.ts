import { describe, expect, it } from 'vitest'
import { ROLE_HELP } from './AdminAccessDialogs'

describe('role help (the add form and the role menu)', () => {
  // 0.46.19 (Steward): Members read every job's command line and logs, so
  // the role says so where people pick it.
  it('a Member sees job logs', () => {
    expect(ROLE_HELP.member).toBe('Can use the workspaces and agents on this server, and see job logs. Can’t change who signs in. Give this role only to people you’d trust with the server.')
  })
})
