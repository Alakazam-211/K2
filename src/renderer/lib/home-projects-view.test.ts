// Home Projects' pure pieces (lib/home-projects-view.ts): what an Added row
// shows per server state, labels as plain text, the picker's words and the
// reorder maths.

import { describe, it, expect } from 'vitest'
import {
  addProjectsButtonText,
  addedRowView,
  dropIndex,
  moveItem,
  movedAnnouncement,
  pickerNote,
  pickerServerWord,
  plainLabel,
  type ProjectServerRead,
} from './home-projects-view'
import type { ProjectGroup } from '@/components/Projects/projects-api'

function group(id: string, name: string): ProjectGroup {
  return { id, name, pocWorkspaceId: null, pinned: false, color: null, sortOrder: 0, createdAt: 1, updatedAt: 1, memberCount: 3 }
}

function read(state: ProjectServerRead['state'], groups: ProjectGroup[] | null): ProjectServerRead {
  return { hostKey: 'b.example', label: 'studio', state, detail: null, groups, counts: { g1: { unread: 2, waiting: 1, muted: false } }, fetchedAt: 1 }
}

const P = { address: 'g1::b.example', label: 'Launch film' }

describe('an Added row', () => {
  it('live: the server’s name and its counts', () => {
    expect(addedRowView(P, read('live', [group('g1', 'Launch film')]))).toMatchObject({
      name: 'Launch film',
      state: 'live',
      renamed: false,
      counts: { unread: 2, waiting: 1 },
    })
  })

  it('renamed on its server: the server’s name, marked renamed', () => {
    expect(addedRowView(P, read('live', [group('g1', 'Launch')]))).toMatchObject({ name: 'Launch', renamed: true })
  })

  it('its server lists no such project: removed, the saved label, no counts', () => {
    expect(addedRowView(P, read('live', [group('g2', 'Other')]))).toMatchObject({ name: 'Launch film', state: 'removed', counts: null })
  })

  it('its server didn’t answer: its last list’s name, offline, no counts', () => {
    expect(addedRowView(P, read('offline', [group('g1', 'Launch film')]))).toMatchObject({ state: 'offline', counts: null })
    expect(addedRowView(P, read('offline', null))).toMatchObject({ name: 'Launch film', state: 'offline', counts: null })
  })

  it('before any read: checking, the saved label', () => {
    expect(addedRowView(P, undefined)).toMatchObject({ name: 'Launch film', state: 'checking' })
  })

  it('an address that doesn’t parse is no row', () => {
    expect(addedRowView({ address: 'g1::https://u:t@h/', label: 'x' }, undefined)).toBeNull()
  })
})

describe('labels are plain text', () => {
  it('control and direction-override characters are taken out', () => {
    expect(plainLabel('Launch‮mlif‬ film\u0007')).toBe('Launchmlif film')
    expect(plainLabel('  ⁦x⁩  ')).toBe('x')
    // The Arabic letter mark and the line and paragraph separators too.
    expect(plainLabel('a\u061cb\u2028c\u2029d')).toBe('abcd')
  })

  it('a label that is only such characters falls back to the project id', () => {
    expect(addedRowView({ address: 'g1::b.example', label: '‮‏' }, undefined)?.name).toBe('g1')
  })
})

describe('the Add picker’s words', () => {
  it('per server state', () => {
    expect(pickerServerWord(undefined)).toBe('Checking…')
    expect(pickerServerWord(read('live', [group('g1', 'a')]))).toBe('1 project')
    expect(pickerServerWord(read('live', [group('g1', 'a'), group('g2', 'b')]))).toBe('2 projects')
    expect(pickerServerWord(read('offline', null))).toBe('Offline')
    expect(pickerServerWord(read('sign-in', null))).toBe('Sign in')
    expect(pickerServerWord(read('no-access', null))).toBe('No access')
    expect(pickerServerWord(read('update-needed', null))).toBe('Needs an update')
  })

  it('the note for a server that can’t list, with its action', () => {
    expect(pickerNote(read('live', []), 'lab')).toBeNull()
    expect(pickerNote(read('offline', null), 'lab')).toMatchObject({ lead: 'lab didn’t answer.', action: 'retry' })
    expect(pickerNote(read('sign-in', null), 'lab')).toMatchObject({ lead: 'Sign in to lab', action: 'sign-in' })
    expect(pickerNote(read('no-access', null), 'lab')?.rest).toBe('Your login on lab can’t see projects.')
    expect(pickerNote(read('update-needed', null), 'lab')).toMatchObject({ lead: 'Update lab', action: null })
  })

  it('the Add button', () => {
    expect([addProjectsButtonText(0), addProjectsButtonText(1), addProjectsButtonText(3)]).toEqual(['Add', 'Add 1 project', 'Add 3 projects'])
  })
})

describe('reorder', () => {
  it('the announcement', () => {
    expect(movedAnnouncement('Launch film', 1, 3)).toBe('Launch film moved to 2 of 3')
  })

  it('a drop lands at the slot the pointer passes', () => {
    const mids = [10, 30, 50]
    expect(dropIndex(mids, 0, 35)).toBe(1)
    expect(dropIndex(mids, 0, 60)).toBe(2)
    expect(dropIndex(mids, 2, 5)).toBe(0)
    expect(dropIndex(mids, 1, 30)).toBe(1)
  })

  it('moveItem', () => {
    expect(moveItem(['a', 'b', 'c'], 0, 2)).toEqual(['b', 'c', 'a'])
    expect(moveItem(['a', 'b', 'c'], 2, 0)).toEqual(['c', 'a', 'b'])
    expect(moveItem(['a'], 3, 0)).toEqual(['a'])
  })
})
