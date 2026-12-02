// Where each Settings page lives once Settings splits in two:
//
//   - 'panel': the profile panel the avatar opens. Only what follows you
//     across servers ('across'), what is kept on this computer
//     ('computer'), and your account and who you are on the window's
//     server ('profile').
//   - 'cog': the Settings cog, for the server in the picker. Everything
//     stored per server, including your own per-server things. A row that
//     can't be placed cleanly stays here.
//
// Storage decides placement. A page that mixes the two stays in the cog and
// names its `parts`: which rows move to the panel, and which stay.
//
// `minRole` is the lowest role on the picked server the page (or part) is
// shown to. It only hides: every check a page or the daemon already does
// stays as it is. Pages whose reads are open to every login are 'member'.
//
// Data only. Nothing reads this map yet.

import type { SettingsSection } from '@/stores/settings'

export type SettingsSide = 'panel' | 'cog'
export type PanelGroup = 'profile' | 'across' | 'computer'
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
    { part: 'this-computer', label: 'Version, updates, the command line and the This computer group', side: 'panel', group: 'computer' },
    { part: 'text-font', label: 'Text font', side: 'cog' },
    { part: 'timezone', label: 'Server time zone (was Your timezone)', side: 'cog' },
    { part: 'server-tab', label: 'The Server tab', side: 'cog', minRole: 'admin' },
    { part: 'reset-all', label: 'Reset all settings', side: 'cog', minRole: 'owner' },
  ]),
  notifications: cog('member', [
    { part: 'yours', label: 'Your notifications', side: 'cog' },
    { part: 'everyone', label: 'Workspace defaults and people', side: 'cog', minRole: 'admin' },
  ]),
  'getting-started': cog('member'),
  styles: panel('computer'),
  projects: cog('member', [
    { part: 'view-prefs', label: 'New agent view, thread width, link previews, switch focus, remote rooms', side: 'panel', group: 'computer' },
    { part: 'server', label: 'Active Bar hours, completion sound, focus groups, each workspace', side: 'cog' },
  ]),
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
  'dictation-lab': panel('computer'),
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
  connections: cog('admin', [
    { part: 'saved-list', label: 'Your servers (saved on this computer)', side: 'panel', group: 'across', minRole: 'member' },
    { part: 'peers', label: "The server's connected peers", side: 'cog' },
  ]),
  companion: cog('member'),
  'homes-sync': panel('across'),
  'data-sources': cog('member'),
  // Editors / Fonts
  terminal: cog('member', [
    { part: 'display', label: 'Terminal display: size, spacing, GPU, links', side: 'panel', group: 'computer' },
    { part: 'font-shortcuts', label: 'Terminal font and Mac text shortcuts', side: 'cog' },
  ]),
  'code-editor': cog('member'),
  keybindings: cog('member', [
    { part: 'modifier-layout', label: 'Modifier layout (with Terminal display)', side: 'panel', group: 'computer' },
    { part: 'bindings', label: 'Key bindings', side: 'cog' },
  ]),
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
  compute: cog('member', [
    { part: 'this-computer', label: 'The This computer tab', side: 'panel', group: 'computer' },
    { part: 'machines', label: "Your account's machines", side: 'panel', group: 'across' },
    { part: 'nodes', label: "The server's nodes and grants", side: 'cog' },
  ]),
  data: cog('member'),
  multiplayer: cog('admin', [
    { part: 'previews', label: 'Editor and live previews', side: 'panel', group: 'computer', minRole: 'member' },
    { part: 'cores', label: 'Multiplayer cores', side: 'cog' },
    { part: 'save-immediately', label: 'Save immediately', side: 'cog', minRole: 'owner' },
  ]),
  'skin-access': cog('member'),
  'app-approvals': cog('admin', [
    { part: 'summary', label: 'Waiting on your servers', side: 'panel', group: 'across', minRole: 'member' },
    { part: 'approving', label: "Approving this server's requests", side: 'cog' },
  ]),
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
