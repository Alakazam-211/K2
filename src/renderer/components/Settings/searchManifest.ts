import type { GeneralSubTab, ProjectsPage, SettingsSection } from '@/stores/settings'

/**
 * One searchable entry in the Settings search palette. Each section
 * file (`sections/*.tsx`) exports a `SECTION_MANIFEST: SettingEntry[]`
 * describing its visible settings. The palette flattens them all into
 * one list and fuzzy-matches on label + description + keywords.
 *
 * `id` is stable and rendered on the matching DOM row as
 * `data-settings-id={id}` so the palette can scrollIntoView + briefly
 * highlight it after jumping to the section.
 */
import { workspaceTabForSetting, type WorkspaceSettingsTab } from './sections/workspace-tabs'
import { PRODUCT_NAME } from '@/lib/brand'

export interface SettingEntry {
  /**
   * Stable, globally unique identifier. Convention:
   * `<section>.<kebab-key>`. Example: `general.cli-version`.
   * Rendered on the DOM row as `data-settings-id` for scroll-to-field.
   */
  id: string
  /** Which section in the sidebar this setting lives in. */
  section: SettingsSection
  /** Short, user-visible label (title-cased). Used as the primary match target. */
  label: string
  /**
   * Optional one-line description for context in the palette result row.
   * Short enough to sit on one line in the modal.
   */
  description?: string
  /**
   * Alternative phrasings the user might search for. Examples: a setting
   * called "Theme" might include `['color', 'appearance', 'dark mode']`.
   * Matched case-insensitively; order doesn't matter.
   */
  keywords?: string[]
  /**
   * Optional group label within the section — e.g. "Appearance" or
   * "Editing" in Code Editor. Displayed as a small breadcrumb so users
   * can disambiguate similarly-named settings across groups.
   */
  group?: string
  /**
   * The Garden this entry is about, when it knows one (Settings → Gardens):
   * picking it opens that Garden in the Gardens page's rail.
   */
  garden?: string
  /** A Beta setting: the result row shows the Beta tag after the label,
   *  and a search for "beta" finds it. */
  beta?: boolean
  /** The Settings split's one search: whose settings the result is, shown
   *  on its row ("Your settings", or the server's name). */
  scope?: string
  /** The Settings split's one search: the profile panel page that holds
   *  the result (settings-search-both.ts). Absent: the cog's. */
  panelPage?: string
}

/** Haystack built once per entry at index time. */
interface IndexedEntry {
  entry: SettingEntry
  haystack: string
}

/** Lightweight fuzzy-ish matcher: lowercase substring across all fields, with a simple score. */
export function scoreEntry(entry: SettingEntry, query: string): number {
  const q = query.toLowerCase().trim()
  if (!q) return 1 // every entry matches empty query
  const label = entry.label.toLowerCase()
  const desc = (entry.description ?? '').toLowerCase()
  const group = (entry.group ?? '').toLowerCase()
  const keywords = (entry.keywords ?? []).map((k) => k.toLowerCase())
  if (entry.beta && !keywords.includes('beta')) keywords.push('beta')

  // Exact label match wins.
  if (label === q) return 1000
  // Label starts-with is very strong.
  if (label.startsWith(q)) return 500
  // Label contains query — strong.
  if (label.includes(q)) return 300
  // Group starts-with.
  if (group && group.startsWith(q)) return 200
  // Any keyword match.
  if (keywords.some((k) => k === q)) return 180
  if (keywords.some((k) => k.startsWith(q))) return 120
  if (keywords.some((k) => k.includes(q))) return 80
  // Description contains.
  if (desc.includes(q)) return 40
  // Group contains.
  if (group.includes(q)) return 30
  // Check tokenized multi-word queries: all tokens present somewhere.
  const tokens = q.split(/\s+/).filter(Boolean)
  if (tokens.length > 1) {
    const hay = `${label} ${desc} ${group} ${keywords.join(' ')}`
    if (tokens.every((t) => hay.includes(t))) return 20
  }
  return 0
}

/** Filter + rank a manifest against a query. Returns entries sorted by score desc. */
export function searchManifest(entries: SettingEntry[], query: string): SettingEntry[] {
  if (!query.trim()) return entries
  const scored: { entry: SettingEntry; score: number }[] = []
  for (const entry of entries) {
    const score = scoreEntry(entry, query)
    if (score > 0) scored.push({ entry, score })
  }
  scored.sort((a, b) => b.score - a.score)
  return scored.map((s) => s.entry)
}

