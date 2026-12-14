// @vitest-environment jsdom
// A terminal coming into view takes the cursor only from nobody: never from a
// field someone can see, and never put off by one the app has just hidden. The
// app marks each hidden tab, pane and parked chat `aria-hidden`; WebKit leaves
// the cursor in the field there for a moment (as jsdom does), and the terminal
// coming into view used to decline because of it, so nothing had the cursor.

import { afterEach, describe, expect, it } from 'vitest'
import { focusTerminalShadowIfSafe } from './TerminalPane'

const TERMINAL = '<div data-terminal-container><textarea id="shell"></textarea></div>'
afterEach(() => document.body.replaceChildren())

function cursorAfter(html: string, from: string): string {
  document.body.innerHTML = html + TERMINAL
  document.getElementById(from)!.focus()
  expect(document.activeElement?.id).toBe(from)
  const shell = document.getElementById('shell')!
  focusTerminalShadowIfSafe(shell, shell.parentElement)
  return document.activeElement!.id
}

describe('guard: a terminal coming into view', () => {
  it.each([
    ['the old tab’s terminal', '<div aria-hidden="true" style="display: none"><div data-terminal-container><textarea id="old"></textarea></div></div>'],
    ['the old tab’s message box', '<div aria-hidden="true"><div data-compose-bar><textarea id="old"></textarea></div></div>'],
    ['an editor in a pane behind another', '<div aria-hidden="true"><div id="old" contenteditable="true" tabindex="0"></div></div>'],
  ])('guard: takes the cursor when it is still in %s, which the app has hidden', (_what, html) => {
    expect(cursorAfter(html, 'old')).toBe('shell')
  })

  it.each([
    ['the message box in sight', '<div aria-hidden="false"><div data-compose-bar><textarea id="here"></textarea></div></div>'],
    ['a message box with a hidden layer behind its text', '<div data-compose-bar><div aria-hidden="true">words</div><textarea id="here"></textarea></div>'],
    ['an editor with hidden carets and bullets in it', '<div class="cm-editor"><div class="cm-layer" aria-hidden="true"></div><div id="here" contenteditable="true" tabindex="0"><span aria-hidden="true">•</span>words</div></div>'],
    ['a name being changed', '<input id="here" type="text" />'],
    ['a search', '<input id="here" type="search" />'],
    ['a dialog’s field', '<div data-scrim></div><div role="dialog" aria-modal="true"><input id="here" type="text" /></div>'],
    ['the terminal in the other half of a split', '<div aria-hidden="false"><div data-terminal-container><textarea id="here"></textarea></div></div>'],
    ['a field in Settings', '<div data-settings-shell><input id="here" type="text" /></div><div aria-hidden="true"></div>'],
  ])('guard: leaves it in %s', (_what, html) => {
    expect(cursorAfter(html, 'here')).toBe('here')
  })
})
