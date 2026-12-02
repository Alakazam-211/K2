// What each This computer page takes over from the Settings cog (see
// `takes` in profile-panel-types.ts). Parts are settings-placement.ts's;
// setting ids are the moved rows' search ids, which the cog's search leaves
// out while the panel's switch is on.

import type { PanelTake } from './profile-panel-types'

export const GENERAL_TAKES: readonly PanelTake[] = [
  {
    section: 'general',
    part: 'this-computer',
    settingIds: [
      'general.app-version',
      'general.auto-update-checks',
      'general.cli-version',
      'general.release-notes',
      'general.link-copy-button',
      'general.browser-layering',
      'general.start-page',
      'general.devtools',
    ],
  },
]

export const THEMES_TAKES: readonly PanelTake[] = [{ section: 'styles' }]

export const TERMINAL_DISPLAY_TAKES: readonly PanelTake[] = [
  {
    section: 'terminal',
    part: 'display',
    settingIds: [
      'terminal.font-size',
      'terminal.line-height',
      'terminal.char-tracking',
      'terminal.painter',
      'terminal.link-click-mode',
      'terminal.open-links-in-split',
    ],
  },
  { section: 'keybindings', part: 'modifier-layout', settingIds: ['keybindings.shortcut-layout'] },
]

export const WORKSPACES_VIEW_TAKES: readonly PanelTake[] = [
  {
    section: 'projects',
    part: 'view-prefs',
    settingIds: [
      'general.workspace-switch-focus',
      'general.new-agent-view',
      'general.thread-text-width',
      'general.link-previews-send',
      'general.remote-rooms-preview',
    ],
  },
]

export const VOICE_TAKES: readonly PanelTake[] = [{ section: 'voice' }]

export const ACCESSIBILITY_TAKES: readonly PanelTake[] = [{ section: 'permissions' }]

// Local Data folds into Gardens (gardens-landing.ts), so it goes with it.
export const GARDENS_TAKES: readonly PanelTake[] = [{ section: 'zen-gardens' }, { section: 'zen-widget-data' }]

export const COMPUTE_TAKES: readonly PanelTake[] = [
  { section: 'compute', part: 'this-computer', settingIds: ['compute.this-computer'] },
]

export const PREVIEWS_TAKES: readonly PanelTake[] = [
  {
    section: 'multiplayer',
    part: 'previews',
    settingIds: ['multiplayer.new-markdown-editor', 'multiplayer.new-code-editor'],
  },
]
