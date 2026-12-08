// @vitest-environment jsdom
// Pure parts of the terminal's right-click menu: which press opens it
// (never forwarded to a mouse-reporting app), which targets get it, and
// Select All's whole-buffer copy text.

import { describe, expect, it } from 'vitest'
import { isTerminalMenuGesture, isTerminalMenuTarget, terminalMenuItems } from './terminalContextMenu'
import { wholeBufferText } from './copyText'

function run(text: string, wrapped = false) {
  return { text, fg: null, bg: null, bold: false, italic: false, underline: false, inverse: false, dim: false, strikeout: false, wrapped }
}

describe('isTerminalMenuGesture', () => {
  it('the right button opens the menu on every OS', () => {
    expect(isTerminalMenuGesture({ button: 2, ctrlKey: false }, true)).toBe(true)
    expect(isTerminalMenuGesture({ button: 2, ctrlKey: false }, false)).toBe(true)
  })
  it('⌃-click opens it on macOS only; a plain click never does', () => {
    expect(isTerminalMenuGesture({ button: 0, ctrlKey: true }, true)).toBe(true)
    expect(isTerminalMenuGesture({ button: 0, ctrlKey: true }, false)).toBe(false)
    expect(isTerminalMenuGesture({ button: 0, ctrlKey: false }, true)).toBe(false)
    expect(isTerminalMenuGesture({ button: 1, ctrlKey: false }, true)).toBe(false)
  })
})

describe('isTerminalMenuTarget', () => {
  it('the grid and the pane hidden input get the menu; another text field keeps its own', () => {
    const shadow = document.createElement('textarea')
    const other = document.createElement('input')
    const cell = document.createElement('span')
    expect(isTerminalMenuTarget(cell, shadow)).toBe(true)
    expect(isTerminalMenuTarget(shadow, shadow)).toBe(true)
    expect(isTerminalMenuTarget(other, shadow)).toBe(false)
  })
})

describe('terminalMenuItems', () => {
  it('plain labels; Copy, Paste and Clear follow the pane', () => {
    const items = terminalMenuItems({ canCopy: false, canPaste: true })
    expect(items.map((i) => i.label)).toEqual(['Copy', 'Paste', '', 'Select All', 'Clear'])
    expect(items[0].enabled).toBe(false)
    expect(items[1].enabled).toBe(true)
    expect(items[4].enabled).toBe(true)
    expect(terminalMenuItems({ canCopy: true, canPaste: false }).map((i) => i.enabled)).toEqual([true, false, undefined, undefined, false])
  })
})

describe('wholeBufferText', () => {
  it('scrollback then screen, soft wraps joined, blank rows below the output left off', () => {
    const snap = {
      scrollback: [[run('old line')], [run('long ', true)]],
      grid: [[run('tail')], [run('$ ')], [], []],
    }
    expect(wholeBufferText(snap)).toBe('old line\nlong tail\n$')
  })
  it('an empty buffer copies nothing', () => {
    expect(wholeBufferText({ scrollback: [], grid: [] })).toBe('')
  })
})
