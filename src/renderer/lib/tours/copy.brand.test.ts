// Tour copy names nothing by hand: no product or command name (K2, K5),
// no lead agent's name, no typed-out shortcut. The brand gate doesn't
// check the lead agent's name, so this test does, for every file of tour
// words. Names come from the brand modules; shortcuts from the person's
// bindings.

import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import { describe, expect, it } from 'vitest'
import { SERVER_AGENT_NAME } from '@/lib/brand'
import { LEAD_AGENT_NAME } from '@/lib/brand-copy'
import { INTERNAL_TOUR_COPY, TOUR_UI_COPY } from './copy'

/** The files that hold tour words. */
const COPY_FILES = ['copy.ts', 'tour-hello.ts', 'hello-agent.ts', 'tour-app.ts', 'tour-workspace.ts', 'tour-make-agent.ts']

const src = (f: string): string => readFileSync(join(__dirname, f), 'utf8')

describe('tour copy is brand-clean', () => {
  for (const f of COPY_FILES) {
    it(`${f}: no literal product or command name`, () => {
      expect(src(f)).not.toMatch(/\bK[25]\b/)
      expect(src(f)).not.toMatch(/\bk[25]\s+[a-z]/)
    })

    it(`${f}: no literal lead-agent name`, () => {
      const names = new Set(['Kessel', SERVER_AGENT_NAME, LEAD_AGENT_NAME].filter(Boolean))
      for (const name of names) expect(src(f)).not.toContain(name)
    })

    it(`${f}: no typed-out shortcut`, () => {
      expect(src(f)).not.toMatch(/[⌘⌃⌥⇧]|\b(Ctrl|Cmd|Alt|Super|Meta)\+/)
    })
  }

  it('the copy file reads names from the brand modules', () => {
    expect(src('copy.ts')).toMatch(/from '@\/lib\/brand'/)
  })

  it('the shortcut sentence takes the binding it is given, or none', () => {
    expect(INTERNAL_TOUR_COPY.settings('⌘,')).toMatch(/\(⌘,\)\.$/)
    expect(INTERNAL_TOUR_COPY.settings(null)).not.toMatch(/\(/)
  })

  it('click steps say what to click', () => {
    expect(INTERNAL_TOUR_COPY.agents).toMatch(/Open Agents to go on\.$/)
    expect(INTERNAL_TOUR_COPY.home).toMatch(/Open Chats to go on\.$/)
  })

  it('the callout’s own words', () => {
    expect(TOUR_UI_COPY).toMatchObject({ stop: 'Stop tour', back: 'Back', next: 'Next', done: 'Done' })
  })
})
