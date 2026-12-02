import React, { useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from 'react'
import { useSettingsStore } from '@/stores/settings'
import type { SettingsSection } from '@/stores/settings'
import { SectionErrorBoundary } from './SectionErrorBoundary'
import { SettingsSearchModal } from './SettingsSearchModal'
import { searchPickPage, sectionLabel, type SettingEntry } from './searchManifest'
import { GeneralSection, GENERAL_MANIFEST } from './sections/GeneralSection'
import { GettingStartedSection, GETTING_STARTED_MANIFEST } from './sections/GettingStartedSection'
import { WORKSPACE_SETTINGS_MANIFEST } from './sections/WorkspaceSettingsPage'
import { TokenUsageSection, TOKEN_USAGE_MANIFEST } from './sections/TokenUsageSection'
import { LlmTokensSection, LLM_TOKENS_MANIFEST } from './sections/LlmTokensSection'
import { StylesSection, STYLES_MANIFEST } from './sections/StylesSection'
import DesktopChromeLeft from '@/components/TopBar/DesktopChromeLeft'
import { topBarLeftClusterMinWidth, TRAFFIC_LIGHT_CLUSTER_GAP_PX } from '@/lib/desktop-chrome'
import DesktopChromeRight from '@/components/TopBar/DesktopChromeRight'
import K2MarkButton from '@/components/TopBar/K2MarkButton'
import TopBarUtilities from '@/components/TopBar/TopBarUtilities'
import { BetaTag, Surface, Tag } from '@/components/ui'
import { titleBarDragOnMouseDown, titleBarOnContextMenu, titleBarOnDoubleClick } from '@/lib/titlebar-drag'
import { TerminalSection, TERMINAL_MANIFEST } from './sections/TerminalSection'
import { CodeEditorSettingsSection, CODE_EDITOR_MANIFEST } from './sections/CodeEditorSettingsSection'
import { EditorsSection, EDITORS_MANIFEST } from './sections/EditorsSection'
import { AgentsSection, AGENTS_MANIFEST } from './sections/AgentsSection'
import { KeybindingsSection, KEYBINDINGS_MANIFEST } from './sections/KeybindingsSection'
import { TimerSection, TIMER_MANIFEST } from './sections/TimerSection'
import { AccessAuditSection, ACCESS_AUDIT_MANIFEST } from './sections/AccessAuditSection'
import { ComplianceSection, COMPLIANCE_MANIFEST } from './sections/compliance/ComplianceSection'
import { CompanionSection, COMPANION_MANIFEST } from './sections/CompanionSection'
import { HomesSyncSection, HOMES_SYNC_MANIFEST } from './sections/HomesSyncSection'
import { CONNECTIONS_MANIFEST } from './sections/ConnectionsSection'
import { K2_CONNECT_MANIFEST } from './sections/K2ConnectSection'
import { K2ConnectSettingsShell } from './sections/K2ConnectSettingsShell'
import { COMING_SOON_BOTS, COMING_SOON_BOTS_MANIFEST, ComingSoonBotSection } from './sections/ComingSoonBotSection'
import { DomainsSection, DOMAINS_MANIFEST } from './sections/DomainsSection'
import { ApiTokensSection, API_TOKENS_MANIFEST } from './sections/ApiTokensSection'
import { VaultSection, VAULT_MANIFEST } from './sections/VaultSection'
import { PermissionCardsSection, PERMISSION_CARDS_MANIFEST } from './sections/PermissionCardsSection'
import { DataSourcesSection, DATA_SOURCES_MANIFEST } from './sections/DataSourcesSection'
import { LocalGrokBotsSection, LOCAL_GROKBOTS_MANIFEST } from './sections/LocalGrokBotsSection'
import { primaryScope as settingsPrimaryScope } from '@/kessel/server-scope'
import type { FeatureKey } from '@/lib/server-capabilities'
import type { ReportedFeatureKey } from '@/lib/reported-features'
import { ProjectsSection, PROJECTS_MANIFEST } from './sections/ProjectsSection'
import { POSTAL_MANIFEST } from './sections/PostalTab'
import { POSTAL_SERVER_MANIFEST } from './sections/PostalServerSwitch'
import { postalFeatureOn } from './sections/postal-api'
import { lastOpenedProject } from './sections/workspace-tabs'
import { useProjectsStore } from '@/stores/projects'
import { PROJECT_GROUPS_MANIFEST } from '@/components/Projects/project-settings'
import { EmailHostingSection, EMAIL_HOSTING_MANIFEST } from './sections/EmailHostingSection'
import { EmailNotificationsSection, EMAIL_NOTIFICATIONS_MANIFEST } from './sections/EmailNotificationsSection'
import { MailReaderLogSection, MAIL_READER_LOG_MANIFEST } from './sections/MailReaderLogSection'
import { EmailLinkSection, EMAIL_LINK_MANIFEST } from './sections/EmailLinkSection'
import { DataSection, DATA_MANIFEST } from './sections/DataSection'
import { ComputeSection, COMPUTE_MANIFEST } from './sections/ComputeSection'
import { MultiplayerSection, MULTIPLAYER_MANIFEST, SAVE_IMMEDIATELY_MANIFEST } from './sections/MultiplayerSection'
import { EDITOR_PREVIEW_MANIFEST } from '@/components/Editor/EditorPreviewSwitch'
import { OrgChartSection, ORG_CHART_MANIFEST } from './sections/OrgChartSection'
import { multiplayerCoresAvailable } from './sections/multiplayer-cores-api'
import { SewSection, SEW_MANIFEST } from './sections/SewSection'
import { VoiceRoomsSection, VOICE_ROOMS_MANIFEST } from './sections/VoiceRoomsSection'
import { VoiceSection, VOICE_MANIFEST } from './sections/VoiceSection'
import { RemoteDesktopSection, REMOTE_DESKTOP_MANIFEST, remoteDesktopAvailable } from './sections/RemoteDesktopSection'
import { voice } from '@/stores/voice'
import { SkinAccessSection, SKIN_ACCESS_MANIFEST } from './sections/SkinAccessSection'
import { AppApprovalsSection, APP_APPROVALS_MANIFEST } from './sections/AppApprovalsSection'
import { APPS_SERVER_MANIFEST } from './sections/AppsServerSection'
import { APPS_RESOURCES_MANIFEST } from './sections/AppsResourcesSection'
import { PeopleSection, PEOPLE_MANIFEST } from './sections/PeopleSection'
import { UserTemplatesSection, USER_TEMPLATES_MANIFEST } from './sections/UserTemplatesSection'
// The Projects (project GROUPS) section — §6.5 relocation. NOT to be
// confused with ProjectsSection above, the LEGACY workspaces section
// (id 'projects', label "Workspaces").
import ProjectGroupSettings from '../Projects/ProjectSettings'
import { ContextCatalogSection, CONTEXT_CATALOG_MANIFEST } from './sections/ContextCatalogSection'
import { TicketsSection, TICKETS_MANIFEST } from './sections/TicketsSection'
import { NotificationsSection, NOTIFICATIONS_MANIFEST } from './sections/NotificationsSection'
import { threadPushAvailable } from './sections/useNotifyPrefs'
import { ZenGardensSection, ZEN_GARDENS_MANIFEST } from './sections/ZenGardensSection'
import { ZenWidgetDataSection, ZEN_WIDGET_DATA_MANIFEST } from './sections/ZenWidgetDataSection'
import { zenAvailable } from '@/lib/zen/zen-platform'
import { loadZenSettings, useZenGardensSettingsShown } from '@/lib/zen/zen-settings'
import { loadGardenAccessSwitch } from '@/lib/zen/garden-access-api'
import { GARDEN_DATA_SECTIONS, gardensLandingFor, requestGardensLanding, useGardensLandingStore } from './gardens-landing'
import { AGENT_SKILLS_MANIFEST } from './sections/AgentSkillsSection'
// HeartbeatsPanel is rendered inline inside ProjectsSection now; manifest
// stays exported from HeartbeatsSection so searches still find it.
import { HEARTBEATS_MANIFEST } from './sections/HeartbeatsSection'
import { WakeSchedulerSection, WAKE_SCHEDULER_MANIFEST } from './sections/WakeSchedulerSection'
import { JobsSection, JOBS_MANIFEST } from './sections/JobsSection'
import { PermissionsSection, PERMISSIONS_MANIFEST } from './sections/PermissionsSection'
import { DictationLabSection, DICTATION_LAB_MANIFEST } from './sections/DictationLabSection'
import { YourProfileSection, yourProfileShown } from './sections/YourProfileSection'
import ServerSwitcher, { THIS_COMPUTER_LABEL } from '../TopBar/ServerSwitcher'
import PageTabs from '../TopBar/PageTabs'
import { TOPBAR_HEIGHT_CSS } from '../../../shared/constants'
import { webFeatures } from '@/web/features'
import { isAirgap } from '@/lib/airgap'
import { escOwnedByDialog } from './settings-esc'
import { revealSetting } from './settings-reveal'
import { useAppApprovalsStore } from '@/stores/app-approvals'
import { useTopBarFit } from '@/components/TopBar/top-bar-fit'
import { PRODUCT_NAME } from '@/lib/brand'
import { navForRole } from './settings-role-filter'
import { CogRoleFoot, CogServerTitle, useCogRole, useCogSectionFallback } from './settings-cog-role'
import { CogRoleContext } from './settings-cog-part'
import { profilePanelOn } from './ProfilePanel/profile-panel-flag'
import { cogHalf, visibleSettingsNav, type CogNavOptions } from './settings-nav-filter'
import { pickPanelEntry, searchBoth } from './settings-search-both'
import { DrillBackBar, DrillChevron, drillRowClass, useSettingsDrill } from './settings-drill'
import { lastOpenedSection } from './settings-open-route'
import { useConnectHostStore } from '@/stores/connect-host'

// ── Section nav ──────────────────────────────────────────────────────
// Top-level items, then titled groups with indented children.
type NavLeaf = {
  id?: SettingsSection
  label: string
  /** Not clickable, muted, "soon" tag (no page). */
  soon?: boolean
  hide?: boolean
  beta?: boolean
  /** Clickable placeholder page with a right-side SOON tag (3rd Party Bots). */
  comingSoon?: boolean
}
type NavBlock =
  | { kind: 'item'; id: SettingsSection; label: string; beta?: boolean }
  | { kind: 'group'; title: string; items: NavLeaf[] }

/** Settings → 3rd Party Bots (0.45.7): one leaf per outside bot provider
 *  K2 can find on this server. A live provider's leaf shows only when the
 *  window's server reports its capability (Grok Bot: `grokbots-v1`; hidden
 *  otherwise). Providers that aren't built yet (Hermes `hm`, Instinct `in`,
 *  Muse `ms`, Dots `dt`, from COMING_SOON_BOTS) always show, tagged SOON,
 *  with a placeholder page; when one ships it moves into THIRD_PARTY_BOTS
 *  with its capability. The group always shows. */
export const THIRD_PARTY_BOTS: { id: SettingsSection; label: string; capability: FeatureKey | ReportedFeatureKey }[] = [
  { id: 'local-grokbots', label: 'Grok Bot', capability: 'grokbots-v1' },
]

function thirdPartyBotLeaves(): NavLeaf[] {
  const live = THIRD_PARTY_BOTS.map((bot): NavLeaf => {
    let hide = true
    try {
      hide = !settingsPrimaryScope().serverSupports(bot.capability)
    } catch {
      hide = true
    }
    return { id: bot.id, label: bot.label, hide }
  })
  const soon = COMING_SOON_BOTS.map((bot): NavLeaf => ({ id: bot.id, label: bot.name, comingSoon: true }))
  return [...live, ...soon]
}

/** Settings → Cores → Voice Rooms: the window's server has the preview on, or
 *  is a live section in the headset's list. A daemon lists `voice-rooms-v1`
 *  only while it hosts, and this page is where the owner sees why it doesn't,
 *  so the feature alone can't gate it. */
function voiceRoomsShown(): boolean {
  if (useSettingsStore.getState().voiceRoomsPreview) return true
  return voice.store.getState().servers.some((s) => s.isWindow && s.kind === 'live')
}

/** Settings → Access → Remote Desktop shows only for a server that reports
 *  `remote-desktop-v1` (prd-remote-desktop-tab-v1 §5); an older one has no
 *  routes. */
function remoteDesktopShown(): boolean {
  try {
    return remoteDesktopAvailable(settingsPrimaryScope())
  } catch {
    return false
  }
}

/** Settings → Multiplayer's cores show only for a server that reports
 *  `docs-cores-v1` (prd-multiplayer-cores-settings-v1 §1.1); an older server
 *  has no core switches (the page still has the new editors' switches). */
function multiplayerShown(): boolean {
  try {
    return multiplayerCoresAvailable(settingsPrimaryScope())
  } catch {
    return false
  }
}

/** The sidebar. Top-level pages, then groups: Language Models, Access, Gardens,
 *  Network, Editors / Fonts, Logs, Cores (Sidecars before 0.45.7; ids
 *  unchanged), 3rd Party Bots. Gardens sits right after Access (Rosson
 *  2026-10-15: "Move Gardens beneath Access").
 *  LLMs is a group from 0.45.7 (Rosson: "Group the LLM details under one
 *  section as well: LLMs · Tokens · Token Usage"): LLMs (id `agents`:
 *  default agent, launch bar, presets, CLI install), Tokens (id
 *  `llm-tokens`: the subscriptions and API tokens that were the LLMs page's
 *  right half) and Token Usage (id `token-usage`).
 *  Renamed 0.46 (Rosson: "change the "LLMs" section to say "Language
 *  Models" … call the first tab "models". Then do Subscriptions / Tokens.
 *  Then do Usage"; then 'Do "Subs / Tokens" (subscriptions is too long)'):
 *  Language Models → Models · Subs / Tokens · Usage; then the first tab became "Providers / Models" (Rosson 2026-10-16).
 *  Order flipped 2026-10-17 (Rosson: "put Subs / Tokens above Providers / Models"):
 *  Language Models → Subs / Tokens · Providers / Models · Usage. Ids unchanged, so deep links still land on the same pages.
 *  K2 Server split in two in 0.45.7 (Rosson): Access (who may get in and
 *  with what: Admin Access, User Access, User Templates, API Keys, Vault;
 *  the login log stays in Logs → Access Audit, which each Access page links
 *  to) and Network (how this server is reached: Tunnel, Custom Domains,
 *  Connected Servers, K2 Companion). External Data (was Data Sources) moved into Gardens;
 *  where the Gardens group is hidden (web) it is Network's last
 *  leaf, so it stays reachable. Local Grok Bots is 3rd Party Bots → Grok
 *  Bot. Old ids are unchanged, so deep links land on the same pages.
 *  `zenGardens`: show the Gardens group, which is
 *  `useZenGardensSettingsShown()` (where the Zen toggle shows, prd-zen-gardens-v1
 *  item 17). Gardens is its own group from 0.45.7 (Rosson: "give Gardens
 *  their own section … like K2 Server and Logs"): Gardens (list, lock,
 *  sync, theme, folder), Local Data, then External Data (0.45.7, Rosson: was Widget data and Data Sources).
 *  0.46.3 (Rosson 2026-10-23): no Gardens group any more. Gardens is ONE
 *  page beneath Tickets (master-detail like Apps); each Garden's pane shows
 *  its Local Data and External Data, and "Not in a Garden" the rest; the
 *  old section ids land there (gardens-landing.ts). Tickets sits directly beneath Projects
 *  (0.45.4, Rosson). `notifications`: the window's
 *  server reports `thread-push-v1`; Notifications sits directly after General
 *  (prd-thread-push-notifications-v1 §9). */
export function settingsNav({
  zenGardens,
  notifications = false,
}: {
  zenGardens: boolean
  notifications?: boolean
}): NavBlock[] {
  const hideTunnel = isAirgap()
  const blocks: NavBlock[] = [
    ...(yourProfileShown() ? ([{ kind: 'item', id: 'your-profile' as const, label: 'Your profile' }] satisfies NavBlock[]) : []),
    { kind: 'item', id: 'general', label: 'General' },
    ...(notifications
      ? ([{ kind: 'item', id: 'notifications' as const, label: 'Notifications' }] satisfies NavBlock[])
      : []),
    // plan-getting-started-settings-v1: start setup again, and Kessel, on a
    // server already in use. Every person sees it.
    { kind: 'item', id: 'getting-started', label: 'Getting started' },
    { kind: 'item', id: 'styles', label: 'Themes' },
    { kind: 'item', id: 'projects', label: 'Workspaces / Agents' },
    { kind: 'item', id: 'project-groups', label: 'Projects' },
    { kind: 'item', id: 'tickets', label: 'Tickets' },
    // 0.46.3 (Rosson 2026-10-23): Gardens is one page, beneath Tickets; each
    // Garden's pane holds its Local Data and External Data, and "Not in a
    // Garden" the rest (see gardens-landing.ts).
    ...(zenGardens ? ([{ kind: 'item', id: 'zen-gardens' as const, label: 'Gardens' }] satisfies NavBlock[]) : []),
    { kind: 'item', id: 'context-catalog', label: 'Context Catalog' },
    // prd-org-chart-v1 §6.5: the Org Chart's switch (off by default) and its
    // night. Below Context Catalog: Gardens stays directly beneath Tickets.
    { kind: 'item', id: 'org-chart', label: 'Org Chart', beta: true },
    { kind: 'item', id: 'email-link', label: 'Email Link' },
    // Sew 0.10.2: this computer's microphone in calls (noise removal).
    { kind: 'item', id: 'voice', label: 'Voice' },
    ...(webFeatures.permissions
      ? ([{ kind: 'item', id: 'permissions' as const, label: 'Accessibility' }] satisfies NavBlock[])
      : []),
    ...(import.meta.env.DEV
      ? ([{ kind: 'item', id: 'dictation-lab' as const, label: 'Dictation Lab (dev)' }] satisfies NavBlock[])
      : []),
    {
      kind: 'group',
      title: 'Language Models',
      items: [
        { id: 'llm-tokens', label: 'Subs / Tokens' },
        { id: 'agents', label: 'Providers / Models' },
        { id: 'token-usage', label: 'Usage' },
      ],
    },
    {
      kind: 'group',
      title: 'Access',
      items: [
        { id: 'k2-access', label: 'Admin Access' },
        { id: 'people', label: 'User Access', beta: true },
        { id: 'user-templates', label: 'User Templates', beta: true },
        { id: 'api-tokens', label: 'API Keys' },
        { id: 'vault', label: 'Vault' },
        // Permission cards (Beta, prd-agent-settings-cards-v1 §2.1): the
        // owner's global switch, each agent's switch, Waiting on you.
        { id: 'permission-cards', label: 'Permission Cards', beta: true },
        // prd-remote-desktop-tab-v1 §8: this computer's screen in a Desktop
        // tab; only with `remote-desktop-v1` (remoteDesktopShown).
        { id: 'remote-desktop', label: 'Remote Desktop', beta: true, hide: !remoteDesktopShown() },
      ],
    },
    {
      kind: 'group',
      title: 'Network',
      items: [
        { id: 'k2-connect', label: 'Tunnel', hide: hideTunnel },
        { id: 'domains', label: 'Custom Domains' },
        { id: 'connections', label: 'Connected Servers' },
        { id: 'companion', label: `${PRODUCT_NAME} Companion` },
        // homes-sync-v1 (0.46.1): your groups between this computer and your
        // phone; the devices syncing from this server, with Remove.
        { id: 'homes-sync', label: 'Home Sync' },
        // No Gardens page here (web): External Data stays reachable.
        ...(zenGardens ? [] : [{ id: 'data-sources' as const, label: 'External Data' }]),
      ],
    },
    {
      kind: 'group',
      title: 'Editors / Fonts',
      items: [
        { id: 'terminal', label: 'Terminal' },
        { id: 'code-editor', label: 'Code' },
        // Rosson 2026-10-15: Key Bindings lives with the editors.
        { id: 'keybindings', label: 'Key Bindings' },
        { id: 'editors', label: 'Defaults' },
      ],
    },
    {
      kind: 'group',
      title: 'Logs',
      items: [
        { id: 'wake-scheduler', label: 'Heartbeats' },
        // K2 Design: Jobs is its own page under Heartbeats.
        { id: 'jobs', label: 'Jobs', beta: true },
        { id: 'timer', label: 'Timer' },
        { id: 'access-audit', label: 'Access Audit' },
        // The SOC 2 report card (no "Audit" in its name).
        { id: 'compliance', label: 'Compliance' },
      ],
    },
    {
      kind: 'group',
      title: 'Cores',
      items: [
        { id: 'email-hosting', label: 'Email Hosting' },
        // Email Notifications part 2, N8: senders, pauses, agent notices, suppressions.
        { id: 'email-notifications', label: 'Email Notifications' },
        // OA2 (prd-ocmail-admin-in-k2-v1): the mailbox access log (Mail page + agent tabs).
        { id: 'email-reader-log', label: 'Email Reader Log' },
        // Sew, run on this box (Rosson 2026-10-15): the S32 K27 page (`k2 hostchat` headless).
        { id: 'sew', label: 'Chat / Voice' },
        // prd-k2-voice-rooms-v1 §3.3: only with the preview on (voiceRoomsShown).
        { id: 'voice-rooms', label: 'Voice Rooms', beta: true, hide: !voiceRoomsShown() },
        // Rosson 2026-10-15: Compute is a core (it sits on the runtime), between Chat Hosting and Database.
        { id: 'compute', label: 'Compute', beta: true },
        { id: 'data', label: 'Database' },
        // prd-multiplayer-cores-settings-v1 §1.1: one switch per multiplayer
        // core (with `docs-cores-v1`), between Database and Apps. Always shown:
        // the new editors' per-computer switches live here on every server.
        { id: 'multiplayer', label: 'Multiplayer', beta: true },
        { id: 'skin-access', label: 'Apps', beta: true },
        // 0.46.1 door: held App requests, right under Apps (Settings → Apps → Approvals).
        { id: 'app-approvals', label: 'App Approvals' },
      ],
    },
    {
      kind: 'group',
      title: '3rd Party Bots',
      items: thirdPartyBotLeaves(),
    },
  ]
  return blocks
}

/** Every Settings search entry this client has (agentic sections always
 *  included). The profile panel's search reads it too (settings-search-both). */
export function allSettingEntries(): SettingEntry[] {
  return [
    ...GENERAL_MANIFEST,
    ...GETTING_STARTED_MANIFEST,
    ...TOKEN_USAGE_MANIFEST,
    ...STYLES_MANIFEST,
    ...WORKSPACE_SETTINGS_MANIFEST,
    ...PROJECTS_MANIFEST,
    // Postal (Beta): the workspace tab's rows only while the server's
    // switch is on; the switch itself (General → Server) always.
    ...(postalFeatureOn() ? POSTAL_MANIFEST : []),
    ...POSTAL_SERVER_MANIFEST,
    ...PROJECT_GROUPS_MANIFEST,
    ...TICKETS_MANIFEST,
    ...ORG_CHART_MANIFEST,
    ...(threadPushAvailable() ? NOTIFICATIONS_MANIFEST : []),
    ...CONTEXT_CATALOG_MANIFEST,
    ...(zenAvailable() ? ZEN_GARDENS_MANIFEST : []),
    ...(zenAvailable() ? ZEN_WIDGET_DATA_MANIFEST : []),
    ...AGENT_SKILLS_MANIFEST,
    ...HEARTBEATS_MANIFEST,
    ...TERMINAL_MANIFEST,
    ...CODE_EDITOR_MANIFEST,
    ...EDITORS_MANIFEST,
    ...AGENTS_MANIFEST,
    ...LLM_TOKENS_MANIFEST,
    ...KEYBINDINGS_MANIFEST,
    ...TIMER_MANIFEST,
    ...ACCESS_AUDIT_MANIFEST,
    ...COMPLIANCE_MANIFEST,
    ...COMPANION_MANIFEST,
    ...HOMES_SYNC_MANIFEST,
    ...CONNECTIONS_MANIFEST,
    ...K2_CONNECT_MANIFEST,
    ...DOMAINS_MANIFEST,
    ...API_TOKENS_MANIFEST,
    ...VAULT_MANIFEST,
    ...PERMISSION_CARDS_MANIFEST,
    ...DATA_SOURCES_MANIFEST,
    ...LOCAL_GROKBOTS_MANIFEST,
    ...EMAIL_HOSTING_MANIFEST,
    ...EMAIL_NOTIFICATIONS_MANIFEST,
    ...MAIL_READER_LOG_MANIFEST,
    ...SEW_MANIFEST,
    ...VOICE_MANIFEST,
    ...(voiceRoomsShown() ? VOICE_ROOMS_MANIFEST : []),
    ...EMAIL_LINK_MANIFEST,
    ...DATA_MANIFEST,
    ...COMPUTE_MANIFEST,
    ...(multiplayerShown() ? MULTIPLAYER_MANIFEST : []),
    ...EDITOR_PREVIEW_MANIFEST,
    ...(multiplayerShown() ? SAVE_IMMEDIATELY_MANIFEST : []),
    ...(remoteDesktopShown() ? REMOTE_DESKTOP_MANIFEST : []),
    ...APPS_SERVER_MANIFEST,
    ...APPS_RESOURCES_MANIFEST,
    ...SKIN_ACCESS_MANIFEST,
    ...APP_APPROVALS_MANIFEST,
    ...COMING_SOON_BOTS_MANIFEST,
    ...PEOPLE_MANIFEST,
    ...USER_TEMPLATES_MANIFEST,
    ...WAKE_SCHEDULER_MANIFEST,
    ...JOBS_MANIFEST,
    ...(webFeatures.permissions ? PERMISSIONS_MANIFEST : []),
    ...(import.meta.env.DEV ? DICTATION_LAB_MANIFEST : []),
  ]
}

// ── Main Settings component ──────────────────────────────────────────
// This component is a router only — each section lives in its own file
// under ./sections/. Navigation callers (update toasts, "jump to
// settings" buttons, workspace-relation shortcuts) use
// `useSettingsStore.setState({ activeSection: '<id>' })` — the section
// IDs here are the stable contract.
export default function Settings(): React.JSX.Element {
  const topBar = useTopBarFit()
  // The nav follows a click at once (navSection); the content swaps in a
  // transition (activeSection), so the old section stays up until the new
  // one has rendered.
  const navSection = useSettingsStore((s) => s.activeSection)
  const activeSection = useDeferredValue(navSection)
  // 0.46.4: held App requests waiting on this server (the nav badge).
  const appApprovalsPending = useAppApprovalsStore((s) => s.pending)
  const setSection = useSettingsStore((s) => s.setSection)
  const closeSettings = useSettingsStore((s) => s.closeSettings)
  // The Settings split (switch on): pages above your role on the picked server aren't listed.
  const cogRole = useCogRole()
  useCogSectionFallback(cogRole, navSection, setSection)
  const [searchOpen, setSearchOpen] = useState(false)
  // The Gardens group shows where the Zen toggle shows. Read this
  // computer's Gardens once per open so a daemon without them hides it.
  const zenGardensShown = useZenGardensSettingsShown()
  // Thread push (0.45.5): only on a server that reports `thread-push-v1`.
  const notificationsShown = threadPushAvailable()
  // Remote desktop: only on a server that reports `remote-desktop-v1`.
  const remoteDesktopPageShown = remoteDesktopShown()
  // Settings split (local switch): what the profile panel has leaves the cog.
  const cogNav = useMemo<CogNavOptions>(() => ({ panelOn: profilePanelOn() }), [])
  // Garden access (always on from 0.46.3): pages read the daemon's answer
  // from this store; read it with the Gardens list, once per open.
  useEffect(() => {
    if (zenAvailable()) {
      void loadZenSettings()
      void loadGardenAccessSwitch()
    }
  }, [])

  // Flat manifest across every section (agentic sections always included).
  const allEntries = useMemo<SettingEntry[]>(allSettingEntries, [])
  // Less what the profile panel has, and nothing above your role (switch on);
  // the panel's rows are found too, labelled Your settings (settings-search-both).
  const serverName = useConnectHostStore((s) => (s.activeHost === 'local' ? THIS_COMPUTER_LABEL : s.activeHost.label))
  const shownEntries = useMemo(() => searchBoth(allEntries, { panelOn: cogNav.panelOn, cog: cogRole, serverName }), [allEntries, cogNav, cogRole, serverName])
  // A narrow window (switch on): the nav is a list, and a page drills in.
  const shellRef = useRef<HTMLDivElement>(null)
  const drill = useSettingsDrill(cogNav.panelOn, shellRef, () => `[data-settings-nav="${useSettingsStore.getState().activeSection}"]`, lastOpenedSection() !== null)
  const drillEscape = drill.escape

  // Hosted web: if a prior session left activeSection on amputated
  // Permissions, bounce to General so the content pane isn't blank.
  // Air-gap: Tunnel (k2-connect) hits Supabase — land on Connected Servers.
  useEffect(() => {
    if (!webFeatures.permissions && activeSection === 'permissions') {
      setSection('general')
    }
    if (isAirgap() && activeSection === 'k2-connect') {
      setSection('connections')
    }
    // No Zen in this client (web, Focus or ticket windows): no Gardens group.
    if (!zenAvailable() && (activeSection === 'zen-gardens' || activeSection === 'zen-widget-data')) {
      setSection('general')
    }
    // A server without Thread push has no Notifications page.
    if (!notificationsShown && activeSection === 'notifications') {
      setSection('general')
    }
    // A server without the desktop routes has no Remote Desktop page.
    if (!remoteDesktopPageShown && activeSection === 'remote-desktop') {
      setSection('general')
    }
    // 0.46.3: Local Data and External Data live in Settings → Gardens on a
    // client with Gardens; an old deep link lands there ("Not in a Garden"
    // unless a search result already asked for a Garden).
    if (zenGardensShown && GARDEN_DATA_SECTIONS.has(activeSection)) {
      const { section, landing } = gardensLandingFor(activeSection, null, true)
      if (landing && !useGardensLandingStore.getState().landing) requestGardensLanding(landing)
      setSection(section)
    }
  }, [activeSection, setSection, notificationsShown, remoteDesktopPageShown, zenGardensShown])

  useEffect(() => {
    const handler = (e: KeyboardEvent): void => {
      if (e.key === 'Escape' && !searchOpen) {
        // A dialog open on top of Settings owns this Esc (settings-esc.ts).
        if (escOwnedByDialog(e)) return
        e.preventDefault()
        if (drillEscape()) return
        closeSettings()
        return
      }
      // CMD/CTRL+F opens the search palette from anywhere inside Settings.
      // Using capture so editor/input fields don't swallow it first.
      if ((e.metaKey || e.ctrlKey) && e.key === 'f' && !searchOpen) {
        e.preventDefault()
        setSearchOpen(true)
      }
    }
    window.addEventListener('keydown', handler)
    return () => window.removeEventListener('keydown', handler)
  }, [closeSettings, searchOpen, drillEscape])

  // Jump to a picked entry: switch section, then next frame scroll the
  // matching `data-settings-id` row into view and pulse-highlight it
  // so the user's eye lands on the right control.
  const handlePick = useCallback((entry: SettingEntry) => {
    setSearchOpen(false)
    if (entry.panelPage && pickPanelEntry(entry)) return
    // A General sub-tab, or the Workspace settings page of Workspaces /
    // Agents: search entries carry a group so we open the right tab or page
    // before scrolling to the row.
    const page = searchPickPage(entry)
    if (page.generalSubTab) useSettingsStore.setState({ generalSubTab: page.generalSubTab })
    if (page.projectsPage) useSettingsStore.setState({ projectsPage: page.projectsPage })
    if (page.workspaceTab) {
      // A setting inside one workspace: open the one you were last in (else
      // the first) on the tab that holds it.
      const projectId = lastOpenedProject() ?? useProjectsStore.getState().projects[0]?.id ?? null
      useSettingsStore.setState({ initialProjectId: projectId, initialWorkspaceTab: page.workspaceTab })
    }
    // Local Data / External Data results land on Settings → Gardens (with
    // their Garden when they know it) on a client with Gardens.
    const { section, landing } = gardensLandingFor(entry.section, entry.garden, zenGardensShown)
    if (landing) requestGardensLanding(landing)
    setSection(section)
    // Scroll once the new section has replaced the old one (settings-reveal).
    revealSetting(entry.id)
  }, [setSection, zenGardensShown])

  return (
    <div className="flex flex-col h-full w-full min-h-0 bg-[var(--color-bg)]">
      {/* Top-bar — same left cluster as the other pages so Agents /
          Projects / Tickets stay reachable (settings cog is the
          selected tab). */}
      <Surface
        ref={topBar.bar}
        role2="surface" data-chrome="bar"
        bordered={false}
        className="flex items-center justify-between border-b border-[var(--color-border)] px-3 select-none flex-shrink-0"
        onMouseDown={titleBarDragOnMouseDown}
        onDoubleClick={titleBarOnDoubleClick}
        onContextMenu={titleBarOnContextMenu}
        style={{ height: TOPBAR_HEIGHT_CSS, minHeight: TOPBAR_HEIGHT_CSS }}
      >
        <div
          ref={topBar.left}
          className="flex items-center [&>*]:shrink-0"
          style={{ minWidth: topBarLeftClusterMinWidth(), gap: TRAFFIC_LIGHT_CLUSTER_GAP_PX }}
        >
          <DesktopChromeLeft />
          <K2MarkButton />
          <PageTabs />
          {/* K2 server switcher (Local / saved servers / add) */}
          <ServerSwitcher />
        </div>
        {/* Narrow (a small window, zoomed in), the bar gives way before
            the clusters overlap (TopBar/top-bar-fit). */}
        <div ref={topBar.right} className="flex-shrink-0 self-stretch flex items-center">
          <DesktopChromeRight>
            <TopBarUtilities />
          </DesktopChromeRight>
        </div>
      </Surface>

      <div ref={shellRef} data-settings-shell="" data-narrow={drill.narrow || undefined} className={`flex ${drill.narrow ? 'flex-col' : ''} flex-1 w-full min-h-0`}>
      {/* Left nav */}
      <div data-material="tile" data-clip="" data-drill-pane="list" className={`${drill.narrow ? (drill.drilled ? 'hidden' : 'flex flex-1 w-full') : 'flex w-48'} flex-shrink-0 border-r border-[var(--color-border)] bg-[var(--color-bg-surface)] flex-col min-h-0`}>
        <div className="flex items-center justify-between px-4 py-3 border-b border-[var(--color-border)] flex-shrink-0">
          {cogRole.on ? <CogServerTitle /> : <span className="type-name text-[var(--color-text-secondary)] uppercase tracking-wider">
            Settings
          </span>}
          <button
            onClick={() => setSearchOpen(true)}
            className="flex items-center justify-center w-5 h-5 text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] transition-colors cursor-pointer no-drag"
            title="Search settings (⌘F)"
          >
            <svg className="w-3.5 h-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round">
              <circle cx="11" cy="11" r="8" />
              <line x1="21" y1="21" x2="16.65" y2="16.65" />
            </svg>
          </button>
        </div>
        <nav className="settings-nav-scroll flex-1 py-1 overflow-y-scroll overflow-x-hidden">
          {navForRole(visibleSettingsNav(settingsNav({ zenGardens: zenGardensShown, notifications: notificationsShown }), cogNav), cogRole).map((block) => {
            if (block.kind === 'item') {
              return (
                <SettingsNavButton
                  key={block.id}
                  id={block.id}
                  label={block.label}
                  beta={block.beta}
                  narrow={drill.narrow}
                  active={navSection === block.id}
                  onClick={() => {
                    setSection(block.id)
                    drill.open()
                  }}
                />
              )
            }
            const items = block.items.filter((it) => !it.hide)
            if (items.length === 0) return null
            return (
              <div key={block.title} className="mt-2 first:mt-0">
                <div className="px-4 pt-2 pb-1 type-section uppercase tracking-wider text-[var(--color-text-muted)]">
                  {block.title}
                </div>
                {items.map((it) => {
                  if (it.soon || !it.id) {
                    return (
                      <div
                        key={it.label}
                        data-settings-soon={it.label}
                        className="w-full text-left pl-7 pr-2.5 py-1.5 type-control text-[var(--color-text-muted)] flex items-center justify-between"
                      >
                        <span>{it.label}</span>
                        {/* The same right-hand SOON tag as 3rd Party Bots (Rosson 2026-10-15). */}
                        <Tag tone="muted" className="ml-auto">SOON</Tag>
                      </div>
                    )
                  }
                  const id = it.id
                  return (
                    <SettingsNavButton
                      key={id}
                      id={id}
                      label={it.label}
                      nested
                      beta={it.beta}
                      comingSoon={it.comingSoon}
                      count={id === 'app-approvals' ? appApprovalsPending : undefined}
                      narrow={drill.narrow}
                      active={navSection === id}
                      onClick={() => {
                        setSection(id)
                        drill.open()
                      }}
                    />
                  )
                })}
              </div>
            )
          })}
        </nav>
        {cogRole.on && <CogRoleFoot cog={cogRole} />}
        <div className="px-4 py-3 border-t border-[var(--color-border)] flex-shrink-0">
          <button
            onClick={closeSettings}
            className="flex items-center gap-2 type-control text-[var(--color-text-primary)] hover:text-[var(--color-text-primary)] no-drag cursor-pointer"
          >
            &larr; Back
            <span className="type-hint text-[var(--color-text-muted)]">Esc</span>
          </button>
        </div>
      </div>

      {/* Content area */}
      {drill.drilled && <DrillBackBar backLabel="Settings" title={sectionLabel(navSection)} onBack={drill.back} />}
      <CogRoleContext.Provider value={cogRole}>
      <div
        data-material="tile"
        data-drill-pane="page"
        data-settings-shown={activeSection}
        aria-busy={activeSection !== navSection || undefined}
        className={`${drill.narrow && !drill.drilled ? 'hidden' : ''} flex-1 min-h-0 relative ${
          activeSection === 'general' ||
          activeSection === 'styles' ||
          activeSection === 'projects' ||
          activeSection === 'project-groups' ||
          activeSection === 'context-catalog' ||
          activeSection === 'zen-gardens' ||
          activeSection === 'k2-connect' ||
          activeSection === 'wake-scheduler' ||
          activeSection === 'k2-access' ||
          activeSection === 'connections' ||
          activeSection === 'agents' ||
          activeSection === 'email-hosting' ||
          activeSection === 'sew' ||
          activeSection === 'email-link' ||
          activeSection === 'data' ||
          activeSection === 'skin-access' ||
          activeSection === 'people' ||
          activeSection === 'user-templates'
            ? 'overflow-hidden p-0'
            : activeSection === 'dictation-lab'
              ? 'overflow-hidden p-6'
              : 'overflow-y-auto p-6'
        }`}
      >
        {activeSection === 'general' && (
          /* General owns its own chrome (title + tabs) and scroll. Connected
             to another server, it adds the Connected server card as a
             second column (GeneralRemoteHostPanel). */
          <div className="h-full min-h-0 overflow-hidden flex flex-col">
            <GeneralSection only={cogHalf('general', cogNav)} />
          </div>
        )}
        {activeSection === 'token-usage' && (
          <SectionErrorBoundary>
            <TokenUsageSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'styles' && (
          <SectionErrorBoundary>
            <StylesSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'terminal' && <TerminalSection only={cogHalf('terminal', cogNav)} />}
        {activeSection === 'code-editor' && <CodeEditorSettingsSection />}
        {activeSection === 'editors' && (
          <SectionErrorBoundary>
            <EditorsSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'agents' && (
          <SectionErrorBoundary>
            <AgentsSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'llm-tokens' && (
          <SectionErrorBoundary>
            <LlmTokensSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'keybindings' && <KeybindingsSection only={cogHalf('keybindings', cogNav)} />}
        {activeSection === 'timer' && (
          <SectionErrorBoundary>
            <TimerSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'access-audit' && (
          <SectionErrorBoundary>
            <AccessAuditSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'compliance' && (
          <SectionErrorBoundary>
            <ComplianceSection scope={settingsPrimaryScope()} />
          </SectionErrorBoundary>
        )}
        {activeSection === 'companion' && (
          <SectionErrorBoundary>
            <CompanionSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'homes-sync' && (
          <SectionErrorBoundary>
            <HomesSyncSection />
          </SectionErrorBoundary>
        )}
        {(activeSection === 'k2-connect' ||
          activeSection === 'k2-access' ||
          activeSection === 'connections') && (
          <SectionErrorBoundary>
            {/* Host | Servers primary tabs (full width). Deep-link
                `connections` opens Servers; `k2-connect` opens Host. */}
            <K2ConnectSettingsShell section={activeSection} />
          </SectionErrorBoundary>
        )}
        {activeSection === 'domains' && (
          <SectionErrorBoundary>
            <DomainsSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'people' && (
          <SectionErrorBoundary>
            <PeopleSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'user-templates' && (
          <SectionErrorBoundary>
            <UserTemplatesSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'api-tokens' && (
          <SectionErrorBoundary>
            <ApiTokensSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'vault' && (
          <SectionErrorBoundary>
            <VaultSection scope={settingsPrimaryScope()} />
          </SectionErrorBoundary>
        )}
        {activeSection === 'permission-cards' && (
          <SectionErrorBoundary>
            <PermissionCardsSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'data-sources' && (
          <SectionErrorBoundary>
            <DataSourcesSection />
          </SectionErrorBoundary>
        )}
        {COMING_SOON_BOTS.some((b) => b.id === activeSection) && (
          <SectionErrorBoundary>
            <ComingSoonBotSection id={activeSection} />
          </SectionErrorBoundary>
        )}
        {activeSection === 'local-grokbots' && (
          <SectionErrorBoundary>
            <LocalGrokBotsSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'projects' && (
          <SectionErrorBoundary>
            <ProjectsSection only={cogHalf('projects', cogNav)} />
          </SectionErrorBoundary>
        )}
        {activeSection === 'project-groups' && (
          <SectionErrorBoundary>
            <ProjectGroupSettings />
          </SectionErrorBoundary>
        )}
        {activeSection === 'getting-started' && (
          <SectionErrorBoundary>
            <GettingStartedSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'tickets' && (
          <SectionErrorBoundary>
            <TicketsSection />
          </SectionErrorBoundary>
        )}
        {notificationsShown && activeSection === 'notifications' && (
          <SectionErrorBoundary>
            <NotificationsSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'context-catalog' && (
          <SectionErrorBoundary>
            <ContextCatalogSection />
          </SectionErrorBoundary>
        )}
        {zenAvailable() && activeSection === 'zen-gardens' && (
          <SectionErrorBoundary>
            <ZenGardensSection />
          </SectionErrorBoundary>
        )}
        {zenAvailable() && activeSection === 'zen-widget-data' && (
          <SectionErrorBoundary>
            <ZenWidgetDataSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'email-hosting' && (
          <SectionErrorBoundary>
            <EmailHostingSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'email-notifications' && (
          <SectionErrorBoundary>
            <EmailNotificationsSection scope={settingsPrimaryScope()} />
          </SectionErrorBoundary>
        )}
        {activeSection === 'email-reader-log' && (
          <SectionErrorBoundary>
            <MailReaderLogSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'sew' && (
          <SectionErrorBoundary>
            <SewSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'voice' && (
          <SectionErrorBoundary>
            <VoiceSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'voice-rooms' && (
          <SectionErrorBoundary>
            <VoiceRoomsSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'email-link' && (
          <SectionErrorBoundary>
            {/* h-full so Gmail OAuth BrowserPane dock gets a real height. */}
            <div className="h-full min-h-0 flex flex-col">
              <EmailLinkSection />
            </div>
          </SectionErrorBoundary>
        )}
        {activeSection === 'data' && (
          <SectionErrorBoundary>
            <DataSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'compute' && (
          <SectionErrorBoundary>
            <ComputeSection only={cogHalf('compute', cogNav)} />
          </SectionErrorBoundary>
        )}
        {remoteDesktopPageShown && activeSection === 'remote-desktop' && (
          <SectionErrorBoundary>
            <RemoteDesktopSection scope={settingsPrimaryScope()} />
          </SectionErrorBoundary>
        )}
        {activeSection === 'org-chart' && (
          <SectionErrorBoundary>
            <OrgChartSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'multiplayer' && (
          <SectionErrorBoundary>
            <MultiplayerSection only={cogHalf('multiplayer', cogNav)} />
          </SectionErrorBoundary>
        )}
        {activeSection === 'skin-access' && (
          <SectionErrorBoundary>
            <SkinAccessSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'app-approvals' && (
          <SectionErrorBoundary>
            <AppApprovalsSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'wake-scheduler' && (
          <SectionErrorBoundary>
            <WakeSchedulerSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'jobs' && (
          <SectionErrorBoundary>
            <JobsSection />
          </SectionErrorBoundary>
        )}
        {webFeatures.permissions && activeSection === 'permissions' && (
          <SectionErrorBoundary>
            <PermissionsSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'dictation-lab' && import.meta.env.DEV && (
          <SectionErrorBoundary>
            <DictationLabSection />
          </SectionErrorBoundary>
        )}
        {activeSection === 'your-profile' && <SectionErrorBoundary><YourProfileSection /></SectionErrorBoundary>}
      </div>
      </CogRoleContext.Provider>
      </div>

      {searchOpen && (
        <SettingsSearchModal
          entries={shownEntries}
          onPick={handlePick}
          onClose={() => setSearchOpen(false)}
          gardensPage={zenGardensShown}
        />
      )}
    </div>
  )
}

function SettingsNavButton({
  id,
  label,
  active,
  nested,
  beta,
  comingSoon,
  count,
  narrow = false,
  onClick,
}: {
  id: SettingsSection
  label: string
  active: boolean
  /** The narrow window's list: larger rows with a chevron. */
  narrow?: boolean
  nested?: boolean
  beta?: boolean
  comingSoon?: boolean
  /** A right-side count badge; 0 or absent hides it. */
  count?: number
  onClick: () => void
}): React.JSX.Element {
  return (
    <button
      type="button"
      data-settings-nav={id}
      aria-current={active ? 'page' : undefined}
      data-k2-chamfer="control"
      onClick={onClick}
      // The left margin and the scrollbar lane (.settings-nav-scroll) are the
      // same width, so the highlight is a whole shape with even insets. The
      // padding is 6px less than the header's, which keeps the labels aligned.
      className={`ml-1.5 w-[calc(100%-6px)] border-transparent rounded-[var(--radius-selector)] text-left flex items-center justify-between ${nested ? 'pl-[22px] pr-2.5' : 'px-2.5'} ${drillRowClass(narrow)} no-drag cursor-pointer transition-colors ${
        active
          ? 'bg-[var(--color-bg-elevated)] text-[var(--color-text-primary)]'
          : 'text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] hover:bg-[var(--color-bg-elevated)]'
      }`}
    >
      <span>{label}</span>
      {beta ? (
        <BetaTag className="ml-auto" />
      ) : null}
      {comingSoon ? (
        <Tag tone="muted" className="ml-auto">SOON</Tag>
      ) : null}
      {count && count > 0 ? (
        <span
          data-settings-badge={id}
          aria-label={`${count} waiting`}
          className="ml-auto min-w-[16px] text-center type-badge px-1 py-0.5 rounded-[var(--radius-badge)] bg-[var(--color-accent-fill)] text-[var(--color-on-accent)]"
        >
          {count > 99 ? '99+' : count}
        </span>
      ) : null}
      {narrow ? <DrillChevron /> : null}
    </button>
  )
}
