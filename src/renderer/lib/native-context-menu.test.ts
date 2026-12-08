// @vitest-environment jsdom
// 0.47.1: release builds show no webview menu (Inspect Element) on a
// right-click the app didn't handle; text fields keep theirs; dev builds
// keep the native menu everywhere.

import { afterEach, describe, expect, it } from 'vitest'
import { blocksNativeMenu, installNativeContextMenuGuard, isEditableTarget } from './native-context-menu'

function rightClick(target: Element): MouseEvent {
  const e = new MouseEvent('contextmenu', { bubbles: true, cancelable: true })
  target.dispatchEvent(e)
  return e
}

afterEach(() => {
  document.body.innerHTML = ''
})

describe('native webview menu guard', () => {
  it('release: a right-click on plain app chrome gets no native menu', () => {
    const off = installNativeContextMenuGuard(window, false)
    const div = document.createElement('div')
    document.body.appendChild(div)
    expect(rightClick(div).defaultPrevented).toBe(true)
    off()
  })

  it('release: text fields keep the native menu (Paste)', () => {
    const off = installNativeContextMenuGuard(window, false)
    document.body.innerHTML = '<input type="text"><textarea></textarea><div contenteditable="true"><span>x</span></div><input type="checkbox">'
    const [text, area, span, box] = [
      document.querySelector('input[type=text]')!,
      document.querySelector('textarea')!,
      document.querySelector('span')!,
      document.querySelector('input[type=checkbox]')!,
    ]
    expect(rightClick(text).defaultPrevented).toBe(false)
    expect(rightClick(area).defaultPrevented).toBe(false)
    expect(rightClick(span).defaultPrevented).toBe(false)
    expect(rightClick(box).defaultPrevented).toBe(true)
    off()
  })

  it('dev: the native menu stays everywhere', () => {
    const off = installNativeContextMenuGuard(window, true)
    const div = document.createElement('div')
    document.body.appendChild(div)
    expect(rightClick(div).defaultPrevented).toBe(false)
    off()
  })

  it("an app menu that already handled the click is left alone", () => {
    expect(blocksNativeMenu({ defaultPrevented: true, target: document.body }, false)).toBe(false)
    expect(blocksNativeMenu({ defaultPrevented: false, target: document.body }, false)).toBe(true)
    expect(isEditableTarget(null)).toBe(false)
  })
})