/** Which General sub-tab, or which Workspaces / Agents page, a picked
 *  search result opens before Settings scrolls to its row. General rows go
 *  by their group; the Workspace settings rows (and the Canonical Agent Flow
 *  guide) open that page of Workspaces / Agents (moved from General →
 *  Workspaces in 0.46.5). */
export function searchPickPage(entry: Pick<SettingEntry, 'section' | 'group'> & { id?: string }): {
  generalSubTab?: GeneralSubTab
  projectsPage?: ProjectsPage
  /** A tab of one workspace (Workspaces / Agents): open a workspace on it. */
  workspaceTab?: WorkspaceSettingsTab
} {
  if (entry.section === 'general' && entry.group) {
    const subByGroup: Record<string, GeneralSubTab> = {
      Server: 'general',
      Advanced: 'server',
    }
    const sub = subByGroup[entry.group]
    return sub ? { generalSubTab: sub } : {}
  }
  if (entry.section === 'projects' && entry.group === 'Workspace settings') {
    return { projectsPage: 'workspace-settings' }
  }
  if (entry.section === 'projects' && entry.id?.startsWith('projects.')) {
    const tab = workspaceTabForSetting(entry.id)
    return tab === 'list' ? { projectsPage: 'list' } : { workspaceTab: tab }
  }
  return {}
}

/** Section label lookup — duplicated from Settings.tsx SECTIONS so manifests don't import the router. */
/** A section's name in search results. On a client with Settings →
 *  Gardens (`gardensPage`, 0.46.3), Local Data and External Data live in
 *  each Garden's pane, so their results say "Gardens" (and land there). */
export function sectionLabel(section: SettingsSection, opts: { gardensPage?: boolean } = {}): string {
  if (opts.gardensPage && (section === 'zen-widget-data' || section === 'data-sources')) return 'Gardens'
  return SECTION_LABELS[section] ?? section
}

export const SECTION_LABELS: Record<SettingsSection, string> = {
  general: 'General',
  notifications: 'Notifications',
  'getting-started': 'Getting started',
  'token-usage': 'Usage',
  styles: 'Themes',
  projects: 'Workspaces / Agents',
  'project-groups': 'Projects',
  tickets: 'Tickets',
  'zen-gardens': 'Gardens',
  'zen-widget-data': 'Local Data',
  'context-catalog': 'Context Catalog',
  /** @deprecated — content under Workspaces / Agents → Workspace settings */
  'agent-skills': 'Workspaces / Agents',
  terminal: 'Terminal',
  'code-editor': 'Code',
  editors: 'Defaults',
  agents: 'Providers / Models',
  'llm-tokens': 'Subs / Tokens',
  /** @deprecated — use Language Models → Models */
  'editors-agents': 'Providers / Models',
  keybindings: 'Key Bindings',
  timer: 'Timer',
  heartbeats: 'Heartbeats',
  'wake-scheduler': 'Heartbeats',
  jobs: 'Jobs',
  'access-audit': 'Access Audit',
  compliance: 'Compliance',
  permissions: 'Accessibility',
  'dictation-lab': 'Dictation Lab (dev)',
  companion: `${PRODUCT_NAME} Companion`,
  'homes-sync': 'Home Sync',
  connections: 'Connected Servers',
  'k2-connect': 'Server handle',
  domains: 'Custom Domains',
  'k2-access': 'Admin Access',
  people: 'User Access',
  'user-templates': 'User Templates',
  'api-tokens': 'API Keys',
  vault: 'Vault',
  'permission-cards': 'Permission Cards',
  'data-sources': 'External Data',
  'local-grokbots': 'Grok Bot',
  'bots-hermes': 'Hermes',
  'bots-instinct': 'Instinct',
  'bots-muse': 'Muse',
  'bots-dots': 'Dots',
  'email-hosting': 'Email Hosting',
  'email-notifications': 'Email Notifications',
  'email-reader-log': 'Email Reader Log',
  sew: 'Chat / Voice',
  'voice-rooms': 'Voice Rooms',
  voice: 'Voice',
  'email-link': 'Email Link',
  data: 'Database',
  'skin-access': 'Apps',
  'app-approvals': 'App Approvals',
  compute: 'Compute',
  multiplayer: 'Multiplayer',
  'remote-desktop': 'Remote Desktop',
  'org-chart': 'Org Chart',
  'your-profile': 'Your profile',
}

/** Suppress unused-type warning since IndexedEntry is reserved for future optimization. */
export type { IndexedEntry }
