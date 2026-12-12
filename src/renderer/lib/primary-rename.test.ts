// The workspace's canonical session is called "Primary" in what people read
// (Sessions in the Thread). A scan of these renderer files' strings and JSX
// text: no "main chat" or "pinned chat". Comments, route names and flags
// (`ensure-pinned-chat`, `keep_main`) are not words people read.

import { describe, expect, it } from 'vitest'
import { readFileSync } from 'node:fs'
import { join } from 'node:path'
import ts from 'typescript'

const FILES = [
  'lib/main-thread-choice.ts',
  'lib/pinned-harness.ts',
  'components/AgentPane/AgentChatPane.tsx',
  'components/AgentPane/FirstChatPicker.tsx',
  'components/AgentPane/InboxChatAboutDialog.tsx',
  'components/Settings/sections/HeartbeatsSection.tsx',
  'components/Settings/sections/ProjectsSection.tsx',
  'components/Settings/sections/WakeSchedulerSection.tsx',
  'components/common/HeartbeatSessionPicker.tsx',
]

const OLD = /\b(main|pinned) chat\b/i

function userText(path: string): string[] {
  const src = readFileSync(join(__dirname, '..', path), 'utf8')
  const file = ts.createSourceFile(path, src, ts.ScriptTarget.Latest, true, path.endsWith('.tsx') ? ts.ScriptKind.TSX : ts.ScriptKind.TS)
  const out: string[] = []
  const visit = (n: ts.Node): void => {
    // A search entry's keywords keep the old names: nobody reads them.
    if (ts.isPropertyAssignment(n) && n.name.getText(file) === 'keywords') return
    if (ts.isStringLiteral(n) || ts.isNoSubstitutionTemplateLiteral(n) || ts.isTemplateHead(n) || ts.isTemplateMiddle(n) || ts.isTemplateTail(n)) out.push(n.text)
    else if (ts.isJsxText(n)) out.push(n.getText(file))
    ts.forEachChild(n, visit)
  }
  visit(file)
  return out
}

describe('the Primary rename', () => {
  it('guard: no user-facing "main chat" / "pinned chat" in the listed files', () => {
    const hits: string[] = []
    for (const f of FILES) for (const t of userText(f)) if (OLD.test(t)) hits.push(`${f}: ${t.trim().slice(0, 80)}`)
    expect(hits).toEqual([])
  })

  // The refusal, the permission card and `agent access set --help` send
  // people to this switch by its name.
  it('guard: the refresh switch has the name the CLI and the daemon use, and the old name still finds it', () => {
    const src = readFileSync(join(__dirname, '../components/Settings/sections/ProjectsSection.tsx'), 'utf8')
    const name = 'Let this agent refresh its Primary'
    const entry = src.split('\n').find((l) => l.includes("id: 'projects.agents-can-refresh-chat'"))
    expect(entry).toContain(`label: '${name}'`)
    expect(entry).toMatch(/keywords: \[.*'pinned chat'/)
    expect(src).toContain(`aria-label="${name}"`)
    expect(src).toContain(`{SETTING_ROW_LABEL}>${name}</div>`)
  })
})
