// Where each Settings page lives once Settings splits in two:
//
//   - 'panel': the profile panel the avatar opens. Only your account and
//     who you are on the window's server ('profile'), and the pages kept
//     on this computer ('computer', Client Preferences): Home Sync, Themes,
//     Voice (with Voice Rooms' Join muted), Accessibility and Gardens.
//   - 'cog': the Settings cog, for the server in the picker. Everything
//     stored per server, including your own per-server things. A row that
//     can't be placed cleanly stays here.
//
// Every other page is the cog's, whole, as it was before the split. A page
// that names `parts` says which of its rows move to the panel (the
// account, Join muted), or which have their own lowest role.
//
// `minRole` is the lowest role on the picked server the page (or part) is
// shown to. It only hides: every check a page or the daemon already does
// stays as it is. Pages whose reads are open to every login are 'member'.
//
// The cog reads `minRole` and the parts' roles (settings-role-filter.ts).

import type { SettingsSection } from '@/stores/settings'

export type SettingsSide = 'panel' | 'cog'
export type PanelGroup = 'profile' | 'computer'
export type MinRole = 'member' | 'admin' | 'owner'

/** One part of a mixed page: where its rows go. */
export type PlacementPart =
  | { part: string; label: string; side: 'panel'; group: PanelGroup; minRole?: MinRole }
  | { part: string; label: string; side: 'cog'; minRole?: MinRole }

export type SectionPlacement =
  | { side: 'panel'; group: PanelGroup; minRole: MinRole }
  | { side: 'cog'; minRole: MinRole; parts?: readonly PlacementPart[] }

const panel = (group: PanelGroup): SectionPlacement => ({ side: 'panel', group, minRole: 'member' })
const cog = (minRole: MinRole, parts?: readonly PlacementPart[]): SectionPlacement =>
  parts ? { side: 'cog', minRole, parts } : { side: 'cog', minRole }

/** Every Settings nav page. A new nav page needs a row here (the test reads
 *  the nav itself). */
export const SETTINGS_PLACEMENT: Partial<Record<SettingsSection, SectionPlacement>> = {
  // Who you are on the window's server: the profile modal's rows, the
  // panel's first page (the owner's call: not in the cog).
  'your-profile': panel('profile'),
  general: cog('member', [
    { part: 'server-tab', label: 'The Advanced tab', side: 'cog', minRole: 'admin' },
    // Always this computer's own server; the cog's Advanced tab keeps it only on this computer's window.
    { part: 'keep-running', label: 'Keep running when the app quits', side: 'panel', group: 'computer' },
    { part: 'reset-all', label: 'Reset all settings', side: 'cog', minRole: 'owner' },
  ]),
  notifications: cog('member', [
    { part: 'yours', label: 'Your notifications', side: 'cog' },
    { part: 'everyone', label: 'Workspace defaults and people', side: 'cog', minRole: 'admin' },
  ]),
  'getting-started': cog('member'),
  styles: panel('computer'),
  projects: cog('member'),
  'project-groups': cog('member'),
  tickets: cog('member'),
  'zen-gardens': panel('computer'),
  // Folds into Gardens (gardens-landing.ts); kept so an old link has a home.
  'zen-widget-data': panel('computer'),
  'context-catalog': cog('member'),
  'org-chart': cog('admin'),
  'email-link': cog('member'),
  voice: panel('computer'),
  permissions: panel('computer'),
  'dictation-lab': cog('member'),
  // Language Models
  'llm-tokens': cog('member'),
  agents: cog('member'),
  'token-usage': cog('admin'),
  // Access
  'k2-access': cog('admin'),
  people: cog('admin'),
  'user-templates': cog('admin'),
  'api-tokens': cog('owner'),
  vault: cog('member'),
  'permission-cards': cog('admin'),
  'remote-desktop': cog('admin'),
  // Network
  'k2-connect': cog('admin', [
    { part: 'account', label: 'The account (kept on this computer)', side: 'panel', group: 'profile', minRole: 'member' },
    { part: 'tunnel', label: 'Tunnel, addresses and policies', side: 'cog' },
  ]),
  domains: cog('admin'),
  // Everyone's saved list (kept on this computer); a remote server's peers
  // show only where that server lets you (the page's own check).
  connections: cog('member'),
  companion: cog('member'),
  'homes-sync': panel('computer'),
  'data-sources': cog('member'),
  // Editors / Fonts
  terminal: cog('member'),
  'code-editor': cog('member'),
  // Kept on this device, the same on every server (lib/local-keybindings.ts).
  keybindings: panel('computer'),
  editors: cog('member'),
  // Logs
  'wake-scheduler': cog('member'),
  jobs: cog('member'),
  timer: cog('member'),
  'access-audit': cog('owner'),
  compliance: cog('member'),
  // Cores
  'email-hosting': cog('admin'),
  'email-notifications': cog('admin'),
  'email-reader-log': cog('member'),
  sew: cog('member'),
  'voice-rooms': cog('member', [
    { part: 'join-muted', label: 'Join muted (with Voice)', side: 'panel', group: 'computer' },
    { part: 'rooms', label: 'Rooms and recording', side: 'cog' },
  ]),
  compute: cog('member'),
  data: cog('member'),
  // Everyone's preview switches; the cores' switches show only to whoever
  // the server lets change them (the page's own check).
  multiplayer: cog('member', [{ part: 'save-immediately', label: 'Save immediately', side: 'cog', minRole: 'owner' }]),
  'skin-access': cog('member'),
  'app-approvals': cog('admin'),
  // 3rd Party Bots
  'local-grokbots': cog('admin'),
  'bots-hermes': cog('admin'),
  'bots-instinct': cog('admin'),
  'bots-muse': cog('admin'),
  'bots-dots': cog('admin'),
}

export function placementOf(id: SettingsSection): SectionPlacement | undefined {
  return SETTINGS_PLACEMENT[id]
}

const RANK: Record<MinRole, number> = { member: 0, admin: 1, owner: 2 }

/** Whether `role` on the picked server may see something at `min`. An
 *  unknown role sees only the Member pages. */
export function roleMeets(role: MinRole | null, min: MinRole): boolean {
  return RANK[role ?? 'member'] >= RANK[min]
}
