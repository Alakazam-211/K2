// @vitest-environment jsdom
//
// Words outside Settings that name a page the profile panel holds: with
// the switch on (the default), "your settings (the avatar → Settings…) →
// <page>"; with it off, the words used before, unchanged.

import { afterEach, describe, expect, it } from 'vitest'
import { PANEL_PATH_HEAD, panelPagePath } from './panel-path'
import { PROFILE_PANEL_FLAG } from './profile-panel-flag'

afterEach(() => window.localStorage.clear())

describe('panelPagePath', () => {
  it('on by default: the path through the avatar', () => {
    expect(panelPagePath('Gardens', 'Settings → Gardens')).toBe('your settings (the avatar → Settings…) → Gardens')
    expect(PANEL_PATH_HEAD).toBe('your settings (the avatar → Settings…)')
  })

  it('off: the words used before', () => {
    window.localStorage.setItem(PROFILE_PANEL_FLAG, '0')
    expect(panelPagePath('Connected Servers', 'Settings → Connected Servers')).toBe('Settings → Connected Servers')
  })
})
