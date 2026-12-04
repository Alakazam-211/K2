import { PrimaryRoom } from '@/components/Room/PrimaryRoom'
import { floatMaterial, MENU_LIST, MENU_ROW } from '@/components/ui/float-material'
import React from 'react'
import { useEffect, useState, useCallback, useRef, useMemo } from 'react'
import { useElementWidth } from '@/hooks/useElementWidth'
import { listen, emit } from '@tauri-apps/api/event'
import { invoke } from '@tauri-apps/api/core'
import { daemonCliGet, daemonCliPost, daemonCliPostQuery } from '@/lib/daemon-cli'
import { harnessLabel, harnessOfCommand, movePinnedChat, movePinnedChatMessage } from '@/lib/pinned-harness'
import { asArray } from '@/lib/as-array'
import { isBuiltinAgentType } from '@/lib/agent-type'
import {
  addRemoteConnection,
  removeRemoteConnection,
  reAddGoneRemoteConnection,
  canReAddGoneConnection,
  listRemoteConnections,
  type RemoteConnectionEntry,
} from '@/lib/federation'
import { agentDisplayName } from '@/lib/workspace-agent'
import { AddConnectionPicker } from './AddConnectionPicker'
import {
  AgentColorPicker,
  AgentDisplayNameField,
  AgentHandleField,
  AgentPictureControls,
} from '@/components/AgentIdentity/AgentIdentityFields'
import { onAgentIdentityChanged } from '@/stores/session-events'
import { agentIdentityDisplayName, agentIdentityMatchesPath, workspaceAgentLabel } from '@/lib/agent-identity'
import { useSettingsStore } from '@/stores/settings'
import { useProjectsStore, noteOptimisticProjectsMutationSuccess, type ProjectWithWorkspaces } from '@/stores/projects'
import { useFocusGroupsStore } from '@/stores/focus-groups'
import { usePresetsStore, parseCommand } from '@/stores/presets'
import { useResolvedAgentCommand } from '@/hooks/useResolvedAgentCommand'
import { useTabsStore } from '@/stores/tabs'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { pickWorkspaceFolder } from '@/lib/pick-workspace-folder'
import ProjectAvatar from '@/components/Sidebar/ProjectAvatar'
import AgentIcon from '@/components/AgentIcon/AgentIcon'
import { AgentPersonaEditor } from '@/components/AgentPersonaEditor/AgentPersonaEditor'
import { AIFileEditor } from '@/components/AIFileEditor/AIFileEditor'
import { buildEditorAgentArgs } from '@/lib/editor-agent-args'
import Markdown from '@/components/Markdown/Markdown'
import remarkGfm from 'remark-gfm'
import { CodeEditor } from '@/components/FileViewerPane/CodeEditor'
import { CustomThemeCreator } from '../CustomThemeCreator'
import { useToastStore } from '@/stores/toast'
import { AVATAR_ROUND, SETTING_FIELD_WIDTH, SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveError, SaveNote, SettingDropdown, SettingRow, SettingSwitchRow, SettingsGroup, useSaveStatus, SETTING_LIST_ROW_HOVER, SETTING_LIST_ROW_BAND } from '../controls/SettingControls'
import { RemindersList } from '@/components/HeartbeatsPanel/RemindersList'
import { MailWatchPanel } from './MailWatchPanel'
import { showContextMenu } from '@/lib/context-menu'
import { SectionErrorBoundary } from '../SectionErrorBoundary'
import type { SettingEntry } from '../searchManifest'
import { SaveTemplateRow } from '@/components/AgentTemplates/SaveTemplateSheet'
import { useRemoveWorkspaceDialogStore } from '@/stores/remove-workspace-dialog'
import { HeartbeatsPanel, HistoryPanel, WakeupEditor, type HeartbeatRow } from './HeartbeatsSection'
import { ContextStackEditor, type ContextEditTarget } from './ContextStackEditor'
import { WikiLocationPanel } from './WikiLocationPanel'
import { RoleSkillEditor } from './RoleSkillEditor'
import { CanonicalAgentModal } from './CanonicalAgentModal'
import { type HarnessProbe } from './canonicalState'
import { RoleSkillButton, CanonicalAgentButton } from './CanonicalAgentButtons'
import { WorkspaceApiKeysPanel } from './ApiTokensSection'
import { FederatedConnectionRow } from './FederatedConnectionRow'
import { fetchViewerRole } from '@/components/Presence/PresenceKickButton'
import { HideApiSessionsToggle } from '@/components/WorkspacePanel/HideApiSessionsToggle'
import { WorkspaceCompletionSoundToggle } from '@/components/WorkspacePanel/WorkspaceCompletionSoundToggle'
import { WorkspaceTabsSettings } from '@/components/Settings/PinnedTabSettingRows'
import { FolderTrustRow } from './FolderTrustRow'
import { BypassConsentRow } from './BypassConsentRow'
import { AgentEmailNoticesRow } from './AgentEmailNoticesRow'
import { WorkspacePhonePushToggle } from '@/components/WorkspacePanel/WorkspacePhonePushToggle'
import { workspaceGrantSlug } from './api-keys-api'
import { setSqlDbAgentAccess, setWorkspaceDbUpgrade } from './data-api'
import { primaryScope } from '@/kessel/server-scope'
import { MailAddressCapLine } from './MailAddressCapLine'
import { EmptyRow, LoadingRow } from './settingsListRows'
import { VIRTUAL_DESKTOP_FEATURE } from '@/components/Desktop/desktop-state'
import { RemoteInstructToggle } from '../shared/RemoteInstructToggle'
import { BetaTag, Button, Callout, Input, OverflowMenu, SearchField, Spinner, Surface, Tag, Toggle } from '@/components/ui'
import { WorkspaceLlmTokens } from '../shared/LlmLoginPicker'
import { computeErrorMessage, setWorkspaceComputeManage, setWorkspaceComputeOperate, setWorkspaceComputeSwitch } from './compute-api'
import { metaChordLabel } from '@/lib/shortcut-label'
import { RowDropLine, dropLineY, dropTargetIndex, pointerInside, reorderedZoneIds } from '@/components/Sidebar/row-drag-reorder'
import { AgentHandoffAcceptFrom } from './HandoffAcceptFrom'
import { AgentHandoffSendAllow } from './HandoffSendAllow'
import { AgentAppsAccess } from './AgentAppsAccess'
import { AgentPermissionCardsRow, AskedChip, PermissionAsksProvider } from './PermissionCardsSection'
import { AgentsManageOrgChartToggle } from './AgentsManageOrgChartToggle'
import { ADMIN_AGENTS_FEATURE, ADMIN_AGENT_LABEL, AgentAdminAgentToggle } from './AgentAdminAgentToggle'
import { AgentsReadTranscriptsToggle } from './AgentsReadTranscriptsToggle'
import { AgentsVirtualDesktopToggle } from './AgentsVirtualDesktopToggle'
import { AgentRootRow } from './AgentRootRow'
import { useGardenAccessSwitchStore } from '@/lib/zen/garden-access-api'
import { modelSuggestionsForAgent } from '@/lib/model-choices'
import { WorkspaceSettingsPage } from './WorkspaceSettingsPage'
import { FRIENDS_TAB_LABEL, PostalTab } from './PostalTab'
import { usePostalTabShown } from './postal-api'
import {
  WORKSPACE_SETTINGS_TABS,
  advancedSectionFor,
  lastOpenedProject,
  parseWorkspaceSettingsTab,
  rememberOpenedProject,
  type WorkspaceSettingsTab,
} from './workspace-tabs'
import { CLI_NAME, PRODUCT_NAME } from '@/lib/brand'
import { useTip } from '@/lib/tip'

/**
 * Plan B cross-window sync: the old Tauri `projects_update` /
 * `projects_detect_icon` / `projects_clear_icon` shims emitted
 * `sync:projects` from Rust so other windows re-fetch. Now that these go
 * through the host-aware daemon HTTP layer, re-emit the same event from
 * the renderer after each successful mutation. Fire-and-forget.
 */
function emitProjectsChanged(): void {
  void emit('sync:projects').catch((e) =>
    console.warn('[projects-section] sync:projects emit failed:', e),
  )
}

export const PROJECTS_MANIFEST: SettingEntry[] = [
  { id: 'projects.list', section: 'projects', label: 'Workspaces', description: 'Every workspace on this server, its focus group and its settings', keywords: ['workspaces', 'projects', 'focus groups'] },
  { id: 'projects.add', section: 'projects', label: 'New workspace', description: 'Add a folder as a workspace with its own agent', keywords: ['add', 'new', 'workspace', 'project', 'folder'] },
  { id: 'projects.context-stack', section: 'projects', label: 'Always-on context', description: 'What this agent always reads: its role, the project notes and any layers you add', keywords: ['context', 'stack', 'agents.md', 'project.md', 'persona', 'wiki', 'role.md', 'layers', 'always-on'] },
  { id: 'projects.heartbeat', section: 'projects', label: 'Heartbeats', description: 'When this agent wakes up on its own, and what it did', keywords: ['heartbeat', 'schedule', 'cron', 'hourly', 'scheduled'] },
  { id: 'projects.agents', section: 'projects', label: 'Project Agents', description: 'Agent personas and wake-up notes for this workspace', keywords: ['agent', 'persona', 'wakeup', 'create'] },
  { id: 'projects.worktrees', section: 'projects', label: 'Worktrees', description: 'The git worktrees this workspace has open, and ones on disk you can reopen', keywords: ['worktree', 'git', 'branch'] },
  { id: 'projects.wiki-location', section: 'projects', label: 'Wiki location', description: 'Approve a wiki that is a link to a folder elsewhere, so API keys and templates can add notes to it', keywords: ['wiki', 'obsidian', 'vault', 'link', 'symlink', 'approve', 'location'] },
  { id: 'projects.relations', section: 'projects', label: 'Connections', description: 'The workspaces and servers this agent can reach', keywords: ['relations', 'connected', 'connections', 'cross-workspace', 'links', 'federation'] },
  { id: 'projects.cursor-migrate', section: 'projects', label: 'Chat migrations', description: `Bring Cursor chats into ${PRODUCT_NAME}`, keywords: ['cursor', 'migrate', 'session', 'import'] },
  { id: 'projects.default-model', section: 'projects', label: 'Default model', description: 'The model new chats in this workspace start with', keywords: ['default model', 'opus', 'sonnet', 'workspace model'] },
  { id: 'projects.llm-logins', section: 'projects', label: 'LLM tokens', description: 'The subscription or API token this workspace\'s agents use for Claude, Codex, Grok or Gemini', keywords: ['token', 'tokens', 'subscription', 'api token', 'api key', 'server default', 'login', 'account', 'pin'] },
  { id: 'projects.tabs', section: 'projects', label: 'Tabs: Show the Design tab, Show the Mobile tab', description: 'Keep the Design and Mobile tabs pinned next to Chat and Inbox for this workspace. You can always open them from the + menu', keywords: ['tabs', 'pinned', 'design', 'mobile', 'phone', 'simulator', 'design mode', 'remove', 'bring back', 'show'] },
  { id: 'projects.force-model-on-resume', section: 'projects', label: 'Use the default model when a chat resumes', description: 'A chat you resume switches to this workspace\'s default model', keywords: ['resume', 'model', 'force', 'force model on resume'] },
  { id: 'projects.db-agent-create', section: 'projects', label: 'Let this agent create databases', description: 'It can make new databases; it can always use the ones this workspace owns or was granted', keywords: ['allow this agent to create databases', 'db_agent_access', 'create', 'passport', 'agent', 'write', 'database', 'sql'] },
  { id: 'projects.agents-can-manage-skin', section: 'projects', label: 'Build and run Apps', description: 'Apps (beta) for this agent: build and run its Apps, manage them end to end, manage their users, and what its Apps may use. The owner turns them on; an admin only off. Loosening the wall always asks you', keywords: ['agents_can_manage_skin', 'agents_can_manage_apps_full', 'app_cores', 'cores', 'apps', 'app', 'build', 'run', 'manage', 'end to end', 'database', 'files', 'rooms', 'thread', 'mail', 'sew', 'passport', 'agent', 'guests', 'roles', `${CLI_NAME} app access`] },
  { id: 'projects.agents-can-manage-app-users', section: 'projects', label: 'Let this agent manage its Apps\u2019 users', description: 'Its own Apps only: add and remove App users and test guests, passwords, email, names, unlock, roles and its own room, invites, the guests-rooms grant in its own room, App keys that manage users. Users it makes are tied to it. Never a box login. The owner turns it on and off', keywords: ['agents_can_manage_app_users', 'app_users', 'app users', 'test guests', 'users', 'guests', 'passwords', 'invites', 'guests-rooms', `${CLI_NAME} app access --users`] },
  { id: 'projects.agents-can-manage-agents', section: 'projects', label: 'Let this agent manage its sidecars', description: 'It can open and stop sidecars, its helper agents in this workspace. Sidecars can\u2019t do this themselves', keywords: ['manage its sidecars', 'allow hiring and managing agents', 'agents_can_manage_agents', 'agents_manage', 'sidecar', 'sidecars', 'helper', 'helpers', `${CLI_NAME} sidecar`, 'sessions open', 'agent', 'passport', 'manage agents'] },
  { id: 'projects.agents-can-hire-agents', section: 'projects', label: 'Let this agent hire agents', description: `It can hire new agents, each with its own workspace (${CLI_NAME} agent hire). Only its main session can; it passes on only switches it has itself, never database access or compute`, keywords: ['hire agents', 'hire', 'hiring', 'allow hiring and managing agents', 'agents_can_hire_agents', 'agents_hire', `${CLI_NAME} agent hire`, 'template', 'templates', 'new agent', 'new workspace', 'agent', 'passport'] },
  { id: 'projects.handoff-accept-from', section: 'projects', label: 'Secrets from other agents', description: 'Agents whose secrets go straight into this agent\'s vault; everything else waits for you', keywords: ['handoff', 'accept from', 'vault', 'secret', 'send secret', 'agent to agent'] },
  { id: 'projects.agents-can-manage-vault', section: 'projects', label: 'Let this agent manage server-wide secrets', description: 'It can share this server\'s secrets with other workspaces, never with itself', keywords: ['allow managing server-wide secrets', 'vault_manage', 'vault', 'secret', 'secrets', 'passport', 'agent', 'it agent'] },
  { id: 'projects.agents-can-use-compute', section: 'projects', label: 'Let this agent use compute nodes', description: 'It can run builds and tests on the machines switched on in Settings → Compute, and on ones added later', keywords: ['allow compute nodes', 'agents_can_use_compute', 'compute', 'compute nodes', 'node', 'machines', 'build', 'tests', `${CLI_NAME} compute`, 'passport', 'agent'] },
  { id: 'projects.agents-can-manage-compute', section: 'projects', label: 'Let this agent manage compute nodes', description: 'It can add, rename, pause, retire and route compute machines and grant them to any workspace, without asking. Turning compute on or off and removing a machine stay with you. Only the owner can switch it', keywords: ['allow managing compute nodes', 'agents_can_manage_compute', 'compute_manage', 'manage', 'compute', 'compute nodes', 'node', 'machines', 'enroll', 'confirm', 'grant', 'revoke', 'retire', `${CLI_NAME} compute`, 'passport', 'agent'] },
  { id: 'projects.agents-can-upgrade-postgres', section: 'projects', label: 'Let this agent manage Postgres versions', description: 'It can create databases on a chosen Postgres version, move them to a newer one and roll back. Deleting the old copy stays with you', keywords: ['allow this agent to manage postgres versions', 'agents_can_upgrade_postgres', 'db_upgrade', 'postgres', 'postgresql', 'pg', 'pg 17', 'version', 'major', 'upgrade', 'database', 'rollback', `${CLI_NAME} db upgrade`, 'live', 'dual-run', 'agent'] },
  { id: 'projects.agents-can-request-permissions', section: 'projects', label: 'Let this agent ask for permission', description: 'Beta: it can post a card in its Thread asking you or an admin to change a setting; nothing changes until someone allows it', keywords: ['can ask for permission cards', 'agents_can_request_permissions', 'permission_cards', 'permission cards', 'permission', 'card', 'ask', 'request', 'approve', 'beta', `${CLI_NAME} permission`, 'agent', 'can ask its person', 'can ask for admin permission', 'general_cards', 'agents_can_ask_person', 'general cards', 'admin permission cards', 'two kinds of card'] },
  { id: 'projects.agents-can-refresh-chat', section: 'projects', label: 'Let this agent refresh its pinned chat', description: 'It can start a fresh pinned chat when its chat goes stale; the old chat stays in Chat history. Off: it asks you first', keywords: ['can refresh its own pinned chat', 'agents_can_refresh_chat', 'chat_refresh', 'refresh', 'pinned chat', 'new chat', `${CLI_NAME} agent refresh`, 'chat.refresh', 'stale'] },
  { id: 'projects.agents-can-operate-compute', section: 'projects', label: 'Let this agent operate compute nodes', description: 'It can pause, resume, update and restart your compute machines without asking; changes that need full control of a machine still ask you', keywords: ['allow this agent to operate compute nodes', 'agents_can_operate_compute', 'compute_operate', 'operate', 'compute', 'compute nodes', 'node', 'machines', 'pause', 'update', `${CLI_NAME} compute`, 'passport', 'agent'] },
  { id: 'projects.agents-can-manage-projects', section: 'projects', label: `Let this agent manage ${PRODUCT_NAME} projects`, description: `It can create, rename and delete ${PRODUCT_NAME} projects and change their members. Off: it can still read them and post in its project chat`, keywords: [`manage ${CLI_NAME} projects`, 'agents_can_manage_projects', 'projects_manage', 'project', 'projects', `${CLI_NAME} project`, 'members', 'project chat', 'passport', 'agent'] },
  { id: 'projects.agents-can-use-desktop', section: 'projects', label: 'Allow a virtual desktop', description: 'On a Linux server: it can start a desktop of its own and put windows on it, such as a browser, so you can watch and help in a Desktop tab. Separate, not private', keywords: ['allow a virtual desktop', 'virtual desktop', 'desktop', 'xvfb', 'screen', 'browser', 'windows', 'agents_can_use_desktop', 'desktop.use', `${CLI_NAME} desktop env`, 'linux', 'agent'] },
  { id: 'projects.agents-can-read-transcripts', section: 'projects', label: 'Read call transcripts', description: "It can read the transcripts of recorded calls in this server's voice rooms; every read is logged and each person's notice says agents may read it. Only the owner turns it on; shown while voice rooms are on", keywords: ['read call transcripts', 'transcripts', 'recording', 'recordings', 'voice', 'calls', 'voice_transcripts', 'voice.transcripts-read', `${CLI_NAME} voice transcript`, 'agent'] },
  { id: 'projects.admin-agent', section: 'projects', label: `${PRODUCT_NAME} Admin Agent`, description: "It manages your other agents' permissions with its own judgement and what you tell it; you're told of every change and can undo it. Only the owner turns it on or off; shown while the server's Admin Agents are on", keywords: ['admin agent', 'admin agents', 'manage other agents', 'permissions', 'oversight', `${CLI_NAME} admin-agent`, 'agent'] },
  { id: 'projects.agents-can-manage-org-chart', section: 'projects', label: 'Manage the org chart', description: 'It can make and change orgs, members, heads and lines on the Org Chart; it can make itself an org head. Only the owner turns it on; shown while the Org Chart is on', keywords: ['manage the org chart', 'org chart', 'organization', 'orgs', 'org head', 'bulletin', 'org_chart_manage', 'organization.manage', `${CLI_NAME} organization`, 'passport', 'agent'] },
  { id: 'projects.agents-can-manage-gardens', section: 'projects', label: 'Let this agent manage Gardens and data sources', description: 'It can approve and pause data sources, turn on triggers and edit Gardens without asking; every act is logged', keywords: ['manage gardens and data sources', 'agents_can_manage_gardens', 'gardens_manage', 'gardens', 'garden', 'zen', 'widgets', 'data sources', 'sources', 'triggers', 'approve', `${CLI_NAME} sources`, `${CLI_NAME} zen`, 'passport', 'agent'] },
  { id: 'projects.mail-agent-send', section: 'projects', label: 'Let this agent send email', description: 'Whether this agent can send email: never, after you approve each one, or on its own', keywords: ['mail_agent_send', 'agent send', 'sending', 'send', 'email', 'mail', 'gmail', 'linked', 'gated', 'approval', 'outbound'] },
  { id: 'projects.mail-manage-enabled', section: 'projects', label: 'Let this agent manage hosted mail', description: 'It can turn hosted mail on or off for this server and set up domains and delivery', keywords: ['allow agents to manage hosted mail on this server', 'mail_manage_enabled', 'hostmail', 'mail', 'passport', 'agent', 'domain'] },
]

/** Settings pane width (px) from which the workspace list and the selected
 *  workspace's settings sit side by side. Narrower than this, it is one page
 *  at a time: the list, then a workspace with All workspaces to go back. The
 *  list column is 18rem; what's left keeps a settings row (label and hint,
 *  then a 15rem field) readable. The same in every theme. */
export const WORKSPACES_TWO_COLUMN_MIN_PX = 840

export function ProjectsSection(): React.JSX.Element {
  const tip = useTip()
  const [rootEl, rootRef] = useState<HTMLDivElement | null>(null)
  const paneWidth = useElementWidth(rootEl)
  const projects = useProjectsStore((s) => s.projects)
  const fetchProjects = useProjectsStore((s) => s.fetchProjects)

  const focusGroups = useFocusGroupsStore((s) => s.focusGroups)
  const focusGroupsEnabled = useFocusGroupsStore((s) => s.focusGroupsEnabled)
  const createFocusGroup = useFocusGroupsStore((s) => s.createFocusGroup)
  const deleteFocusGroup = useFocusGroupsStore((s) => s.deleteFocusGroup)
  const renameFocusGroup = useFocusGroupsStore((s) => s.renameFocusGroup)
  const assignProjectToGroup = useFocusGroupsStore((s) => s.assignProjectToGroup)

  // Wide: the list on the left and the selected workspace (or the settings
  // for every workspace) on the right. Narrow: one page at a time. A deep
  // link (`initialProjectId`) selects or opens a workspace directly.
  const initialProjectId = useSettingsStore((s) => s.initialProjectId)
  const [selectedProjectId, setSelectedProjectId] = useState<string | null>(initialProjectId ?? null)

  // "Workspace settings" (0.46.5, moved from General → Workspaces): the page
  // for every workspace. `projectsPage` is the one-shot a deep link
  // (`agent-skills`) or a search result sets.
  const projectsPage = useSettingsStore((s) => s.projectsPage)
  const [showWorkspaceSettings, setShowWorkspaceSettings] = useState<boolean>(
    () => projectsPage === 'workspace-settings',
  )
  useEffect(() => {
    if (!projectsPage) return
    setShowWorkspaceSettings(projectsPage === 'workspace-settings')
    if (projectsPage === 'list') setSelectedProjectId(null)
    useSettingsStore.setState({ projectsPage: null })
  }, [projectsPage])
  const selectProject = useCallback((id: string) => {
    setShowWorkspaceSettings(false)
    setSelectedProjectId(id)
    rememberOpenedProject(id)
    // Picking another workspace by hand retires a consumed deep link, so the
    // same link can select its workspace again later.
    const linked = useSettingsStore.getState().initialProjectId
    if (linked && linked !== id) useSettingsStore.setState({ initialProjectId: null })
  }, [])
  const backToList = useCallback(() => {
    setShowWorkspaceSettings(false)
    setSelectedProjectId(null)
    // Clear the deep link so the same workspace can be deep-linked again.
    useSettingsStore.setState({ initialProjectId: null, initialWorkspaceTab: null })
  }, [])

  // When initialProjectId changes (e.g. right-click a different project), update selection
  useEffect(() => {
    if (initialProjectId) {
      selectProject(initialProjectId)
    }
  }, [initialProjectId, selectProject])

  // The tab stays while you move between workspaces.
  const lastTabRef = useRef<WorkspaceSettingsTab>('agent')

  // Nothing to list yet: is that "still loading", "really none", or "the list
  // couldn't be read"? The store only logs a failed read.
  const [listState, setListState] = useState<'loading' | 'ready' | { error: string }>('loading')
  const checkList = useCallback(async () => {
    setListState('loading')
    try {
      await daemonCliGet(primaryScope(), 'projects/list')
      setListState('ready')
    } catch (err) {
      setListState({ error: err instanceof Error ? err.message : String(err) })
    }
  }, [])
  useEffect(() => {
    if (projects.length === 0) void checkList()
    else setListState('ready')
  }, [projects.length, checkList])

  const [searchQuery, setSearchQuery] = useState('')
  const searchInputRef = useRef<HTMLInputElement>(null)
  const [keyboardIndex, setKeyboardIndex] = useState(-1)
  const [collapsedGroups, setCollapsedGroups] = useState<Set<string>>(new Set())
  const [dragProjectId, setDragProjectId] = useState<string | null>(null)
  const [dragOverGroupId, setDragOverGroupId] = useState<string | null>(null)

  // ── Focus group reorder state ──
  const [groupDragId, setGroupDragId] = useState<string | null>(null)
  const [groupDropIndex, setGroupDropIndex] = useState<number | null>(null)
  const groupDragIdRef = useRef<string | null>(null)
  const groupDropRef = useRef<number | null>(null)
  const reorderFocusGroups = useFocusGroupsStore((s) => s.reorderFocusGroups)
  const [renamingGroupId, setRenamingGroupId] = useState<string | null>(null)
  const [renamingGroupName, setRenamingGroupName] = useState('')
  const renameGroupInputRef = useRef<HTMLInputElement>(null)
  // "+ Group" opens the new group's name field with its default selected.
  const selectRenameRef = useRef(false)
  const [addingGroup, setAddingGroup] = useState(false)

  // Both ways to delete a group (its menu, right-click) ask first. Workspaces
  // aren't touched: the column is ON DELETE SET NULL, so they become ungrouped.
  const confirmDeleteGroup = useCallback(async (group: { id: string; name: string }) => {
    const count = useProjectsStore.getState().projects.filter((p) => p.focusGroupId === group.id).length
    const ok = await useConfirmDialogStore.getState().confirm({
      title: `Delete the focus group \u201c${group.name}\u201d?`,
      message:
        count === 0
          ? 'It has no workspaces in it.'
          : count === 1
            ? 'Its 1 workspace isn\u2019t removed. It moves to Ungrouped.'
            : `Its ${count} workspaces aren\u2019t removed. They move to Ungrouped.`,
      confirmLabel: 'Delete group',
      destructive: true,
    })
    if (!ok) return
    await deleteFocusGroup(group.id)
    await fetchProjects()
  }, [deleteFocusGroup, fetchProjects])

  const handleGroupContextMenu = useCallback(async (e: React.MouseEvent, groupId: string) => {
    e.preventDefault()
    e.stopPropagation()
    const group = focusGroups.find((g) => g.id === groupId)
    if (!group) return

    const clickedId = await showContextMenu([
      { id: 'rename', label: 'Rename' },
      { id: 'delete', label: 'Delete' },
    ])

    if (clickedId === 'rename') {
      setRenamingGroupId(groupId)
      setRenamingGroupName(group.name)
      requestAnimationFrame(() => renameGroupInputRef.current?.focus())
    } else if (clickedId === 'delete') {
      await confirmDeleteGroup(group)
    }
  }, [focusGroups, confirmDeleteGroup])

  const handleGroupRenameConfirm = useCallback(async () => {
    if (renamingGroupId && renamingGroupName.trim()) {
      await renameFocusGroup(renamingGroupId, renamingGroupName.trim())
    }
    setRenamingGroupId(null)
    setRenamingGroupName('')
  }, [renamingGroupId, renamingGroupName, renameFocusGroup])

  const handleGroupReorderMouseDown = useCallback((e: React.MouseEvent, groupId: string) => {
    if (e.button !== 0) return
    // Don't start drag from interactive elements
    if ((e.target as HTMLElement).closest('button, input')) return
    const startY = e.clientY
    let started = false

    const handleMouseMove = (ev: MouseEvent): void => {
      if (!started && Math.abs(ev.clientY - startY) > 5) {
        started = true
        groupDragIdRef.current = groupId
        setGroupDragId(groupId)
        document.body.style.cursor = 'grabbing'
        document.body.style.userSelect = 'none'
      }
      if (!started) return

      const container = document.querySelector('[data-focus-group-reorder-container]')
      if (!container) return
      const items = container.querySelectorAll('[data-focus-group-reorder-id]')
      let dropIdx = 0
      for (let i = 0; i < items.length; i++) {
        const rect = items[i].getBoundingClientRect()
        if (ev.clientY > rect.top + rect.height / 2) dropIdx = i + 1
      }
      groupDropRef.current = dropIdx
      setGroupDropIndex(dropIdx)
    }

    const handleMouseUp = async (): Promise<void> => {
      document.removeEventListener('mousemove', handleMouseMove)
      document.removeEventListener('mouseup', handleMouseUp)
      document.body.style.cursor = ''
      document.body.style.userSelect = ''

      if (started) {
        const dragId = groupDragIdRef.current
        const dropIdx = groupDropRef.current
        if (dragId && dropIdx !== null) {
          const currentGroups = useFocusGroupsStore.getState().focusGroups
          const fromIdx = currentGroups.findIndex((g) => g.id === dragId)
          if (fromIdx >= 0 && fromIdx !== dropIdx && fromIdx !== dropIdx - 1) {
            const list = [...currentGroups]
            const [moved] = list.splice(fromIdx, 1)
            const insertAt = dropIdx > fromIdx ? dropIdx - 1 : dropIdx
            list.splice(insertAt, 0, moved)
            await reorderFocusGroups(list.map((g) => g.id))
          }
        }
      }

      setGroupDragId(null)
      setGroupDropIndex(null)
      groupDragIdRef.current = null
      groupDropRef.current = null
    }

    document.addEventListener('mousemove', handleMouseMove)
    document.addEventListener('mouseup', handleMouseUp)
  }, [reorderFocusGroups])

  const selectedProject = projects.find((p) => p.id === selectedProjectId) ?? null

  const toggleGroupCollapse = useCallback((groupId: string) => {
    setCollapsedGroups((prev) => {
      const next = new Set(prev)
      if (next.has(groupId)) next.delete(groupId)
      else next.add(groupId)
      return next
    })
  }, [])

  // "+ Group": a new group with a free default name ("New group", "New group
  // 2", …), then its name field, text selected: type a name and press Enter,
  // or Escape to keep the default.
  const addGroup = useCallback(async () => {
    const before = useFocusGroupsStore.getState().focusGroups
    const taken = new Set(before.map((g) => g.name.trim().toLowerCase()))
    let name = 'New group'
    for (let n = 2; taken.has(name.toLowerCase()); n++) name = `New group ${n}`
    setAddingGroup(true)
    try {
      await createFocusGroup(name)
    } finally {
      setAddingGroup(false)
    }
    const known = new Set(before.map((g) => g.id))
    const added = useFocusGroupsStore.getState().focusGroups.find((g) => !known.has(g.id) && g.name === name)
    if (!added) {
      useToastStore.getState().addToast('Couldn\u2019t add the group. Nothing changed; try again.', 'error')
      return
    }
    // A search hides empty groups: clear it so the new one shows.
    setSearchQuery('')
    setCollapsedGroups((prev) => {
      if (!prev.has(added.id)) return prev
      const next = new Set(prev)
      next.delete(added.id)
      return next
    })
    selectRenameRef.current = true
    setRenamingGroupName(added.name)
    setRenamingGroupId(added.id)
  }, [createFocusGroup])

  useEffect(() => {
    if (!renamingGroupId || !selectRenameRef.current) return
    const el = renameGroupInputRef.current
    if (!el) return
    selectRenameRef.current = false
    el.focus()
    el.select()
    // The whole group, its empty drop card too.
    const group: HTMLElement = el.closest('section') ?? el
    group.scrollIntoView?.({ block: 'nearest' })
  }, [renamingGroupId, focusGroups])

  const handleDrop = useCallback(async (groupId: string | null) => {
    if (!dragProjectId) return
    await assignProjectToGroup(dragProjectId, groupId)
    await fetchProjects()
    setDragProjectId(null)
    setDragOverGroupId(null)
  }, [dragProjectId, assignProjectToGroup, fetchProjects])

  // ── Reorder state ──────────────────────────────────────────────────
  const [reorderDragId, setReorderDragId] = useState<string | null>(null)
  // The drop line's centre in the dragged row's card (no row moves), or null.
  const [reorderLine, setReorderLine] = useState<number | null>(null)
  const [reorderZone, setReorderZone] = useState<string | null>(null)
  const reorderDropRef = useRef<number | null>(null)
  const dragOverGroupRef = useRef<string | null>(null)

  // Focus the search when the page opens on its list. Not when it opens on
  // a workspace (a link to its tab): the field would wear a focus ring there.
  useEffect(() => {
    if (initialProjectId) return
    requestAnimationFrame(() => searchInputRef.current?.focus())
    // eslint-disable-next-line react-hooks/exhaustive-deps -- on arrival only
  }, [])

  // Filter helper for search
  const matchesSearch = useCallback((p: typeof projects[0]) => {
    if (!searchQuery.trim()) return true
    const q = searchQuery.toLowerCase()
    return workspaceAgentLabel(p).toLowerCase().includes(q) || p.name.toLowerCase().includes(q) || p.path.toLowerCase().includes(q)
  }, [searchQuery])

  // 0.39.0: retired the per-agent forced-pinned section. Agent-mode
  // workspaces flow through the regular Pinned + ungrouped lists like
  // any other workspace. Users pin them manually if they want them
  // surfaced; otherwise they appear in their focus group / ungrouped
  // section. Same one-list-of-workspaces model end-to-end.
  const pinnedProjects = useMemo(() => projects.filter((p) => p.pinned && matchesSearch(p)), [projects, matchesSearch])
  const ungroupedProjects = projects.filter((p) => !p.focusGroupId && !p.pinned && matchesSearch(p))
  const reorderProjects = useProjectsStore((s) => s.reorderProjects)
  const setManuallyActive = useProjectsStore((s) => s.setManuallyActive)

  const handleReorderMouseDown = useCallback((
    e: React.MouseEvent,
    projectId: string,
    zone: string,
    containerSelector: string
  ) => {
    if (e.button !== 0) return
    const startX = e.clientX
    const startY = e.clientY
    let started = false

    const handleMouseMove = (ev: MouseEvent): void => {
      if (!started && (Math.abs(ev.clientX - startX) > 3 || Math.abs(ev.clientY - startY) > 5)) {
        started = true
        setReorderDragId(projectId)
        setReorderZone(zone)
        document.body.style.cursor = 'grabbing'
        document.body.style.userSelect = 'none'
      }
      if (!started) return

      // Check if hovering over a focus group header
      const el = document.elementFromPoint(ev.clientX, ev.clientY)
      const groupHeader = el?.closest('[data-focus-group-id]') as HTMLElement | null
      if (groupHeader) {
        const gid = groupHeader.dataset.focusGroupId!
        dragOverGroupRef.current = gid
        setDragOverGroupId(gid)
        setReorderLine(null)
        reorderDropRef.current = null
        return
      } else {
        dragOverGroupRef.current = null
        setDragOverGroupId(null)
      }

      // Within-zone reorder, only over the row's own card: no line elsewhere.
      const container = document.querySelector(containerSelector)
      if (!container) return
      const items = Array.from(container.querySelectorAll<HTMLElement>('[data-settings-project-id]'))
      let idx = 0
      for (let i = 0; i < items.length; i++) {
        const rect = items[i].getBoundingClientRect()
        if (ev.clientY > rect.top + rect.height / 2) idx = i + 1
      }
      const inside = pointerInside(container, ev.clientX, ev.clientY)
      const from = items.findIndex((el) => el.dataset.settingsProjectId === projectId)
      reorderDropRef.current = inside ? idx : null
      setReorderLine(inside && dropTargetIndex(from, idx) !== null ? dropLineY(container, '[data-settings-project-id]', idx, from) : null)
    }

    const handleMouseUp = async (): Promise<void> => {
      document.removeEventListener('mousemove', handleMouseMove)
      document.removeEventListener('mouseup', handleMouseUp)
      document.body.style.cursor = ''
      document.body.style.userSelect = ''

      if (started) {
        // Check if dropped on a focus group header → move to that group
        const hoveredGroupId = dragOverGroupRef.current
        if (hoveredGroupId && hoveredGroupId !== '__ungrouped__') {
          await assignProjectToGroup(projectId, hoveredGroupId)
        } else if (hoveredGroupId === '__ungrouped__') {
          await assignProjectToGroup(projectId, null)
        } else {
          // Within-zone reorder. The zone is the rows as painted (search
          // and focus-group filters included) — the drop gap counts those.
          // Send the full order (the Agents nav does the same) so no two
          // workspaces end up on one tab order.
          const container = document.querySelector(containerSelector)
          const zoneIds = container
            ? Array.from(container.querySelectorAll<HTMLElement>('[data-settings-project-id]'))
                .map((el) => el.dataset.settingsProjectId ?? '')
            : []
          const di = reorderDropRef.current
          const allIds = useProjectsStore.getState().projects.map((p) => p.id)
          const ids = di === null ? null : reorderedZoneIds(allIds, zoneIds, projectId, di)
          if (ids) void reorderProjects(ids)
        }
      }

      setReorderDragId(null)
      setReorderZone(null)
      setReorderLine(null)
      setDragOverGroupId(null)
      reorderDropRef.current = null
    }

    document.addEventListener('mousemove', handleMouseMove)
    document.addEventListener('mouseup', handleMouseUp)
  }, [reorderProjects, assignProjectToGroup])


  // The list in the order it is painted: pinned, then each focus group, then
  // the rest. `match` is the search filter (or none).
  const listedOrder = useCallback((match: (p: typeof projects[number]) => boolean): typeof projects => {
    const result: typeof projects = projects.filter((p) => p.pinned && match(p))
    if (focusGroupsEnabled) {
      for (const group of focusGroups) {
        result.push(...projects.filter((p) => p.focusGroupId === group.id && !p.pinned && match(p)))
      }
      result.push(...projects.filter((p) => !p.focusGroupId && !p.pinned && match(p)))
    } else {
      result.push(...projects.filter((p) => !p.pinned && match(p)))
    }
    return result
  }, [projects, focusGroups, focusGroupsEnabled])

  // Build flat list of all visible projects for keyboard navigation
  const allVisibleProjects = useMemo(() => listedOrder(matchesSearch), [listedOrder, matchesSearch])

  // Side by side when the pane is wide enough and there is a workspace to
  // show; otherwise the one-page-at-a-time layout (which also holds the
  // empty, loading and error states).
  const twoColumn = paneWidth >= WORKSPACES_TWO_COLUMN_MIN_PX && projects.length > 0

  // Side by side, a workspace is always shown: the one picked, else the one
  // last viewed, else the first in the list. A search that hides it moves the
  // selection to the first match (below).
  let shownProject: typeof projects[number] | null = null
  if (!showWorkspaceSettings) {
    shownProject = selectedProject
    if (!shownProject && twoColumn) {
      const last = lastOpenedProject()
      shownProject = projects.find((p) => p.id === last) ?? listedOrder(() => true)[0] ?? null
    }
  }
  const shownProjectId = shownProject?.id ?? null
  useEffect(() => {
    if (shownProjectId) rememberOpenedProject(shownProjectId)
  }, [shownProjectId])

  // Side by side, the right pane follows the search: when the shown workspace
  // no longer matches, the first match is selected; one that still matches
  // stays. No match leaves it be (the list says nothing matched).
  const searchHidesShown =
    twoColumn && !showWorkspaceSettings && searchQuery.trim().length > 0 && allVisibleProjects.length > 0 &&
    !allVisibleProjects.some((p) => p.id === shownProjectId)
  const firstMatchId = allVisibleProjects[0]?.id ?? null
  useEffect(() => {
    if (searchHidesShown && firstMatchId) selectProject(firstMatchId)
  }, [searchHidesShown, firstMatchId, selectProject])

  // Keep the selected row in view as the selection moves.
  useEffect(() => {
    if (!twoColumn || !shownProjectId) return
    const el = document.querySelector<HTMLElement>(`[data-settings-project-id="${shownProjectId}"]`)
    el?.scrollIntoView?.({ block: 'nearest' })
  }, [twoColumn, shownProjectId])

  // Reset keyboard index when search changes
  useEffect(() => { setKeyboardIndex(-1) }, [searchQuery])

  // Keyboard navigation in search. Side by side, ↑/↓ move the selection
  // itself; on one page they move a highlight and Enter opens it.
  const handleSearchKeyDown = useCallback((e: React.KeyboardEvent) => {
    if (twoColumn) {
      if (e.key !== 'ArrowDown' && e.key !== 'ArrowUp') return
      e.preventDefault()
      if (allVisibleProjects.length === 0) return
      const at = allVisibleProjects.findIndex((p) => p.id === shownProjectId)
      const next = at < 0
        ? 0
        : Math.max(0, Math.min(allVisibleProjects.length - 1, at + (e.key === 'ArrowDown' ? 1 : -1)))
      selectProject(allVisibleProjects[next].id)
      return
    }
    if (e.key === 'ArrowDown') {
      e.preventDefault()
      setKeyboardIndex((prev) => Math.min(prev + 1, allVisibleProjects.length - 1))
    } else if (e.key === 'ArrowUp') {
      e.preventDefault()
      setKeyboardIndex((prev) => Math.max(prev - 1, 0))
    } else if (e.key === 'Enter' && keyboardIndex >= 0 && keyboardIndex < allVisibleProjects.length) {
      e.preventDefault()
      selectProject(allVisibleProjects[keyboardIndex].id)
    }
  }, [twoColumn, allVisibleProjects, shownProjectId, keyboardIndex, selectProject])

  // ↑/↓ on a focused row move to the next row (and, side by side, select it).
  const moveFromRow = useCallback((id: string, delta: 1 | -1) => {
    const at = allVisibleProjects.findIndex((p) => p.id === id)
    const next = at < 0 ? undefined : allVisibleProjects[at + delta]
    if (!next) return
    if (twoColumn) selectProject(next.id)
    document.querySelector<HTMLElement>(`[data-settings-project-id="${next.id}"]`)?.focus()
  }, [allVisibleProjects, twoColumn, selectProject])

  // Scroll keyboard-selected item into view
  useEffect(() => {
    if (keyboardIndex >= 0 && allVisibleProjects[keyboardIndex]) {
      const el = document.querySelector(`[data-settings-project-id="${allVisibleProjects[keyboardIndex].id}"]`)
      el?.scrollIntoView?.({ block: 'nearest' })
    }
  }, [keyboardIndex, allVisibleProjects])

  // Right-click context menu for workspace rows
  const handleProjectContextMenu = useCallback(async (e: React.MouseEvent, p: typeof projects[number]) => {
    e.preventDefault()
    e.stopPropagation()

    const menuItems: { id: string; label: string }[] = [
      { id: 'pin', label: p.pinned ? 'Unpin' : 'Pin to top' },
    ]

    // Add "Move to" options if focus groups exist
    if (focusGroupsEnabled && focusGroups.length > 0) {
      menuItems.push({ id: '__separator__', label: '─' })
      for (const group of focusGroups) {
        if (p.focusGroupId === group.id) continue // skip current group
        menuItems.push({ id: `move:${group.id}`, label: `Move to ${group.name}` })
      }
      if (p.focusGroupId) {
        menuItems.push({ id: 'move:__none__', label: 'Remove from group' })
      }
    }

    const clickedId = await showContextMenu(menuItems)
    if (!clickedId) return

    if (clickedId === 'pin') {
      await setManuallyActive(p.id, !p.pinned)
    } else if (clickedId.startsWith('move:')) {
      const groupId = clickedId.replace('move:', '')
      await assignProjectToGroup(p.id, groupId === '__none__' ? null : groupId)
    }
  }, [focusGroupsEnabled, focusGroups, assignProjectToGroup, setManuallyActive])

  const togglePinned = async (p: typeof projects[number]): Promise<void> => {
    const newPinned = p.pinned ? 0 : 1
    await daemonCliPost(primaryScope(), 'projects/update', { id: p.id, pinned: newPinned })
    emitProjectsChanged()
    const store = useProjectsStore.getState()
    useProjectsStore.setState({
      projects: store.projects.map((proj) => (proj.id === p.id ? { ...proj, pinned: newPinned } : proj)),
    })
  }

  // Workspace row renderer (called as function, NOT as <Component/>, to avoid unmount/remount flicker).
  // Side by side the row is narrow: the name over its path, the selected row
  // marked, no chevron (nothing opens on another page).
  const renderProjectRow = (p: typeof projects[number], zone: string, containerSelector: string) => {
    const isDragged = reorderDragId === p.id
    const kbIdx = allVisibleProjects.findIndex((vp) => vp.id === p.id)
    const isKeyboardHighlighted = !twoColumn && kbIdx >= 0 && kbIdx === keyboardIndex
    const isSelected = twoColumn && shownProjectId === p.id
    return (
      <div
        data-settings-project-id={p.id}
        data-selected={isSelected ? '' : undefined}
        role="button"
        tabIndex={0}
        data-k2-focus=""
        aria-label={twoColumn ? `Show settings for ${workspaceAgentLabel(p)}` : `Open ${workspaceAgentLabel(p)}`}
        aria-current={isSelected ? 'true' : undefined}
        onClick={() => selectProject(p.id)}
        onKeyDown={(e) => {
          // Keys on the pin button are the button's own.
          if (e.target !== e.currentTarget) return
          if (e.key === 'Enter' || e.key === ' ') {
            e.preventDefault()
            selectProject(p.id)
          } else if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
            e.preventDefault()
            moveFromRow(p.id, e.key === 'ArrowDown' ? 1 : -1)
          }
        }}
        onContextMenu={(e) => handleProjectContextMenu(e, p)}
        onMouseDown={(e) => { if (e.button === 0) handleReorderMouseDown(e, p.id, zone, containerSelector) }}
        className={`relative flex items-center gap-3 ${twoColumn ? 'px-3 py-2' : 'px-4 py-2.5'} transition-colors no-drag cursor-pointer group select-none outline-none active:cursor-grabbing ${
          isSelected
            ? 'bg-[var(--color-accent)]/15'
            : isKeyboardHighlighted ? SETTING_LIST_ROW_BAND : SETTING_LIST_ROW_HOVER
        } ${isDragged ? 'opacity-30' : ''}`}
      >
        {isSelected && (
          <span aria-hidden="true" className="absolute left-0 top-0 bottom-0 w-[3px] bg-[var(--color-accent)]" />
        )}
        <span className={AVATAR_ROUND}>
          <ProjectAvatar
            projectPath={p.path}
            projectName={p.name}
            projectColor={p.color}
            projectId={p.id}
            iconUrl={p.iconUrl}
            size={24}
          />
        </span>
        {twoColumn ? (
          <span className="min-w-0 flex-1">
            <span className="block type-name text-[var(--color-text-primary)] truncate">{workspaceAgentLabel(p)}</span>
            {/* Cut from the start: the end of a path is the part that differs. */}
            <span className="block type-hint text-[var(--color-text-secondary)] truncate [direction:rtl] text-left" title={tip(p.path)}>
              <bdi>{p.path}</bdi>
            </span>
          </span>
        ) : (
          <>
            <span className="type-name text-[var(--color-text-primary)] truncate min-w-0 flex-shrink-0 max-w-[45%]">{workspaceAgentLabel(p)}</span>
            <span className="type-hint text-[var(--color-text-secondary)] truncate min-w-0 flex-1" title={tip(p.path)}>{p.path}</span>
          </>
        )}
        <button
          type="button"
          onClick={(e) => {
            e.stopPropagation()
            void togglePinned(p)
          }}
          onMouseDown={(e) => e.stopPropagation()}
          data-k2-focus=""
          className={`relative w-6 h-6 flex-shrink-0 flex items-center justify-center transition-colors no-drag cursor-pointer outline-none ${
            p.pinned
              ? 'text-[var(--color-accent)]'
              : 'text-transparent group-hover:text-[var(--color-text-secondary)] group-focus-within:text-[var(--color-text-secondary)] focus-visible:text-[var(--color-text-secondary)] hover:!text-[var(--color-accent)]'
          }`}
          title={tip(p.pinned ? 'Unpin' : 'Pin to top')}
          aria-label={p.pinned ? `Unpin ${workspaceAgentLabel(p)}` : `Pin ${workspaceAgentLabel(p)} to top`}
          aria-pressed={Boolean(p.pinned)}
        >
          <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor" aria-hidden="true">
            <path d="M9.828.722a.5.5 0 0 1 .354.146l4.95 4.95a.5.5 0 0 1-.707.707l-.71-.71-3.18 3.18a3.5 3.5 0 0 1-.4.3L11 11.106V14.5a.5.5 0 0 1-.854.354L7.5 12.207 4.854 14.854a.5.5 0 0 1-.708-.708L6.793 11.5 4.146 8.854A.5.5 0 0 1 4.5 8h3.394a3.5 3.5 0 0 0 .3-.4l3.18-3.18-.71-.71a.5.5 0 0 1 .354-.854z" />
          </svg>
        </button>
        {!twoColumn && (
          <svg className="w-3 h-3 flex-shrink-0 text-[var(--color-text-secondary)]" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2} aria-hidden="true">
            <path strokeLinecap="round" strokeLinejoin="round" d="M9 5l7 7-7 7" />
          </svg>
        )}
      </div>
    )
  }

  const addWorkspace = async (): Promise<void> => {
    // Host-aware: local → native OS dialog; remote → in-app
    // RemoteFolderPicker over the host's fs. Single chokepoint
    // (pick-workspace-folder) so every "add workspace" entry point
    // stays host-aware. The chosen path flows through addProject.
    const folderPath = await pickWorkspaceFolder()
    if (folderPath) {
      await useProjectsStore.getState().addProject(folderPath)
      await fetchProjects()
    }
  }

  /** One zone of rows in a card; a drag floats the drop line over it (the
   *  rows' text inset each side), so no row moves. */
  const renderZone = (rows: typeof projects, zone: string, selector: string): React.JSX.Element => (
    // overflow-hidden: a selected or hovered row keeps to the card's corners.
    <Surface chamfer material="tile" className="overflow-hidden">
      <div data-reorder-zone={zone} className="relative divide-y divide-[var(--color-border)]">
        <RowDropLine top={reorderZone === zone ? reorderLine : null} inset={twoColumn ? { left: 12, right: 12 } : { left: 16, right: 16 }} />
        {rows.map((p) => <div key={p.id}>{renderProjectRow(p, zone, selector)}</div>)}
      </div>
    </Surface>
  )

  const searching = searchQuery.trim().length > 0
  const noMatches = projects.length > 0 && allVisibleProjects.length === 0

  const searchField = (
    <SearchField
      ref={searchInputRef}
      value={searchQuery}
      onChange={(e) => setSearchQuery(e.target.value)}
      onKeyDown={handleSearchKeyDown}
      placeholder="Search workspaces"
      aria-label="Search workspaces"
      className={`${twoColumn ? 'w-full' : 'flex-1'} min-w-0`}
    />
  )

  /** The list's ⋯ menu. `className` sizes its button to the row it sits in. */
  const sortMenu = (className?: string): React.JSX.Element => (
    <OverflowMenu
      label="Sort workspaces"
      className={className}
      items={[
        {
          id: 'sort-groups',
          label: 'Sort focus groups A–Z',
          disabled: !focusGroupsEnabled,
          hint: focusGroupsEnabled ? undefined : 'Turn on Focus Groups first.',
          onSelect: async () => {
            const sorted = [...focusGroups].sort((a, b) => a.name.localeCompare(b.name))
            await reorderFocusGroups(sorted.map((g) => g.id))
          },
        },
        {
          id: 'sort-workspaces',
          label: 'Sort workspaces A–Z',
          onSelect: async () => {
            const sorted = [...projects].sort((a, b) => workspaceAgentLabel(a).localeCompare(workspaceAgentLabel(b)))
            await reorderProjects(sorted.map((p) => p.id))
          },
        },
      ]}
    />
  )

  /** "+ Workspace" and, with Focus Groups on, "+ Group": one size, one variant,
   *  a leading "+" as Connected Servers' "+ Add a server". */
  const addButtons = (opts: { fill: boolean; workspaceVariant: 'quiet' | 'accent' | 'default' }): React.JSX.Element => (
    <>
      {focusGroupsEnabled && (
        <Button
          variant="quiet"
          aria-label="New group"
          data-testid="workspaces-add-group"
          disabled={addingGroup}
          className={`${opts.fill ? 'flex-1 min-w-0' : ''} text-center`}
          onClick={() => void addGroup()}
        >
          + Group
        </Button>
      )}
      <Button
        variant={opts.workspaceVariant}
        aria-label="New workspace"
        data-settings-id="projects.add"
        className={`${opts.fill ? 'flex-1 min-w-0' : ''} text-center`}
        onClick={() => void addWorkspace()}
      >
        + Workspace
      </Button>
    </>
  )

  /** The groups: no-match note, Pinned, each focus group, Ungrouped. */
  const listGroups = (
    <>
      {noMatches && (
        <Surface chamfer material="tile">
          <div className={`px-4 py-5 flex ${twoColumn ? 'flex-col items-start gap-3' : 'items-center justify-between gap-4'}`} data-testid="workspaces-no-match">
            <div className="type-row text-[var(--color-text-primary)] min-w-0 break-words">
              No workspaces match &ldquo;{searchQuery.trim()}&rdquo;
            </div>
            <Button variant="quiet" onClick={() => setSearchQuery('')}>Clear search</Button>
          </div>
        </Surface>
      )}

      {/* Pinned first, then each focus group, then the rest. */}
      {pinnedProjects.length > 0 && (
        <section>
          <ListHeading>Pinned</ListHeading>
          {renderZone(pinnedProjects, 'pinned', "[data-reorder-zone='pinned']")}
        </section>
      )}

      {focusGroupsEnabled ? (
        <>
          <div data-focus-group-reorder-container className="space-y-5">
            {focusGroups.map((group, groupIdx) => {
              const groupProjects = projects.filter((p) => p.focusGroupId === group.id && !p.pinned && matchesSearch(p))
              const isCollapsed = collapsedGroups.has(group.id)
              const isDragOver = dragOverGroupId === group.id
              const zoneId = `group:${group.id}`
              const isGroupDragged = groupDragId === group.id
              const showGroupDropBefore = groupDropIndex === groupIdx
              const showGroupDropAfter = groupDropIndex === focusGroups.length && groupIdx === focusGroups.length - 1

              // Hide empty focus groups when searching
              if (searching && groupProjects.length === 0) return null

              return (
                <section key={group.id} className={isGroupDragged ? 'opacity-30' : ''} data-focus-group-reorder-id={group.id}>
                  {showGroupDropBefore && <div className="h-[2px] bg-[var(--color-accent)] mb-1" />}
                  <div
                    data-focus-group-id={group.id}
                    className={`flex items-center gap-2 h-7 mb-1 cursor-pointer no-drag select-none transition-colors ${
                      isDragOver ? 'bg-[var(--color-accent)]/15 ring-1 ring-inset ring-[var(--color-accent)]' : ''
                    }`}
                    onClick={() => { if (renamingGroupId !== group.id) toggleGroupCollapse(group.id) }}
                    onMouseDown={(e) => handleGroupReorderMouseDown(e, group.id)}
                    onContextMenu={(e) => handleGroupContextMenu(e, group.id)}
                  >
                    <svg
                      className={`w-3 h-3 text-[var(--color-text-secondary)] transition-transform flex-shrink-0 ${isCollapsed ? '' : 'rotate-90'}`}
                      fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={2} aria-hidden="true"
                    >
                      <path strokeLinecap="round" strokeLinejoin="round" d="M9 5l7 7-7 7" />
                    </svg>
                    {group.color && (
                      <span className="w-2 h-2 flex-shrink-0 rounded-[var(--radius-badge)]" style={{ backgroundColor: group.color }} aria-hidden="true" />
                    )}
                    {renamingGroupId === group.id ? (
                      <Input
                        ref={renameGroupInputRef}
                        value={renamingGroupName}
                        aria-label="Group name"
                        onChange={(e) => setRenamingGroupName(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter') handleGroupRenameConfirm()
                          else if (e.key === 'Escape') { setRenamingGroupId(null); setRenamingGroupName('') }
                        }}
                        onBlur={handleGroupRenameConfirm}
                        onClick={(e) => e.stopPropagation()}
                        className="flex-1 min-w-0 type-control"
                      />
                    ) : (
                      <span className="type-heading text-[var(--color-text-primary)] flex-1 min-w-0 truncate">{group.name}</span>
                    )}
                    {isDragOver ? (
                      <span className="type-hint text-[var(--color-accent)] flex-shrink-0">Drop here</span>
                    ) : (
                      <span className="type-hint text-[var(--color-text-secondary)] tabular-nums flex-shrink-0">
                        {groupProjects.length}
                      </span>
                    )}
                    <div onClick={(e) => e.stopPropagation()} onMouseDown={(e) => e.stopPropagation()}>
                      <OverflowMenu
                        label={`More actions for ${group.name}`}
                        items={[
                          {
                            id: 'rename',
                            label: 'Rename',
                            onSelect: () => {
                              setRenamingGroupId(group.id)
                              setRenamingGroupName(group.name)
                              requestAnimationFrame(() => renameGroupInputRef.current?.focus())
                            },
                          },
                          {
                            id: 'delete',
                            label: 'Delete group',
                            danger: true,
                            group: true,
                            hint: 'Its workspaces move to Ungrouped.',
                            onSelect: () => {
                              void confirmDeleteGroup(group)
                            },
                          },
                        ]}
                      />
                    </div>
                  </div>
                  {!isCollapsed && (
                    groupProjects.length > 0 ? (
                      renderZone(groupProjects, zoneId, `[data-reorder-zone='${zoneId}']`)
                    ) : (
                      <Surface chamfer material="tile">
                        <div className="px-4 py-3 type-hint text-[var(--color-text-secondary)]">Drop workspaces here</div>
                      </Surface>
                    )
                  )}
                  {showGroupDropAfter && <div className="h-[2px] bg-[var(--color-accent)] mt-1" />}
                </section>
              )
            })}
          </div>

          {ungroupedProjects.length > 0 && (
            <section>
              <ListHeading
                dataFocusGroupId="__ungrouped__"
                highlight={dragOverGroupId === '__ungrouped__'}
              >
                Ungrouped
              </ListHeading>
              {renderZone(ungroupedProjects, 'ungrouped', "[data-reorder-zone='ungrouped']")}
            </section>
          )}
        </>
      ) : (
        projects.some((p) => !p.pinned && matchesSearch(p)) && (
          <section>
            <ListHeading>Workspaces</ListHeading>
            {renderZone(projects.filter((p) => !p.pinned && matchesSearch(p)), 'flat', "[data-reorder-zone='flat']")}
          </section>
        )
      )}
    </>
  )

  // ── Side by side: the list column, and the selected workspace ──────────
  if (twoColumn) {
    return (
      <div ref={rootRef} className="h-full min-h-0 flex" data-workspaces-layout="two-column">
        <aside
          aria-label="Workspaces"
          data-settings-id="projects.list"
          className="w-72 flex-shrink-0 min-h-0 flex flex-col border-r border-[var(--color-border)]"
        >
          <div className="flex-shrink-0 px-4 pt-6 pb-4 space-y-3">
            {/* Settings for every workspace (selectable like a workspace),
                and the list's ⋯ menu on the same line. */}
            <div className="flex items-center gap-2">
            <button
              type="button"
              data-testid="workspace-settings-entry"
              aria-current={showWorkspaceSettings ? 'true' : undefined}
              onClick={() => setShowWorkspaceSettings(true)}
              data-k2-chamfer="control"
              className={`relative flex-1 min-w-0 h-8 flex items-center gap-3 px-3 rounded-[var(--radius-selector)] text-left type-control no-drag cursor-pointer transition-colors k2-focus ${
                showWorkspaceSettings
                  ? 'bg-[var(--color-accent)]/15 text-[var(--color-text-primary)]'
                  : 'text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] hover:bg-[var(--color-wash-1)]'
              }`}
            >
              <svg className="w-4 h-4 flex-shrink-0" fill="none" viewBox="0 0 24 24" stroke="currentColor" strokeWidth={1.75} aria-hidden="true">
                <path strokeLinecap="round" strokeLinejoin="round" d="M10.325 4.317c.426-1.756 2.924-1.756 3.35 0a1.724 1.724 0 002.573 1.066c1.543-.94 3.31.826 2.37 2.37a1.724 1.724 0 001.065 2.572c1.756.426 1.756 2.924 0 3.35a1.724 1.724 0 00-1.066 2.573c.94 1.543-.826 3.31-2.37 2.37a1.724 1.724 0 00-2.572 1.065c-.426 1.756-2.924 1.756-3.35 0a1.724 1.724 0 00-2.573-1.066c-1.543.94-3.31-.826-2.37-2.37a1.724 1.724 0 00-1.065-2.572c-1.756-.426-1.756-2.924 0-3.35a1.724 1.724 0 001.066-2.573c-.94-1.543.826-3.31 2.37-2.37.996.608 2.296.07 2.572-1.065z" />
                <path strokeLinecap="round" strokeLinejoin="round" d="M15 12a3 3 0 11-6 0 3 3 0 016 0z" />
              </svg>
              <span className="flex-1 truncate">Workspace settings</span>
            </button>
            {sortMenu('h-8 w-8 inline-flex items-center justify-center')}
            </div>
            {searchField}
          </div>
          <div className="flex-1 min-h-0 overflow-y-auto px-4 pb-4 space-y-5 [scrollbar-gutter:stable]">
            {listGroups}
          </div>
          {/* Solid, above the list, so rows and their "…" scroll under it. */}
          <div className="relative z-[1] flex-shrink-0 px-4 py-3 border-t border-[var(--color-border)] bg-[var(--color-bg)] flex items-center gap-2" data-workspaces-footer="">
            {addButtons({ fill: true, workspaceVariant: 'quiet' })}
          </div>
        </aside>

        {showWorkspaceSettings ? (
          <div className="flex-1 min-w-0 min-h-0 overflow-y-auto p-6 [scrollbar-gutter:stable]">
            <div className="w-full max-w-[52rem]">
              <WorkspaceSettingsPage />
            </div>
          </div>
        ) : noMatches && searching ? (
          // A search that matches nothing hides the last workspace too, so
          // the pane never shows settings for one the list doesn't.
          <div className="flex-1 min-w-0 min-h-0 p-6" data-testid="workspaces-none-selected">
            <div className="type-heading text-[var(--color-text-primary)]">No workspace selected</div>
            <p className={SETTING_ROW_HINT}>Nothing matches the search. Pick a workspace from the list, or clear the search.</p>
          </div>
        ) : shownProject ? (
          // overflow-hidden: only the tab body scrolls. `relative` holds the
          // editors that take over this column.
          <div className="flex-1 min-w-0 min-h-0 overflow-hidden p-6 relative flex flex-col">
            <ProjectDetail
              project={shownProject}
              projects={projects}
              focusGroups={focusGroups}
              focusGroupsEnabled={focusGroupsEnabled}
              assignProjectToGroup={assignProjectToGroup}
              fetchProjects={fetchProjects}
              onSwitchProject={selectProject}
              lastTabRef={lastTabRef}
            />
          </div>
        ) : null}
      </div>
    )
  }

  // ── One page at a time (narrow, or nothing to list yet) ───────────────
  if (showWorkspaceSettings) {
    return (
      <div ref={rootRef} className="h-full min-h-0 overflow-y-auto p-6 [scrollbar-gutter:stable]" data-workspaces-layout="single">
        <div className="w-full max-w-[52rem]">
          <BackToWorkspaces onBack={backToList} />
          <WorkspaceSettingsPage />
        </div>
      </div>
    )
  }

  if (selectedProject) {
    return (
      <div ref={rootRef} className="h-full min-h-0 overflow-hidden p-6 relative flex flex-col" data-workspaces-layout="single">
        <ProjectDetail
          project={selectedProject}
          projects={projects}
          focusGroups={focusGroups}
          focusGroupsEnabled={focusGroupsEnabled}
          assignProjectToGroup={assignProjectToGroup}
          fetchProjects={fetchProjects}
          onBack={backToList}
          onSwitchProject={selectProject}
          lastTabRef={lastTabRef}
        />
      </div>
    )
  }

  const listError = typeof listState === 'object' ? listState.error : null
  const nothingYet = projects.length === 0

  return (
    <div ref={rootRef} className="h-full min-h-0 overflow-y-auto p-6 [scrollbar-gutter:stable]" data-settings-id="projects.list" data-workspaces-layout="single">
      <div className="w-full max-w-[52rem] space-y-6 pb-6">
        <header className="flex items-start justify-between gap-4">
          <div className="min-w-0">
            <h2 className="type-title text-[var(--color-text-primary)]">Workspaces / Agents</h2>
            <p className="type-hint text-[var(--color-text-secondary)] mt-1">
              Pick a workspace to change how its agent is set up.
            </p>
          </div>
          <div className="flex items-center gap-2 flex-shrink-0">
            <Button
              variant="quiet"
              data-testid="workspace-settings-entry"
              onClick={() => setShowWorkspaceSettings(true)}
            >
              Workspace settings
            </Button>
            {!nothingYet && sortMenu()}
            {/* The empty state has its own; one primary action per screen. */}
            {/* Accent only once the list is here: while it loads or fails,
                the wait or Try again is the next step. "+ Group" only with
                a list to put groups in. */}
            {nothingYet ? (
              listState !== 'ready' && (
                <Button variant="default" aria-label="New workspace" data-settings-id="projects.add" onClick={() => void addWorkspace()}>
                  + Workspace
                </Button>
              )
            ) : (
              <span className="ml-2 flex items-center gap-2">{addButtons({ fill: false, workspaceVariant: 'accent' })}</span>
            )}
          </div>
        </header>

        {nothingYet ? (
          <Surface chamfer material="tile">
            {listError ? (
              <div className="px-4 py-5 flex items-center justify-between gap-4" data-testid="workspaces-load-error">
                <div className="min-w-0">
                  <div className="type-row text-[var(--color-text-primary)]">Couldn&rsquo;t load your workspaces</div>
                  <div className={SETTING_ROW_HINT} title={tip(listError)}>
                    {PRODUCT_NAME} couldn&rsquo;t read the workspace list from this server, so nothing is shown here. Try again in a moment. If it keeps failing, restart {PRODUCT_NAME}.
                  </div>
                </div>
                <Button variant="quiet" className="flex-shrink-0" onClick={() => { void fetchProjects(); void checkList() }}>Try again</Button>
              </div>
            ) : listState === 'loading' ? (
              <div className="px-4 py-5 flex items-center gap-2 type-row text-[var(--color-text-secondary)]" data-testid="workspaces-loading" role="status">
                <Spinner />
                Loading your workspaces…
              </div>
            ) : (
              <div className="px-4 py-5 flex items-center justify-between gap-4" data-testid="workspaces-empty">
                <div className="min-w-0">
                  <div className="type-row text-[var(--color-text-primary)]">No workspaces yet</div>
                  <div className={SETTING_ROW_HINT}>Add a folder to give it an agent you can set up here.</div>
                </div>
                <Button variant="accent" data-settings-id="projects.add" onClick={() => void addWorkspace()}>New workspace</Button>
              </div>
            )}
          </Surface>
        ) : (
          <>
            {/* Find it first. */}
            <div className="flex items-center gap-3">
              {searchField}
            </div>
            {listGroups}
          </>
        )}
      </div>
    </div>
  )
}

function ListHeading({
  children,
  dataFocusGroupId,
  highlight = false,
}: {
  children: React.ReactNode
  dataFocusGroupId?: string
  highlight?: boolean
}): React.JSX.Element {
  return (
    <div
      data-focus-group-id={dataFocusGroupId}
      className={`flex items-center h-7 mb-1 type-heading transition-colors ${
        highlight ? 'text-[var(--color-accent)] bg-[var(--color-accent)]/15 ring-1 ring-inset ring-[var(--color-accent)]' : 'text-[var(--color-text-primary)]'
      }`}
    >
      {children}
    </div>
  )
}

function BackToWorkspaces({ onBack }: { onBack: () => void }): React.JSX.Element {
  return (
    <div className="mb-3">
      <Button variant="quiet" onClick={onBack} data-testid="workspaces-back">
        &larr; All workspaces
      </Button>
    </div>
  )
}

// ── Worktree Folders on Disk ─────────────────────────────────────────
function WorktreeFoldersOnDisk({
  project,
  fetchProjects
}: {
  project: ReturnType<typeof useProjectsStore.getState>['projects'][number]
  fetchProjects: () => Promise<void>
}): React.JSX.Element {
  const tip = useTip()
  const [diskWorktrees, setDiskWorktrees] = useState<
    Array<{ path: string; branch: string; isMain: boolean; isBare: boolean }>
  >([])
  const [loading, setLoading] = useState(true)
  const [reopening, setReopening] = useState<string | null>(null)
  const [reopenError, setReopenError] = useState<{ path: string; message: string } | null>(null)

  useEffect(() => {
    let cancelled = false
    setLoading(true)
    daemonCliGet<any[]>(primaryScope(), 'git/worktrees', { path: project.path })
      .then((wts) => {
        if (!cancelled) {
          setDiskWorktrees(asArray(wts))
          setLoading(false)
        }
      })
      .catch(() => {
        if (!cancelled) setLoading(false)
      })
    return () => {
      cancelled = true
    }
  }, [project.path, project.workspaces])

  // Determine which disk worktrees are active (have a workspace record)
  const activeWorktreePaths = new Set(
    project.workspaces
      .filter((ws) => ws.worktreePath)
      .map((ws) => ws.worktreePath!)
  )
  // Also consider the main project path as active if a branch workspace points to it
  const mainWorkspaceExists = project.workspaces.some((ws) => ws.type === 'branch')

  const handleReopen = async (wt: { path: string; branch: string }): Promise<void> => {
    setReopening(wt.path)
    setReopenError(null)
    try {
      // POST body is camelCase: the daemon's ReopenWorktreeBody reads
      // projectPath/worktreePath/branch. (The pre-migration invoke passed a
      // `projectId` key that the Tauri command — which expects
      // `project_path` — never consumed; the handler only needs the
      // worktree path + branch and echoes project_path back, so we now send
      // the correct project.path.)
      await daemonCliPost(primaryScope(), 'git/reopen-worktree', {
        projectPath: project.path,
        worktreePath: wt.path,
        branch: wt.branch
      })
      await fetchProjects()
    } catch (err) {
      console.error('Reopen worktree failed:', err)
      const raw = err instanceof Error ? err.message : String(err)
      setReopenError({ path: wt.path, message: raw.replace(/[.\s]+$/, '') || `${PRODUCT_NAME} couldn\u2019t reach this server` })
    } finally {
      setReopening(null)
    }
  }

  if (loading) {
    return (
      <SettingsGroup title="Worktree folders on disk" card>
        <LoadingRow label="Looking for worktrees on disk" />
      </SettingsGroup>
    )
  }

  // Filter out bare worktrees
  const nonBare = diskWorktrees.filter((wt) => !wt.isBare)
  if (nonBare.length === 0) return <></>

  return (
    <SettingsGroup
      title="Worktree folders on disk"
      card
      badge={<span className="type-badge tabular-nums text-[var(--color-text-secondary)]">{nonBare.length}</span>}
    >
      {nonBare.map((wt) => {
        const isActive = wt.isMain
          ? mainWorkspaceExists
          : activeWorktreePaths.has(wt.path)

        return (
          <div key={wt.path} className="flex items-center justify-between gap-6 px-4 py-3">
            <div className="flex-1 min-w-0">
              <div className={`${SETTING_ROW_LABEL} truncate`}>{wt.branch}</div>
              {/* A long path shows only its end: the full path shows on hover whatever the setting. */}
              <div className={`${SETTING_ROW_HINT} truncate`} title={wt.path.length > 50 ? wt.path : tip(wt.path)}>
                {wt.path.length > 50 ? '…' + wt.path.slice(-47) : wt.path}
              </div>
              {reopenError?.path === wt.path && (
                <p role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-1">
                  Couldn&rsquo;t reopen it: {reopenError.message}. Nothing changed; try again.
                </p>
              )}
            </div>
            {isActive ? (
              <Tag tone="ok" className="flex-shrink-0">Open</Tag>
            ) : (
              <Button variant="quiet" className="flex-shrink-0" onClick={() => handleReopen(wt)} disabled={reopening === wt.path}>
                {reopening === wt.path ? 'Reopening…' : 'Reopen'}
              </Button>
            )}
          </div>
        )
      })}
    </SettingsGroup>
  )
}

// ── Workspace Detail (right panel content) ─────────────────────────────
function ProjectDetail({
  project,
  projects,
  focusGroups,
  focusGroupsEnabled,
  assignProjectToGroup,
  fetchProjects,
  onBack,
  onSwitchProject,
  lastTabRef,
}: {
  project: ReturnType<typeof useProjectsStore.getState>['projects'][number]
  projects: ReturnType<typeof useProjectsStore.getState>['projects']
  /** One page at a time: back to the list. Side by side there is none. */
  onBack?: () => void
  onSwitchProject: (id: string) => void
  lastTabRef: React.MutableRefObject<WorkspaceSettingsTab>
  focusGroups: ReturnType<typeof useFocusGroupsStore.getState>['focusGroups']
  focusGroupsEnabled: boolean
  assignProjectToGroup: (projectId: string, groupId: string | null) => Promise<void>
  fetchProjects: () => Promise<void>
}): React.JSX.Element {
  const tip = useTip()
  // The Org Chart group shows only while the server's Org Chart is on.
  const orgChartOn = useSettingsStore((s) => s.orgChart) === true
  // The Calls group ("Read call transcripts") shows only with voice rooms on.
  const voiceRoomsOn = useSettingsStore((s) => s.voiceRoomsPreview) === true
  const [agentEditorOpen, setAgentEditorOpen] = useState(false)
  const [agentEditorName, setAgentEditorName] = useState('')
  /** Generic stack-layer edit (arbitrary .md path via AIFileEditor). */
  const [contextFileEdit, setContextFileEdit] = useState<{ path: string; label: string } | null>(null)
  // The WakeupEditor lives alongside the other "agent editor"
  // takeovers (ClaudeMdEditor, AgentPersonaEditor, ProjectContextEditor)
  // so it fills the Settings content area without colliding with the
  // workspaces sidebar's stacking context. State is lifted from
  // HeartbeatsPanel so the editor can render at this level.
  const [wakeupEditingHb, setWakeupEditingHb] = useState<HeartbeatRow | null>(null)
  // Heartbeat refresh nonce — incremented when the wakeup editor
  // closes so the panel's k2_heartbeat_list query re-runs and
  // picks up any edits the agent made to the row.
  const [hbRefreshNonce, setHbRefreshNonce] = useState(0)
  // When agentMode is 'off' and there are no historical fires for this
  // workspace, there's no audit to show — hide History so we don't leave
  // an empty frame. A hidden mount still tracks onEmptyChange.
  const [historyEmpty, setHistoryEmpty] = useState(false)
  // 0.39.0f Phase 2.1: the workspace's primary agent identity, resolved
  // via the daemon-first `k2so_workspace_agent_display_name` helper
  // (which falls back to AGENT.md `name:` then folder basename). The
  // pre-unification code keyed off `mode` and hard-coded `__lead__` /
  // `k2so-agent` / `slug(project.name)`; that triplet drifted from
  // reality whenever the user renamed the agent or the workspace
  // identity changed. Resolving via the daemon keeps the Wakeup editor,
  // the HeartbeatsPanel header, and the SystemHeartbeatRow all in sync.
  // Empty string while loading — children handle the loading state by
  // suspending their reads until the name is known.
  const [primaryAgentName, setPrimaryAgentName] = useState('')
  // Canonical Agent Flow (canonical-agents PRD §9.2 / §9.3). The modal mode
  // (setup vs manage/undo) and the per-harness detected state drive the
  // canonical button label + which seed the modal launches with.
  const [canonicalModalMode, setCanonicalModalMode] = useState<'setup' | 'manage' | null>(null)
  const [canonicalProbes, setCanonicalProbes] = useState<HarnessProbe[]>([])
  // Consume the deep-link on first paint so manage → Heartbeats does not
  // flash Agent, and so a remount still sees the requested tab.
  const initialWorkspaceTab = useSettingsStore((s) => s.initialWorkspaceTab)
  const [settingsTab, setSettingsTab] = useState<WorkspaceSettingsTab>(
    () => parseWorkspaceSettingsTab(useSettingsStore.getState().initialWorkspaceTab) ?? lastTabRef.current,
  )
  useEffect(() => {
    const parsed = parseWorkspaceSettingsTab(initialWorkspaceTab)
    if (parsed) setSettingsTab(parsed)
    // A link to the old Worktrees / Import / API tab: land on that section.
    const section = advancedSectionFor(initialWorkspaceTab)
    if (section) {
      requestAnimationFrame(() => {
        document.querySelector(`[data-settings-id="${section}"]`)?.scrollIntoView({ block: 'start' })
      })
    }
  }, [initialWorkspaceTab])
  useEffect(() => {
    lastTabRef.current = settingsTab
  }, [settingsTab, lastTabRef])
  const selectSettingsTab = (tab: WorkspaceSettingsTab): void => {
    useSettingsStore.setState({ initialWorkspaceTab: null })
    setSettingsTab(tab)
  }
  // Postal (Beta): the tab shows only while the server's Postal switch is on
  // (`postal` in /boot-status features) and never for a Voice & Chat only
  // login. When it goes (the switch went off), land on Agent.
  const postalShown = usePostalTabShown(primaryScope())
  const visibleTabs = WORKSPACE_SETTINGS_TABS.filter((id) => id !== 'postal' || postalShown)
  useEffect(() => {
    if (!postalShown && settingsTab === 'postal') setSettingsTab('agent')
  }, [postalShown, settingsTab])

  // Close takeovers when the selected workspace changes — keep settingsTab
  // so the user stays on Context / Heartbeats / etc. while flipping agents.
  useEffect(() => {
    setAgentEditorOpen(false)
    setAgentEditorName('')
    setContextFileEdit(null)
    setWakeupEditingHb(null)
    setCanonicalModalMode(null)
    setHistoryEmpty(false)
  }, [project.id])

  const openContextEdit = useCallback((target: ContextEditTarget) => {
    if (target.kind === 'agent') {
      const name = primaryAgentName || project.name.toLowerCase().replace(/\s+/g, '-')
      setAgentEditorName(name)
      setAgentEditorOpen(true)
      return
    }
    if (target.kind === 'project') {
      setAgentEditorName('__claude_md__')
      setAgentEditorOpen(true)
      return
    }
    setContextFileEdit({ path: target.absPath, label: target.label })
  }, [primaryAgentName, project.name])

  // Detect per-harness canonical state (PRD §5.2) so the canonical button
  // reads "Set up …" vs "Manage / Undo". Re-runs when the modal closes so a
  // just-completed setup flips the label. Best-effort — a failure leaves the
  // button in its default "Set up …" state.
  useEffect(() => {
    let cancelled = false
    daemonCliPost<HarnessProbe[]>(primaryScope(), 'canonical/detect-state', { project_path: project.path })
      .then((p) => { if (!cancelled) setCanonicalProbes(asArray<HarnessProbe>(p)) })
      .catch((err) => { if (!cancelled) console.warn('[canonical-state] detect failed:', err) })
    return () => { cancelled = true }
  }, [project.path, canonicalModalMode])

  // Resolve the workspace's primary agent display name once per
  // project. Used by the WakeupEditor takeover (agentName prop) and
  // the HeartbeatsPanel (agentName prop). The fetch is a single
  // daemon call; the resolver is total so we always end up with a
  // non-empty string for non-`off` workspaces.
  useEffect(() => {
    let cancelled = false
    if ((project.agentMode || 'off') === 'off') {
      setPrimaryAgentName('')
      return () => { cancelled = true }
    }
    agentDisplayName(primaryScope(), project.path)
      .then((n) => { if (!cancelled) setPrimaryAgentName(n) })
      .catch((err) => {
        if (!cancelled) {
          console.error('[primary-agent-name] resolve failed:', err)
          setPrimaryAgentName('')
        }
      })
    // Agent rename live update: a rename anywhere repaints this page.
    const offIdentity = onAgentIdentityChanged(primaryScope(), (e) => {
      if (cancelled || !agentIdentityMatchesPath(e, project.path)) return
      const n = agentIdentityDisplayName(e)
      if (n) setPrimaryAgentName(n)
    })
    return () => { cancelled = true; offIdentity() }
  }, [project.path, project.agentMode])


  // Full-screen agent / context-file editor takeover (same pattern as CustomThemeCreator)
  if (contextFileEdit) {
    return (
      <SectionErrorBoundary>
        <div className="absolute inset-0 overflow-hidden bg-[var(--color-bg)]">
          <ContextLayerFileEditor
            filePath={contextFileEdit.path}
            label={contextFileEdit.label}
            projectPath={project.path}
            projectName={project.name}
            onClose={() => setContextFileEdit(null)}
          />
        </div>
      </SectionErrorBoundary>
    )
  }

  if (agentEditorOpen && agentEditorName) {
    return (
      <SectionErrorBoundary>
        <div className="absolute inset-0 overflow-hidden bg-[var(--color-bg)]">
          {agentEditorName === '__claude_md__' ? (
            <ClaudeMdEditor
              projectPath={project.path}
              projectName={project.name}
              onClose={() => setAgentEditorOpen(false)}
            />
          ) : agentEditorName === '__workspace_manager__' ? (
            <RoleSkillEditor
              role="workspace-manager"
              projectPath={project.path}
              projectName={project.name}
              onClose={() => setAgentEditorOpen(false)}
            />
          ) : agentEditorName === '__k2_agent__' ? (
            <RoleSkillEditor
              role="k2-agent"
              projectPath={project.path}
              projectName={project.name}
              onClose={() => setAgentEditorOpen(false)}
            />
          ) : (
            <AgentPersonaEditor
              agentName={agentEditorName}
              projectPath={project.path}
              onClose={() => setAgentEditorOpen(false)}
            />
          )}
        </div>
      </SectionErrorBoundary>
    )
  }

  // K2 Canonical Agent ceremony takeover (canonical-agents PRD §9.2). A
  // distinct full-area takeover (NOT routed through agentEditorName) because
  // it is a modal with the agent running + a structured plan/manifest
  // renderer, not the single-file AIFileEditor the persona editors use.
  if (canonicalModalMode) {
    return (
      <SectionErrorBoundary>
        <div className="absolute inset-0 overflow-hidden bg-[var(--color-bg)]">
          <CanonicalAgentModal
            projectPath={project.path}
            projectName={project.name}
            mode={canonicalModalMode}
            onClose={() => setCanonicalModalMode(null)}
          />
        </div>
      </SectionErrorBoundary>
    )
  }

  // Heartbeat WAKEUP.md takeover — same pattern as ClaudeMdEditor.
  // The state lives at this level (not in HeartbeatsPanel) so the
  // editor fills the Settings content area cleanly instead of being
  // squeezed inside the right-rail aside or fighting the workspaces
  // sidebar's stacking context with a fixed overlay.
  if (wakeupEditingHb) {
    // 0.39.0f Phase 2.1: agentName resolves through the daemon's
    // `k2so_workspace_agent_display_name` helper (see the
    // primaryAgentName useEffect above). The legacy mode→literal
    // mapping (`manager`→`__lead__`, `agent`→`k2so-agent`,
    // `custom`→slug(project.name)) drifted from AGENT.md whenever the
    // user renamed the agent; the single resolver keeps the editor
    // pointed at the actual on-disk identity. Empty string only
    // while the resolver is in-flight — fall back to the slug then.
    const wakeupAgentName = primaryAgentName
      || project.name.toLowerCase().replace(/\s+/g, '-')
    return (
      <SectionErrorBoundary>
        <div className="absolute inset-0 overflow-hidden bg-[var(--color-bg)]">
          <WakeupEditor
            projectPath={project.path}
            agentName={wakeupAgentName}
            heartbeat={wakeupEditingHb}
            otherHeartbeats={[]}
            onClose={() => {
              setWakeupEditingHb(null)
              setHbRefreshNonce((n) => n + 1)
            }}
          />
        </div>
      </SectionErrorBoundary>
    )
  }

  const agentMode = project.agentMode || 'off'
  const isManagerMode = agentMode === 'manager' || agentMode === 'coordinator' || agentMode === 'pod'

  const tabLabel: Record<WorkspaceSettingsTab, string> = {
    agent: 'Agent',
    permissions: 'Permissions',
    context: 'Context',
    connections: 'Connections',
    postal: FRIENDS_TAB_LABEL,
    skills: 'Skills',
    schedule: 'Heartbeats',
    mail: 'Mail',
    advanced: 'Advanced',
  }
  // Header + tab strip span the settings column. Forms keep the shared
  // reading width; Context and Heartbeats fill the height.
  const fillsHeight = settingsTab === 'context' || settingsTab === 'schedule'

  const openWorkspace = (): void => {
    const defaultWs = project.workspaces?.[0]
    if (defaultWs) {
      useProjectsStore.getState().setActiveWorkspace(project.id, defaultWs.id)
    }
    useSettingsStore.getState().closeSettings()
  }

  const workspaceActions = (
    <div className="flex items-center gap-2 flex-shrink-0">
      <SettingDropdown
        value={project.id}
        ariaLabel="Switch workspace"
        triggerLabel="Switch workspace"
        options={projects.map((p) => ({ value: p.id, label: workspaceAgentLabel(p) }))}
        onChange={(id) => onSwitchProject(id)}
      />
      <Button variant="quiet" onClick={openWorkspace}>
        Open workspace
      </Button>
    </div>
  )

  return (
    <div className="flex flex-col h-full min-h-0 w-full">
      <div className={`flex-shrink-0 w-full space-y-4 ${fillsHeight ? '' : 'max-w-[52rem]'}`}>
        {onBack && (
          <div className="flex items-center justify-between gap-3">
            <Button variant="quiet" onClick={onBack} data-testid="workspaces-back">
              &larr; All workspaces
            </Button>
            {workspaceActions}
          </div>
        )}

        <div className="flex items-center gap-3 min-w-0">
          <span className={AVATAR_ROUND}>
            <ProjectAvatar
              projectPath={project.path}
              projectName={project.name}
              projectColor={project.color}
              projectId={project.id}
              iconUrl={project.iconUrl}
              size={36}
            />
          </span>
          <div className="min-w-0 flex-1">
            <h2 className="type-title text-[var(--color-text-primary)] truncate">{workspaceAgentLabel(project)}</h2>
            <p className="type-hint text-[var(--color-text-secondary)] mt-0.5 truncate" title={tip(project.path)}>{project.path}</p>
          </div>
          {/* Side by side the actions share the name's line. */}
          {!onBack && workspaceActions}
        </div>

        <div
          role="tablist"
          aria-label="Workspace settings"
          className="flex flex-wrap gap-0.5 border-b border-[var(--color-border)] w-full"
        >
          {visibleTabs.map((id) => {
            const active = settingsTab === id
            return (
              <button
                key={id}
                role="tab"
                type="button"
                aria-selected={active}
                onClick={() => selectSettingsTab(id)}
                data-k2-focus=""
                className={`relative px-3 py-2 type-control transition-colors no-drag cursor-pointer border-b-2 -mb-px outline-none ${
                  active
                    ? 'border-[var(--color-accent)] text-[var(--color-text-primary)]'
                    : 'border-transparent text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)]'
                }`}
              >
                {tabLabel[id]}
                {id === 'postal' ? <BetaTag className="ml-1.5" /> : null}
              </button>
            )
          })}
        </div>
      </div>

      <div
        className={
          fillsHeight
            ? 'flex-1 min-h-0 overflow-hidden flex flex-col w-full pt-3 pb-3'
            : 'flex-1 overflow-y-auto min-h-0 pt-5 pb-8 w-full [scrollbar-gutter:stable]'
        }
      >
        {!fillsHeight && (
          <div className="w-full max-w-[52rem] space-y-6">
            {settingsTab === 'agent' && (
              <>
                <SettingsGroup title="Identity" card>
                  {/* The shared identity controls (`components/AgentIdentity`),
                      the same ones the room's Agent drawer tab shows. */}
                  <AgentPictureControls scope={primaryScope()} project={project} card />
                  <AgentDisplayNameField
                    scope={primaryScope()}
                    projectPath={project.path}
                    helpText={`The name ${PRODUCT_NAME} shows for this agent. Doesn't change the handle or address.`}
                    card
                  />
                  <AgentHandleField scope={primaryScope()} projectPath={project.path} projectHandle={project.handle} card />
                  <AgentColorPicker project={project} card />
                </SettingsGroup>

                <SettingsGroup title="Model" card>
                  <DefaultAgentSelector projectId={project.id} currentDefaultAgent={project.defaultAgent} />
                  <DefaultModelControls project={project} />
                </SettingsGroup>

                <SettingsGroup title="LLM tokens" card>
                  <WorkspaceLlmTokens scope={primaryScope()} projectId={project.id} />
                </SettingsGroup>

                <SettingsGroup title="Notifications" card>
                  <WorkspaceCompletionSoundToggle project={project} />
                  <WorkspacePhonePushToggle project={project} />
                </SettingsGroup>

                <WorkspaceTabsSettings project={project} scope={primaryScope()} />

                <SettingsGroup title="Workspace" card>
                  {focusGroupsEnabled && (
                    <SettingRow label="Focus group" field>
                      <SettingDropdown
                        fullWidth
                        value={project.focusGroupId ?? ''}
                        options={[
                          { value: '', label: 'No group' },
                          ...focusGroups.map((g) => ({ value: g.id, label: g.name })),
                        ]}
                        onChange={async (v) => {
                          await assignProjectToGroup(project.id, v || null)
                          await fetchProjects()
                        }}
                      />
                    </SettingRow>
                  )}
                  <FolderTrustRow scope={primaryScope()} projectPath={project.path} />
                  <BypassConsentRow scope={primaryScope()} workspace={project.id} agentName={project.name} />
                </SettingsGroup>

                <SettingsGroup title="Template" card>
                  {/* prd-agent-templates-v1 §7: this agent's setup, kept as
                      a template to make more like it. */}
                  <SaveTemplateRow project={project} />
                </SettingsGroup>

                <SettingsGroup title="Remove" card>
                  <SettingRow
                    label="Remove workspace"
                    hint="Asks what to do with its files and Apps first."
                  >
                    {/* 0.46.7: the same dialog as the sidebar's Remove (mode,
                        then a workspace's Apps and what they'd lose), never
                        a silent failure. */}
                    <Button
                      variant="quiet"
                      onClick={() =>
                        useRemoveWorkspaceDialogStore.getState().open({
                          projectId: project.id,
                          projectName: project.name,
                          projectPath: project.path,
                        })
                      }
                    >
                      Remove workspace
                    </Button>
                  </SettingRow>
                </SettingsGroup>
              </>
            )}

            {settingsTab === 'permissions' && (
              <PermissionAsksProvider project={project}>
                {/* The admin-agent switch (prd-k5-admin-agent-v3 §6.2): the top
                    row, only while the server lists admin-agents-v1. */}
                {primaryScope().serverSupports(ADMIN_AGENTS_FEATURE) ? (
                  <SettingsGroup title={ADMIN_AGENT_LABEL} card>
                    <AgentAdminAgentToggle project={project} scope={primaryScope()} />
                  </SettingsGroup>
                ) : null}
                <SettingsGroup title="Agents and secrets" card>
                  {/* First: the switch that lets this
                      agent ask for every other one on a card. */}
                  <AgentPermissionCardsRow project={project} />
                  <AgentsManageAgentsToggle project={project} />
                  <AgentsHireAgentsToggle project={project} />
                  <AgentsManageVaultToggle project={project} />
                  <AgentHandoffAcceptFrom project={project} />
                  <AgentHandoffSendAllow project={project} />
                  <AgentsRefreshChatToggle project={project} />
                </SettingsGroup>
                <SettingsGroup title="Compute" card>
                  <AgentsUseComputeToggle project={project} />
                  <AgentsOperateComputeToggle project={project} />
                  <AgentsManageComputeToggle project={project} />
                </SettingsGroup>
                {/* 0.47.1 (prd-agent-toolchains-v1): read-only; "No root: fenced"
                    when its fence is on. Hides itself where it can't be read. */}
                <AgentRootRow workspaceId={project.id} scope={primaryScope()} />
                {/* Virtual desktops (prd-linux-virtual-desktop-v1 LD-38): only on a
                    Linux server that has them; the row hides itself elsewhere. */}
                {primaryScope().serverSupports(VIRTUAL_DESKTOP_FEATURE) ? (
                  <SettingsGroup title="Desktop" card>
                    <AgentsVirtualDesktopToggle project={project} scope={primaryScope()} />
                  </SettingsGroup>
                ) : null}
                <SettingsGroup title="Database" card>
                  <DbAgentCreateToggle project={project} />
                  <AgentsManagePostgresToggle project={project} />
                </SettingsGroup>
                <SettingsGroup title="Projects and Gardens" card>
                  <AgentsManageProjectsToggle project={project} />
                  <AgentsManageGardensToggle project={project} />
                </SettingsGroup>
                {orgChartOn ? (
                  <SettingsGroup title="Org Chart" card>
                    <AgentsManageOrgChartToggle project={project} scope={primaryScope()} />
                  </SettingsGroup>
                ) : null}
                {voiceRoomsOn ? (
                  <SettingsGroup title="Calls" card>
                    <AgentsReadTranscriptsToggle project={project} scope={primaryScope()} />
                  </SettingsGroup>
                ) : null}
                <SettingsGroup title="Email sending" card>
                  <MailAgentSendControl project={project} />
                  {/* Agent email notices (N10): hides itself for a Member and on a
                      server without them. */}
                  <AgentEmailNoticesRow scope={primaryScope()} projectId={project.id} />
                </SettingsGroup>
                <SettingsGroup title="Hosted mail" card>
                  <MailManageToggle project={project} />
                  <MailAddressCapLine project={project} />
                </SettingsGroup>
                <SettingsGroup title="Apps" card>
                  <div className="px-4 pt-3 empty:hidden"><AskedChip row="projects.agents-can-manage-skin" /></div>
                  <AgentAppsAccess project={project} />
                </SettingsGroup>
                <SettingsGroup title="Agents on other servers" card>
                  <RemoteInstructToggle project={project} fetchProjects={fetchProjects} />
                </SettingsGroup>
                <SettingsGroup title="DNS" card>
                  <DnsManageToggle project={project} fetchProjects={fetchProjects} />
                </SettingsGroup>
              </PermissionAsksProvider>
            )}

            {settingsTab === 'connections' && (
              <PermissionAsksProvider project={project}>
                <SettingsGroup title="Connection rules" card settingId="projects.relations">
                  <AgentsCreateConnectionsToggle project={project} fetchProjects={fetchProjects} />
                </SettingsGroup>
                <ConnectedWorkspacesPanel projectId={project.id} />
              </PermissionAsksProvider>
            )}

            {settingsTab === 'postal' && postalShown && <PostalTab project={project} scope={primaryScope()} />}

            {settingsTab === 'skills' && (
              <ProjectSkillsPanel projectPath={project.path} onOpenEditor={(name) => { setAgentEditorName(name); setAgentEditorOpen(true) }} />
            )}

            {settingsTab === 'mail' && <MailWatchPanel projectPath={project.path} />}

            {settingsTab === 'advanced' && (
              <>
                <SettingsGroup title="Worktrees" card settingId="projects.worktrees">
                  {project.workspaces.map((ws) => (
                    // The card's row anatomy: the name, and under it what it is
                    // and its branch, on the card's text edge like every row.
                    <div key={ws.id} className="px-4 py-3 min-w-0" data-worktree-row="">
                      <div className={`${SETTING_ROW_LABEL} truncate`}>{ws.name}</div>
                      <div className={`${SETTING_ROW_HINT} truncate`}>
                        {ws.type === 'worktree' ? 'Worktree' : 'The main folder'}
                        {ws.branch ? `, on branch ${ws.branch}` : ''}
                      </div>
                    </div>
                  ))}
                  {project.workspaces.length === 0 && (
                    <EmptyRow
                      testId="worktrees-empty"
                      title="No worktrees yet"
                      hint="A worktree is a copy of this repo on its own branch, so an agent can work without touching yours. To start one, right-click this workspace in the sidebar and pick New Worktree."
                    />
                  )}
                </SettingsGroup>
                <WorktreeFoldersOnDisk project={project} fetchProjects={fetchProjects} />

                <WikiLocationPanel projectPath={project.path} />

                <div data-settings-id="projects.cursor-migrate">
                  <SettingsGroup title="Chat migrations" card>
                    <CursorMigrationPanel projectPath={project.path} />
                  </SettingsGroup>
                </div>

                <SettingsGroup title="API" card>
                  <PrimaryRoom>
                    <HideApiSessionsToggle project={project} />
                  </PrimaryRoom>
                  <WorkspaceHostSessionCapPanel projectPath={project.path} />
                </SettingsGroup>
                <WorkspaceApiKeysPanel workspaceSlug={workspaceGrantSlug(project)} />
              </>
            )}
          </div>
        )}

        {settingsTab === 'context' && (
          /* Full tab body: left stack + Canonical Agent | right FileViewer */
          <div className="h-full min-h-0 w-full" data-settings-id="projects.context-stack">
            <ContextStackEditor
              projectPath={project.path}
              onEdit={openContextEdit}
              canonicalSlot={
                <CanonicalAgentButton
                  probes={canonicalProbes}
                  projectPath={project.path}
                  onOpen={(mode) => setCanonicalModalMode(mode)}
                />
              }
            />
          </div>
        )}

        {settingsTab === 'schedule' && (
          <div className="flex flex-col h-full min-h-0" data-settings-id="projects.heartbeat">
            {/* Left: heartbeats roster · Right: run history — independent scroll */}
            <div className="flex-1 min-h-0 flex flex-row border border-[var(--color-border)]">
              <div className="flex-1 min-w-0 min-h-0 flex flex-col border-r border-[var(--color-border)]">
                <div className="flex-1 min-h-0 overflow-y-auto p-3 [scrollbar-gutter:stable]">
                  <div className="pb-3">
                    <RemindersList scope={primaryScope()} projectPath={project.path} manage />
                  </div>
                  <PrimaryRoom>
                    <HeartbeatsPanel
                      key={`hb-${hbRefreshNonce}`}
                      projectPath={project.path}
                      agentMode={project.agentMode || 'custom'}
                      agentName={primaryAgentName
                        || project.name.toLowerCase().replace(/\s+/g, '-')}
                      onConfigureWakeup={(row) => setWakeupEditingHb(row)}
                    />
                  </PrimaryRoom>
                </div>
                <div className="flex-shrink-0 border-t border-[var(--color-border)]">
                  <ShowHeartbeatSessionsToggle projectPath={project.path} />
                </div>
              </div>
              <div className="w-[min(44%,26rem)] min-w-[16rem] max-w-md flex-shrink-0 min-h-0 flex flex-col p-3">
                <HistoryPanel
                  projectPath={project.path}
                  onEmptyChange={setHistoryEmpty}
                  fillHeight
                />
              </div>
            </div>
          </div>
        )}
      </div>
    </div>
  )
}

// ── Host-session concurrent cap (workspace API tab) ─────────────────
//
// Per-workspace ceiling for concurrent live /v1 host-sessions (Ledger etc.).
// Default 15 (daemon env K2_SANDBOX_WORKSPACE_CELL_CAP); max 512.
// CLI: `k2 workspace api-host-session-cap get|set <ws>`.

function WorkspaceHostSessionCapPanel({ projectPath }: { projectPath: string }): React.JSX.Element {
  const [raw, setRaw] = useState<number | null | undefined>(undefined) // undefined=loading, null=inherit
  const [draft, setDraft] = useState('')
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const [hint, setHint] = useState<string | null>(null)

  const load = useCallback(async () => {
    setError(null)
    try {
      const s = await daemonCliGet<Record<string, unknown>>(primaryScope(), 'settings', { project: projectPath })
      const v = s.hostSessionCellCap ?? s.host_session_cell_cap
      if (v === null || v === undefined) {
        setRaw(null)
        setDraft('')
      } else {
        const n = typeof v === 'number' ? v : parseInt(String(v), 10)
        setRaw(Number.isFinite(n) ? n : null)
        setDraft(Number.isFinite(n) ? String(n) : '')
      }
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
      setRaw(null)
    }
  }, [projectPath])

  useEffect(() => {
    void load()
  }, [load])

  const save = async (value: string): Promise<void> => {
    setBusy(true)
    setError(null)
    setHint(null)
    try {
      await daemonCliPost(primaryScope(), 'workspace/set', {
        project: projectPath,
        fields: { host_session_cell_cap: value },
      })
      setHint(value === 'default' ? 'Saved. The server’s limit applies.' : `Saved: up to ${value} at once.`)
      await load()
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e))
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingRow
      settingId="projects.host-session-cell-cap"
      label="API sessions at once"
      hint="How many API sessions can run at the same time in this workspace, from 1 to 512. Left empty, the server’s limit applies."
      below={
        error ? (
          <p className="type-hint text-[var(--color-status-error-soft)]">{error}</p>
        ) : hint ? (
          <p className="type-hint text-[var(--color-status-ok-soft)]">{hint}</p>
        ) : undefined
      }
    >
      <Input
        type="number"
        min={1}
        max={512}
        placeholder="Server limit"
        value={draft}
        disabled={busy || raw === undefined}
        onChange={(e) => setDraft(e.target.value)}
        aria-label="API sessions at once"
        className="w-28 type-control"
      />
      <Button variant="quiet" disabled={busy || raw === undefined || !draft.trim()} onClick={() => void save(draft.trim())}>
        Save
      </Button>
      <Button variant="quiet" disabled={busy || raw === undefined || raw === null} onClick={() => void save('default')}>
        Use server limit
      </Button>
    </SettingRow>
  )
}

// ── Show Heartbeat Sessions Toggle ──────────────────────────────────
//
// Per-workspace flag controlling whether heartbeat fires open a tab in
// the Tauri window. Default OFF (silent autonomous run, the v2-headless
// vision default). When ON, each fire opens a background tab (no focus
// steal); the user closes it when done auditing. State lives in
// `projects.show_heartbeat_sessions` (migration 0034).

function ShowHeartbeatSessionsToggle({ projectPath }: { projectPath: string }): React.JSX.Element {
  const [enabled, setEnabled] = useState<boolean | null>(null) // null = loading
  const [busy, setBusy] = useState(false)

  useEffect(() => {
    let cancelled = false
    invoke<boolean>('k2_workspace_get_show_heartbeat_sessions', { projectPath })
      .then((v) => { if (!cancelled) setEnabled(v) })
      .catch((err) => {
        // Surface the error rather than silently defaulting — a missing
        // row here means the project_id resolution broke and the toggle
        // would otherwise lie to the user about its state.
        console.error('[show-heartbeat-sessions] read failed', err)
      })
    return () => { cancelled = true }
  }, [projectPath])

  const toggle = async (): Promise<void> => {
    if (enabled === null || busy) return
    const next = !enabled
    setBusy(true)
    setEnabled(next) // optimistic
    try {
      await daemonCliPost(primaryScope(), 'heartbeat/set-show-sessions', {
        project_path: projectPath,
        enabled: next,
      })
    } catch (err) {
      console.error('[show-heartbeat-sessions] write failed', err)
      setEnabled(!next) // revert on failure
    } finally {
      setBusy(false)
    }
  }

  if (enabled === null) {
    return (
      <div className="type-hint text-[var(--color-text-muted)]">Loading…</div>
    )
  }

  return (
    <SettingSwitchRow
      control={
        <Toggle
          checked={enabled}
          onChange={toggle}
          disabled={busy}
          aria-label={enabled ? 'Heartbeats open background tabs' : 'Heartbeats run in the background'}
          title={enabled ? 'Heartbeats open background tabs' : 'Heartbeats run in the background'}
        />
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Show heartbeat sessions in tabs
          </div>
          <div className="type-hint text-[var(--color-text-secondary)] mt-0.5 leading-relaxed">
            {enabled
              ? 'Each heartbeat opens a background tab in this window until you close it, so you can follow the agent\'s work.'
              : 'Heartbeats run in the background (recommended). See them any time in the sidebar Heartbeats panel.'}
          </div>
    </SettingSwitchRow>
  )
}

// ── Agent permission rows ──────────────────────────────────────────
// The per-agent permission switches below render in two places: here
// (Settings → Workspaces → Agent, a bordered box with the full
// description) and in the room's Agent drawer tab (`compact`: the label
// and the switch only, so they fit a narrow drawer). One component each,
// one writer each; the drawer never forks its own form.
function permissionDescClass(compact: boolean): string {
  return compact ? 'hidden' : SETTING_ROW_HINT
}

// ── DNS K1 Per-workspace DNS-manage opt-in ─────────────────────────
// Lets agents create/update/delete DNS records for THIS workspace.
// DEFAULTS OFF / fail-closed. The daemon ENFORCES this server-side via
// `dns_manage_allowed_for_path` (app master OR per-workspace). Reads
// from the projects store (`dnsManageEnabled`); writes via /cli/dns-manage.
export function DnsManageToggle({
  project,
  compact = false,
  readOnly = false,
  fetchProjects,
}: {
  project: ProjectWithWorkspaces
  /** Drawer Agent tab: the label and switch only (no description box). */
  compact?: boolean
  /** Shown but not flippable: a room on another server, or a role below the route floor. */
  readOnly?: boolean
  fetchProjects: () => Promise<void>
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const enabled = (project.dnsManageEnabled ?? 0) === 1
  // The app-level master (K2 Connect → "Allow agents to manage DNS records")
  // OR-overrides this per-workspace flag server-side
  // (`dns_manage_allowed_for_path`): with the master ON, DNS manage is
  // allowed here even while this toggle shows OFF. Surface that so an
  // OFF toggle never reads as a deny it doesn't enforce.
  const globalAllow = useSettingsStore((s) => s.dnsManageEnabled)

  const toggle = async (): Promise<void> => {
    if (busy || readOnly) return
    const next = !enabled
    setBusy(true)
    try {
      await daemonCliPostQuery(primaryScope(), 'dns-manage', {
        project: project.path,
        enable: next ? '1' : '0',
      })
      await fetchProjects()
      save.saved()
    } catch (err) {
      console.error('[dns-manage] write failed', err)
      save.failed(err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      compact={compact}
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          size={compact ? 'sm' : 'md'}
          checked={enabled}
          onChange={toggle}
          disabled={busy || readOnly}
          data-settings-id="projects.dns-manage-enabled"
          aria-label={enabled ? 'Agents may manage DNS for this workspace' : 'Agents cannot manage DNS for this workspace'}
          title={enabled ? 'Agents may manage DNS for this workspace' : 'Agents cannot manage DNS for this workspace'}
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Let this agent manage DNS
            <AskedChip row="projects.dns-manage-enabled" />
          </div>
          <div className={permissionDescClass(compact)}>
            It can create, change and delete DNS records for this workspace. Leave it off unless the agent needs it.
          </div>
          {!enabled && globalAllow && !readOnly && (
            <div className="type-hint text-[var(--color-status-warn-text)] mt-1 leading-relaxed">
              Currently allowed anyway: &ldquo;Agents can change DNS records&rdquo; (Settings →
              Tunnel → Policies) is on for every workspace.
            </div>
          )}
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}

// k2 sidecar v1 — "Let this agent manage its sidecars" (until 0.46.12
// "hire and manage agents"; hiring is AgentsHireAgentsToggle below).
// DEFAULTS OFF. Lets this workspace's main agent open and stop sidecars.
// Writes POST /cli/agent-access/set `{workspace, toggle: 'agents_manage',
// value}` (Owner/Admin). Optimistic store patch; do not fetchProjects() on
// this path.
export function AgentsManageAgentsToggle({
  project,
  compact = false,
  readOnly = false,
}: {
  project: ProjectWithWorkspaces
  /** Drawer Agent tab: the label and switch only (no description box). */
  compact?: boolean
  /** Shown but not flippable: a room on another server, or a role below the route floor. */
  readOnly?: boolean
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const enabled = (project.agentsCanManageAgents ?? 0) === 1

  const toggle = async (): Promise<void> => {
    if (busy || readOnly) return
    const next = !enabled
    const before = project.agentsCanManageAgents
    setBusy(true)
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, agentsCanManageAgents: next ? 1 : 0 } : p,
      ),
    }))
    try {
      await daemonCliPost(primaryScope(), 'agent-access/set', {
        workspace: project.path,
        toggle: 'agents_manage',
        value: next,
      })
      noteOptimisticProjectsMutationSuccess()
      save.saved()
      emitProjectsChanged()
    } catch (err) {
      useProjectsStore.setState((s) => ({
        projects: s.projects.map((p) =>
          p.id === project.id ? { ...p, agentsCanManageAgents: before } : p,
        ),
      }))
      console.error('[agent-access] write failed', err)
      save.failed(err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      compact={compact}
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          size={compact ? 'sm' : 'md'}
          checked={enabled}
          onChange={toggle}
          disabled={busy || readOnly}
          data-settings-id="projects.agents-can-manage-agents"
          aria-label={
            enabled
              ? 'This workspace\'s main agent may open and stop sidecars'
              : 'This workspace\'s agent cannot open or stop sidecars'
          }
          title={
            enabled
              ? 'This workspace\'s main agent may open and stop sidecars'
              : 'This workspace\'s agent cannot open or stop sidecars'
          }
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Let this agent manage its sidecars
            <AskedChip row="projects.agents-can-manage-agents" />
          </div>
          <div className={permissionDescClass(compact)}>
            It can open and stop sidecars, its helper agents in this workspace. Sidecars can&rsquo;t do this themselves.
          </div>
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}

// "Let this agent hire agents" (0.46.12; migration 0299). DEFAULTS
// OFF; on wherever the old "hire and manage agents" switch was on. Lets this
// workspace's main agent run `k2 agent hire` (a new workspace, a template
// hire). Writes POST /cli/agent-access/set `{workspace, toggle:
// 'agents_hire', value}` (Owner/Admin). Optimistic store patch; do not
// fetchProjects() on this path.
export function AgentsHireAgentsToggle({
  project,
  compact = false,
  readOnly = false,
}: {
  project: ProjectWithWorkspaces
  /** Drawer Agent tab: the label and switch only (no description box). */
  compact?: boolean
  /** Shown but not flippable: a room on another server, or a role below the route floor. */
  readOnly?: boolean
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const enabled = (project.agentsCanHireAgents ?? 0) === 1

  const toggle = async (): Promise<void> => {
    if (busy || readOnly) return
    const next = !enabled
    const before = project.agentsCanHireAgents
    setBusy(true)
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, agentsCanHireAgents: next ? 1 : 0 } : p,
      ),
    }))
    try {
      await daemonCliPost(primaryScope(), 'agent-access/set', {
        workspace: project.path,
        toggle: 'agents_hire',
        value: next,
      })
      noteOptimisticProjectsMutationSuccess()
      save.saved()
      emitProjectsChanged()
    } catch (err) {
      useProjectsStore.setState((s) => ({
        projects: s.projects.map((p) =>
          p.id === project.id ? { ...p, agentsCanHireAgents: before } : p,
        ),
      }))
      console.error('[agent-access] write failed', err)
      save.failed(err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      compact={compact}
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          size={compact ? 'sm' : 'md'}
          checked={enabled}
          onChange={toggle}
          disabled={busy || readOnly}
          data-settings-id="projects.agents-can-hire-agents"
          aria-label={
            enabled
              ? 'This workspace\'s main agent may hire new agents'
              : 'This workspace\'s agent cannot hire new agents'
          }
          title={
            enabled
              ? 'This workspace\'s main agent may hire new agents'
              : 'This workspace\'s agent cannot hire new agents'
          }
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Let this agent hire agents
            <AskedChip row="projects.agents-can-hire-agents" />
          </div>
          <div className={permissionDescClass(compact)}>
            It can hire new agents, each with its own workspace. Only its main session can, never a sidecar. It passes on only switches it has itself, never database access or compute; you&rsquo;re asked for the rest.
          </div>
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}

// K2 vault (prd-k2-vault-v1 §16.1, KV39) — "Allow managing server-wide
// secrets". DEFAULTS OFF. Same single writer as the row above:
// POST /cli/agent-access/set `{workspace, toggle: 'vault_manage', value}`
// (Owner/Admin). Optimistic store patch; no projects refetch here.
export function AgentsManageVaultToggle({
  project,
  compact = false,
  readOnly = false,
}: {
  project: ProjectWithWorkspaces
  /** Drawer Agent tab: the label and switch only (no description box). */
  compact?: boolean
  /** Shown but not flippable: a room on another server, or a role below the route floor. */
  readOnly?: boolean
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const enabled = (project.agentsCanManageVault ?? 0) === 1

  const toggle = async (): Promise<void> => {
    if (busy || readOnly) return
    const next = !enabled
    const before = project.agentsCanManageVault
    setBusy(true)
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, agentsCanManageVault: next ? 1 : 0 } : p,
      ),
    }))
    try {
      await daemonCliPost(primaryScope(), 'agent-access/set', {
        workspace: project.path,
        toggle: 'vault_manage',
        value: next,
      })
      noteOptimisticProjectsMutationSuccess()
      save.saved()
      emitProjectsChanged()
    } catch (err) {
      useProjectsStore.setState((s) => ({
        projects: s.projects.map((p) =>
          p.id === project.id ? { ...p, agentsCanManageVault: before } : p,
        ),
      }))
      console.error('[agent-access] vault_manage write failed', err)
      save.failed(err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      compact={compact}
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          size={compact ? 'sm' : 'md'}
          checked={enabled}
          onChange={toggle}
          disabled={busy || readOnly}
          data-settings-id="projects.agents-can-manage-vault"
          aria-label={
            enabled
              ? 'This workspace\'s main agent may manage server-wide secrets'
              : 'This workspace\'s agent cannot manage server-wide secrets'
          }
          title={
            enabled
              ? 'This workspace\'s main agent may manage server-wide secrets'
              : 'This workspace\'s agent cannot manage server-wide secrets'
          }
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Let this agent manage server-wide secrets
            <AskedChip row="projects.agents-can-manage-vault" />
          </div>
          <div className={permissionDescClass(compact)}>
            It can share this server&rsquo;s secrets with other workspaces, never with itself. Seeing a secret&rsquo;s value still needs you.
          </div>
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}

// K2 compute nodes — "Allow compute nodes". DEFAULTS OFF. The single
// control for an agent's compute (it lives here with the
// other agent permissions, not in Settings → Compute). Writes POST
// /cli/agent-access/set `{workspace, toggle: 'compute', value}` (Owner/Admin)
// via `setWorkspaceComputeSwitch`; the daemon then grants every machine
// switched on (default limits) and grants machines added later; off removes
// every grant. Optimistic store patch; no projects refetch here.
export function AgentsUseComputeToggle({
  project,
  compact = false,
  readOnly = false,
}: {
  project: ProjectWithWorkspaces
  /** Drawer Agent tab: the label and switch only (no description box). */
  compact?: boolean
  /** Shown but not flippable: a room on another server, or a role below the route floor. */
  readOnly?: boolean
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const [result, setResult] = useState<string | null>(null)
  const [error, setError] = useState<string | null>(null)
  const enabled = (project.agentsCanUseCompute ?? 0) === 1

  const toggle = async (): Promise<void> => {
    if (busy || readOnly) return
    const next = !enabled
    const before = project.agentsCanUseCompute
    setBusy(true)
    setError(null)
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, agentsCanUseCompute: next ? 1 : 0 } : p,
      ),
    }))
    try {
      const out = await setWorkspaceComputeSwitch(project.path, next)
      noteOptimisticProjectsMutationSuccess()
      save.saved()
      emitProjectsChanged()
      if (next) {
        const machines = [...(out.granted ?? []), ...(out.kept ?? [])]
        setResult(
          machines.length === 0
            ? 'No machines switched on yet. Ones you add in Settings → Compute are granted automatically.'
            : `Can use ${machines.length === 1 ? '1 machine' : `${machines.length} machines`}: ${machines.join(', ')}.`,
        )
      } else {
        setResult(null)
      }
    } catch (err) {
      useProjectsStore.setState((s) => ({
        projects: s.projects.map((p) =>
          p.id === project.id ? { ...p, agentsCanUseCompute: before } : p,
        ),
      }))
      setError(computeErrorMessage(err))
      console.error('[agent-access] compute write failed', err)
      save.reset()
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      compact={compact}
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          size={compact ? 'sm' : 'md'}
          checked={enabled}
          onChange={toggle}
          aria-label="Let this agent use compute nodes"
          disabled={busy || readOnly}
          data-settings-id="projects.agents-can-use-compute"
          title={
            enabled
              ? 'This workspace\'s agents may run jobs on your compute machines'
              : 'This workspace\'s agents cannot use compute machines'
          }
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Let this agent use compute nodes
            <AskedChip row="projects.agents-can-use-compute" />
          </div>
          <div className={permissionDescClass(compact)}>
            It can run builds and tests on the machines you&rsquo;ve switched on in Settings &rarr; Compute, and on ones you add later.
          </div>
          {result ? (
            <div className="type-hint text-[var(--color-text-secondary)] mt-1" data-testid="agents-compute-result">
              {result}
            </div>
          ) : null}
          {error ? (
            <div className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="agents-compute-error">
              {error}
            </div>
          ) : null}
    </SettingSwitchRow>
  )
}

// Node admin (prd-k2-node-admin-v1 Q14, 0156) — "Allow this agent to
// operate compute nodes". DEFAULTS OFF. The owner's standing approval for
// the operate class only (narrow, pause/drain/resume, update to a newer
// signed build, roll back, restart a service); root actions still wait for
// the owner every time. Writes POST /cli/agent-access/set `{workspace,
// toggle: 'compute_operate', value}` (Owner/Admin) via
// `setWorkspaceComputeOperate`, the same route as `k2 compute operate`.
// Owner/Admin only: a Member never sees it; until whoami answers it shows
// but can't be flipped. Optimistic store patch; no projects refetch here.
export type OperateComputeRole = 'owner' | 'admin' | 'member'

export function operateComputeVisibility(role: OperateComputeRole | null): { show: boolean; canFlip: boolean } {
  if (role === 'member') return { show: false, canFlip: false }
  return { show: true, canFlip: role === 'owner' || role === 'admin' }
}

export function AgentsOperateComputeToggle({
  project,
  compact = false,
  readOnly = false,
}: {
  project: ProjectWithWorkspaces
  /** Drawer Agent tab: the label and switch only (no description box). */
  compact?: boolean
  /** Shown but not flippable: a room on another server, or a role below the route floor. */
  readOnly?: boolean
}): React.JSX.Element | null {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const [error, setError] = useState<string | null>(null)
  const [role, setRole] = useState<OperateComputeRole | null>(null)
  const enabled = (project.agentsCanOperateCompute ?? 0) === 1

  useEffect(() => {
    let cancelled = false
    void fetchViewerRole().then((r) => {
      if (!cancelled) setRole(r)
    })
    return () => {
      cancelled = true
    }
  }, [])

  const { show, canFlip } = operateComputeVisibility(role)
  if (!show) return null

  const toggle = async (): Promise<void> => {
    if (busy || !canFlip || readOnly) return
    const next = !enabled
    const before = project.agentsCanOperateCompute
    setBusy(true)
    setError(null)
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, agentsCanOperateCompute: next ? 1 : 0 } : p,
      ),
    }))
    try {
      await setWorkspaceComputeOperate(project.path, next)
      noteOptimisticProjectsMutationSuccess()
      save.saved()
      emitProjectsChanged()
    } catch (err) {
      useProjectsStore.setState((s) => ({
        projects: s.projects.map((p) =>
          p.id === project.id ? { ...p, agentsCanOperateCompute: before } : p,
        ),
      }))
      setError(computeErrorMessage(err))
      console.error('[agent-access] compute_operate write failed', err)
      save.reset()
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      compact={compact}
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          size={compact ? 'sm' : 'md'}
          checked={enabled}
          onChange={toggle}
          aria-label="Let this agent operate compute nodes"
          disabled={busy || !canFlip || readOnly}
          data-settings-id="projects.agents-can-operate-compute"
          title={
            !canFlip
              ? 'Checking that you are the owner or an admin of this server'
              : enabled
                ? 'This agent can pause, resume, update and restart your compute machines'
                : 'This workspace\'s agent cannot operate compute machines'
          }
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Let this agent operate compute nodes
            <BetaTag className="ml-2" />
            <AskedChip row="projects.agents-can-operate-compute" />
          </div>
          <div className={permissionDescClass(compact)}>
            It can pause, resume, update and restart your compute machines without asking. Changes that need full control of a machine still ask you.
          </div>
          {error ? (
            <div className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="agents-compute-operate-error">
              {error}
            </div>
          ) : null}
    </SettingSwitchRow>
  )
}

// Agents manage compute nodes (0194) — "Allow managing
// compute nodes". DEFAULTS OFF. On: a local agent from this workspace adds
// and confirms machines, renames, pauses/drains/resumes, retires and routes
// them, and grants or revokes them for any workspace, each act an Access
// Audit line (add and confirm also drop an owner inbox note). The preview
// flag, removing a machine and this switch stay the owner's. Writes POST
// /cli/agent-access/set `{workspace, toggle: 'compute_manage', value}` via
// `setWorkspaceComputeManage` (same route as `k2 compute manage`). The
// daemon lets only the owner flip it: an Admin sees it read-only, a Member
// never sees it; until whoami answers it shows but can't be flipped. The
// check lives in the daemon; this only shows the switch.
export function manageComputeVisibility(role: OperateComputeRole | null): { show: boolean; canFlip: boolean } {
  if (role === 'member') return { show: false, canFlip: false }
  return { show: true, canFlip: role === 'owner' }
}

export function AgentsManageComputeToggle({
  project,
  compact = false,
  readOnly = false,
}: {
  project: ProjectWithWorkspaces
  /** Drawer Agent tab: the label and switch only (no description box). */
  compact?: boolean
  /** Shown but not flippable: a room on another server. */
  readOnly?: boolean
}): React.JSX.Element | null {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const [error, setError] = useState<string | null>(null)
  const [role, setRole] = useState<OperateComputeRole | null>(null)
  const enabled = (project.agentsCanManageCompute ?? 0) === 1

  useEffect(() => {
    let cancelled = false
    void fetchViewerRole().then((r) => {
      if (!cancelled) setRole(r)
    })
    return () => {
      cancelled = true
    }
  }, [])

  const { show, canFlip } = manageComputeVisibility(role)
  if (!show) return null

  const toggle = async (): Promise<void> => {
    if (busy || !canFlip || readOnly) return
    const next = !enabled
    const before = project.agentsCanManageCompute
    setBusy(true)
    setError(null)
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, agentsCanManageCompute: next ? 1 : 0 } : p,
      ),
    }))
    try {
      await setWorkspaceComputeManage(project.path, next)
      noteOptimisticProjectsMutationSuccess()
      save.saved()
      emitProjectsChanged()
    } catch (err) {
      useProjectsStore.setState((s) => ({
        projects: s.projects.map((p) =>
          p.id === project.id ? { ...p, agentsCanManageCompute: before } : p,
        ),
      }))
      setError(computeErrorMessage(err))
      console.error('[agent-access] compute_manage write failed', err)
      save.reset()
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      compact={compact}
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          size={compact ? 'sm' : 'md'}
          checked={enabled}
          onChange={toggle}
          aria-label="Let this agent manage compute nodes"
          disabled={busy || !canFlip || readOnly}
          data-settings-id="projects.agents-can-manage-compute"
          title={
            role === null
              ? 'Checking that you are the owner of this server'
              : !canFlip
                ? 'Only the server\'s owner can change this'
                : enabled
                  ? 'This workspace\'s agent manages your compute machines (logged)'
                  : 'This workspace\'s agent cannot manage your compute machines'
          }
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Let this agent manage compute nodes
            <BetaTag className="ml-2" />
            <AskedChip row="projects.agents-can-manage-compute" />
          </div>
          <div className={permissionDescClass(compact)}>
            It can add, rename, pause, retire and route compute machines, and grant them to any workspace, without asking. Turning compute on or off and removing a machine stay with you.
          </div>
          {error ? (
            <div className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="agents-compute-manage-error">
              {error}
            </div>
          ) : null}
    </SettingSwitchRow>
  )
}

// Postgres versions (0201, prd-pg17-and-db-upgrade-v1 §12) — "Allow this
// agent to manage Postgres versions" (`db_upgrade`). DEFAULTS OFF. On: a
// local agent from this workspace may check, move and roll back its own and
// its Apps' databases to a newer Postgres, create on a chosen version and
// tidy empty clusters, each act audited. Deleting the old copy, other
// workspaces' databases and `--all` stay the owner's. Writes POST
// /cli/agent-access/set `{workspace, toggle: 'db_upgrade', value}`. The
// daemon lets the owner raise it and the owner or an Admin lower it (the
// Apps-switch floor): an Admin sees it flippable only while it is on, a
// Member never sees it. The check lives in the daemon.
export function dbUpgradeVisibility(
  role: OperateComputeRole | null,
  enabled: boolean,
): { show: boolean; canFlip: boolean } {
  if (role === 'member') return { show: false, canFlip: false }
  if (role === 'owner') return { show: true, canFlip: true }
  if (role === 'admin') return { show: true, canFlip: enabled }
  return { show: true, canFlip: false }
}

export function AgentsManagePostgresToggle({
  project,
  compact = false,
  readOnly = false,
}: {
  project: ProjectWithWorkspaces
  compact?: boolean
  readOnly?: boolean
}): React.JSX.Element | null {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const [error, setError] = useState<string | null>(null)
  const [role, setRole] = useState<OperateComputeRole | null>(null)
  const enabled = (project.agentsCanUpgradePostgres ?? 0) === 1

  useEffect(() => {
    let cancelled = false
    void fetchViewerRole().then((r) => {
      if (!cancelled) setRole(r)
    })
    return () => {
      cancelled = true
    }
  }, [])

  const { show, canFlip } = dbUpgradeVisibility(role, enabled)
  if (!show) return null

  const toggle = async (): Promise<void> => {
    if (busy || !canFlip || readOnly) return
    const next = !enabled
    const before = project.agentsCanUpgradePostgres
    setBusy(true)
    setError(null)
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, agentsCanUpgradePostgres: next ? 1 : 0 } : p,
      ),
    }))
    try {
      await setWorkspaceDbUpgrade(project.path, next)
      noteOptimisticProjectsMutationSuccess()
      save.saved()
      emitProjectsChanged()
    } catch (err) {
      useProjectsStore.setState((s) => ({
        projects: s.projects.map((p) =>
          p.id === project.id ? { ...p, agentsCanUpgradePostgres: before } : p,
        ),
      }))
      setError(computeErrorMessage(err))
      console.error('[agent-access] db_upgrade write failed', err)
      save.reset()
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      compact={compact}
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          size={compact ? 'sm' : 'md'}
          checked={enabled}
          onChange={toggle}
          aria-label="Let this agent manage Postgres versions"
          disabled={busy || !canFlip || readOnly}
          data-settings-id="projects.agents-can-upgrade-postgres"
          title={
            role === null
              ? 'Checking your role on this server'
              : !canFlip
                ? 'Only the server\'s owner can turn this on (an Admin may turn it off)'
                : enabled
                  ? 'This workspace\'s agent manages its databases\' Postgres versions (logged)'
                  : 'This workspace\'s agent cannot change Postgres versions'
          }
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Let this agent manage Postgres versions
          </div>
          <div className={permissionDescClass(compact)}>
            It can create databases on a chosen Postgres version, move them to a newer one, and roll back. Deleting the old copy stays with you.
          </div>
          {error ? (
            <div className="type-hint text-[var(--color-status-error-soft)] mt-1" data-testid="agents-db-upgrade-error">
              {error}
            </div>
          ) : null}
    </SettingSwitchRow>
  )
}

// K2 projects (0162) — "Manage K2 projects". DEFAULTS
// ON (projects are open by default). Off: this workspace's agent gets 403
// `agent_permission_off` on every project mutation (create, rename, delete,
// members, settings); reading projects and posting in its project chat
// stay allowed. Same single writer as the rows above: POST
// /cli/agent-access/set `{workspace, toggle: 'projects_manage', value}`
// (Owner/Admin; an agent can never flip it). Optimistic store patch; no
// projects refetch here.
export function AgentsManageProjectsToggle({
  project,
  compact = false,
  readOnly = false,
}: {
  project: ProjectWithWorkspaces
  /** Drawer Agent tab: the label and switch only (no description box). */
  compact?: boolean
  /** Shown but not flippable: a room on another server, or a role below the route floor. */
  readOnly?: boolean
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  // Absent (an older daemon) reads as on: that is the column default.
  const enabled = (project.agentsCanManageProjects ?? 1) === 1

  const toggle = async (): Promise<void> => {
    if (busy || readOnly) return
    const next = !enabled
    const before = project.agentsCanManageProjects
    setBusy(true)
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, agentsCanManageProjects: next ? 1 : 0 } : p,
      ),
    }))
    try {
      await daemonCliPost(primaryScope(), 'agent-access/set', {
        workspace: project.path,
        toggle: 'projects_manage',
        value: next,
      })
      noteOptimisticProjectsMutationSuccess()
      save.saved()
      emitProjectsChanged()
    } catch (err) {
      useProjectsStore.setState((s) => ({
        projects: s.projects.map((p) =>
          p.id === project.id ? { ...p, agentsCanManageProjects: before } : p,
        ),
      }))
      console.error('[agent-access] projects_manage write failed', err)
      save.failed(err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      compact={compact}
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          size={compact ? 'sm' : 'md'}
          checked={enabled}
          onChange={toggle}
          aria-label={`Let this agent manage ${PRODUCT_NAME} projects`}
          disabled={busy || readOnly}
          data-settings-id="projects.agents-can-manage-projects"
          title={
            enabled
              ? `This workspace's agent may create and change ${PRODUCT_NAME} projects and their members`
              : 'This workspace\'s agent can read projects and post in its project chat, but not change them'
          }
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Let this agent manage {PRODUCT_NAME} projects
            <AskedChip row="projects.agents-can-manage-projects" />
          </div>
          <div className={permissionDescClass(compact)}>
            It can create, rename and delete {PRODUCT_NAME} projects and change their members. Off: it can still read them and post in its project chat.
          </div>
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}

// Agents run Gardens end to end (0181) — "Manage Gardens
// and data sources". DEFAULTS OFF. On: this workspace's agent approves data
// sources (its own proposals and others'), binds a secret it may already
// use, pauses, pins, enables triggers and edits Gardens and widgets with no
// confirm; every act is an Access Audit line. Off: it proposes and a person
// approves. Same single writer as the rows above: POST
// /cli/agent-access/set `{workspace, toggle: 'gardens_manage', value}`
// (Owner/Admin; an agent can never flip it). Optimistic store patch; no
// projects refetch here.
//
// prd-garden-access-v1 §2 (as proposed): with Garden access on (this
// computer's switch, and the window on this computer), the row keeps its
// data-source powers only and reads "Manage data sources"; who edits a
// Garden is its list in Settings → Gardens. Off: as 0.46.3.
/** "Can refresh its own pinned chat" (0263, 0.46.8): the owner or an admin
 *  (the route's floor; a Member's write is refused and rolls back here). */
export function AgentsRefreshChatToggle({
  project,
}: {
  project: ProjectWithWorkspaces
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const [error, setError] = useState<string | null>(null)
  const enabled = (project.agentsCanRefreshChat ?? 0) === 1

  const toggle = async (): Promise<void> => {
    if (busy) return
    const next = !enabled
    const before = project.agentsCanRefreshChat
    setBusy(true)
    setError(null)
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) => (p.id === project.id ? { ...p, agentsCanRefreshChat: next ? 1 : 0 } : p)),
    }))
    try {
      await daemonCliPost(primaryScope(), 'agent-access/set', {
        workspace: project.path,
        toggle: 'chat_refresh',
        value: next,
      })
      noteOptimisticProjectsMutationSuccess()
      save.saved()
      emitProjectsChanged()
    } catch (err) {
      useProjectsStore.setState((s) => ({
        projects: s.projects.map((p) => (p.id === project.id ? { ...p, agentsCanRefreshChat: before } : p)),
      }))
      setError(err instanceof Error ? err.message : String(err))
      console.error('[agent-access] chat_refresh write failed', err)
      save.reset()
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          checked={enabled}
          onChange={toggle}
          aria-label="Let this agent refresh its pinned chat"
          disabled={busy}
          data-settings-id="projects.agents-can-refresh-chat"
          title={enabled ? 'This agent starts a new pinned chat itself' : 'This agent asks before it starts a new pinned chat'}
        />
        </>
      }
    >
      <div className={SETTING_ROW_LABEL}>Let this agent refresh its pinned chat</div>
      <div className={SETTING_ROW_HINT}>
            It can start a fresh pinned chat when its chat goes stale. What it&apos;s doing then stops; the old chat stays in Chat history. Off: it asks you first.
          </div>
      {error && <p className="type-hint text-[var(--color-status-error-soft)] mt-1">{error}</p>}
    </SettingSwitchRow>
  )
}

export function AgentsManageGardensToggle({
  project,
}: {
  project: ProjectWithWorkspaces
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const enabled = (project.agentsCanManageGardens ?? 0) === 1
  const accessOn = useGardenAccessSwitchStore((s) => s.on) === true && !primaryScope().isRemote
  const label = accessOn ? 'Let this agent manage data sources' : 'Let this agent manage Gardens and data sources'

  const toggle = async (): Promise<void> => {
    if (busy) return
    const next = !enabled
    const before = project.agentsCanManageGardens
    setBusy(true)
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, agentsCanManageGardens: next ? 1 : 0 } : p,
      ),
    }))
    try {
      await daemonCliPost(primaryScope(), 'agent-access/set', {
        workspace: project.path,
        toggle: 'gardens_manage',
        value: next,
      })
      noteOptimisticProjectsMutationSuccess()
      save.saved()
      emitProjectsChanged()
    } catch (err) {
      useProjectsStore.setState((s) => ({
        projects: s.projects.map((p) =>
          p.id === project.id ? { ...p, agentsCanManageGardens: before } : p,
        ),
      }))
      console.error('[agent-access] gardens_manage write failed', err)
      save.failed(err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          checked={enabled}
          onChange={toggle}
          aria-label={label}
          disabled={busy}
          data-settings-id="projects.agents-can-manage-gardens"
          title={
            accessOn
              ? enabled
                ? 'This workspace\'s agent approves data sources itself (logged)'
                : 'This workspace\'s agent proposes data sources; you approve'
              : enabled
                ? 'This workspace\'s agent approves data sources and edits Gardens itself (logged)'
                : 'This workspace\'s agent proposes data sources and Garden changes; you approve'
          }
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            {label}
            <AskedChip row="projects.agents-can-manage-gardens" />
          </div>
          {accessOn ? (
            <div className={SETTING_ROW_HINT} data-garden-access-copy="">
              It can approve and pause data sources and turn on triggers without asking you. Every act is logged in Access Audit.
            </div>
          ) : (
            <div className={SETTING_ROW_HINT}>
              It can approve and pause data sources, turn on triggers and edit your Gardens without asking you. Every act is logged in Access Audit. Locked Gardens stay yours.
            </div>
          )}
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}

// Per-workspace agents-may-manage-hosted-mail. DEFAULTS OFF.
// No global master. Writes POST /cli/mail-manage `{project, enable: 0|1}`.
// Optimistic store patch; do not fetchProjects() on this path.
export function MailManageToggle({
  project,
  compact = false,
  readOnly = false,
}: {
  project: ProjectWithWorkspaces
  /** Drawer Agent tab: the label and switch only (no description box). */
  compact?: boolean
  /** Shown but not flippable: a room on another server, or a role below the route floor. */
  readOnly?: boolean
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const enabled = (project.mailManageEnabled ?? 0) === 1

  const toggle = async (): Promise<void> => {
    if (busy || readOnly) return
    const next = !enabled
    const before = project.mailManageEnabled
    setBusy(true)
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, mailManageEnabled: next ? 1 : 0 } : p,
      ),
    }))
    try {
      await daemonCliPost(primaryScope(), 'mail-manage', {
        project: project.path,
        enable: next ? 1 : 0,
      })
      noteOptimisticProjectsMutationSuccess()
      save.saved()
      emitProjectsChanged()
    } catch (err) {
      useProjectsStore.setState((s) => ({
        projects: s.projects.map((p) =>
          p.id === project.id ? { ...p, mailManageEnabled: before } : p,
        ),
      }))
      console.error('[mail-manage] write failed', err)
      save.failed(err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      compact={compact}
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          size={compact ? 'sm' : 'md'}
          checked={enabled}
          onChange={toggle}
          disabled={busy || readOnly}
          data-settings-id="projects.mail-manage-enabled"
          aria-label={
            enabled
              ? 'This agent may manage hosted mail on this server'
              : 'This agent cannot manage hosted mail'
          }
          title={
            enabled
              ? 'This agent may manage hosted mail on this server'
              : 'This agent cannot manage hosted mail'
          }
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Let this agent manage hosted mail
            <AskedChip row="projects.mail-manage-enabled" />
          </div>
          <div className={permissionDescClass(compact)}>
            It can turn hosted mail on or off for this server and set up domains and delivery. Uninstalling, removing a domain and account sign-in setup stay with you.
          </div>
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}

// Create-only passport for `k2 db create`. DEFAULTS OFF / fail-closed.
// No global master (unlike DNS/connections). Writes POST /cli/workspace/set
// `{ fields: { db_agent_access: "write"|"off" } }`. Optimistic store patch;
// do not fetchProjects() on this path.
export function DbAgentCreateToggle({
  project,
  compact = false,
  readOnly = false,
}: {
  project: ProjectWithWorkspaces
  /** Drawer Agent tab: the label and switch only (no description box). */
  compact?: boolean
  /** Shown but not flippable: a room on another server, or a role below the route floor. */
  readOnly?: boolean
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const enabled = (project.dbAgentAccess ?? 'off') === 'write'

  const toggle = async (): Promise<void> => {
    if (busy || readOnly) return
    const next = !enabled
    const before = project.dbAgentAccess
    setBusy(true)
    useProjectsStore.setState((s) => ({
      projects: s.projects.map((p) =>
        p.id === project.id ? { ...p, dbAgentAccess: next ? 'write' : 'off' } : p,
      ),
    }))
    try {
      await setSqlDbAgentAccess(project.path, next)
      noteOptimisticProjectsMutationSuccess()
      save.saved()
      emitProjectsChanged()
    } catch (err) {
      useProjectsStore.setState((s) => ({
        projects: s.projects.map((p) =>
          p.id === project.id ? { ...p, dbAgentAccess: before } : p,
        ),
      }))
      console.error('[db-agent-create] write failed', err)
      save.failed(err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      compact={compact}
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          size={compact ? 'sm' : 'md'}
          checked={enabled}
          onChange={toggle}
          disabled={busy || readOnly}
          data-settings-id="projects.db-agent-create"
          aria-label={
            enabled
              ? `This agent may run ${CLI_NAME} db create`
              : `This agent cannot run ${CLI_NAME} db create`
          }
          title={
            enabled
              ? `This agent may run ${CLI_NAME} db create`
              : `This agent cannot run ${CLI_NAME} db create`
          }
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Let this agent create databases
            <AskedChip row="projects.db-agent-create" />
          </div>
          <div className={permissionDescClass(compact)}>
            It can make new databases. It can always use the ones this workspace owns or was granted.
          </div>
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}

// ── C1 Per-workspace agents-may-create-connections opt-in ──────────
// Lets agents add/remove workspace connections for THIS workspace.
// DEFAULTS OFF / fail-closed. Owner always may manage connections.
// The daemon ENFORCES this server-side via
// `agents_can_create_connections_for_path` (app master OR per-workspace).
// Reads from the projects store (`agentsCanCreateConnections`); writes
// via /cli/agents-create-connections.
export function AgentsCreateConnectionsToggle({
  project,
  compact = false,
  readOnly = false,
  fetchProjects,
}: {
  project: ProjectWithWorkspaces
  /** Drawer Agent tab: the label and switch only (no description box). */
  compact?: boolean
  /** Shown but not flippable: a room on another server, or a role below the route floor. */
  readOnly?: boolean
  fetchProjects: () => Promise<void>
}): React.JSX.Element {
  const [busy, setBusy] = useState(false)
  const save = useSaveStatus()
  const enabled = (project.agentsCanCreateConnections ?? 0) === 1
  const globalAllow = useSettingsStore((s) => s.agentsCanCreateConnections)

  const toggle = async (): Promise<void> => {
    if (busy || readOnly) return
    const next = !enabled
    setBusy(true)
    try {
      await daemonCliPostQuery(primaryScope(), 'agents-create-connections', {
        project: project.path,
        enable: next ? '1' : '0',
      })
      await fetchProjects()
      save.saved()
    } catch (err) {
      console.error('[agents-create-connections] write failed', err)
      save.failed(err)
    } finally {
      setBusy(false)
    }
  }

  return (
    <SettingSwitchRow
      compact={compact}
      control={
        <>
          <SaveNote state={save.state} />
        <Toggle
          size={compact ? 'sm' : 'md'}
          checked={enabled}
          onChange={toggle}
          disabled={busy || readOnly}
          data-settings-id="projects.agents-can-create-connections"
          aria-label={
            enabled
              ? 'Agents may add/remove connections for this workspace'
              : 'Agents cannot add/remove connections for this workspace'
          }
          title={
            enabled
              ? 'Agents may add/remove connections for this workspace'
              : 'Agents cannot add/remove connections for this workspace'
          }
        />
        </>
      }
    >
          <div className={SETTING_ROW_LABEL}>
            Let this agent add connections
            <AskedChip row="projects.agents-can-create-connections" />
          </div>
          <div className={permissionDescClass(compact)}>
            It can add and remove this workspace&rsquo;s connections to other workspaces. Leave it off unless the agent needs it.
          </div>
          {!enabled && globalAllow && !readOnly && (
            <div className="type-hint text-[var(--color-status-warn-text)] mt-1 leading-relaxed">
              Currently allowed anyway: &ldquo;Agents can add connections&rdquo; (Settings →
              Tunnel → Policies) is on for every workspace.
            </div>
          )}
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}

// ── K2 Agents Panel ───────────────────────────────────────────────

interface K2AgentInfo {
  name: string
  role: string
  inboxCount: number
  activeCount: number
  doneCount: number
  isCoordinator: boolean // legacy field name from backend; true = manager agent
}

function AgentKebabMenu({ onSettings, onDelete }: { onSettings: () => void; onDelete?: () => void }): React.JSX.Element {
  const tip = useTip()
  const [open, setOpen] = useState(false)
  const menuRef = useRef<HTMLDivElement>(null)

  useEffect(() => {
    if (!open) return
    const handleClick = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        setOpen(false)
      }
    }
    document.addEventListener('mousedown', handleClick)
    return () => document.removeEventListener('mousedown', handleClick)
  }, [open])

  return (
    <div className="relative" ref={menuRef}>
      <button
        onClick={() => setOpen(!open)}
        className="px-1 py-0.5 text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] transition-colors no-drag cursor-pointer"
        aria-label="More options"
        title={tip('More options')}
      >
        <svg width="12" height="12" viewBox="0 0 16 16" fill="currentColor">
          <circle cx="8" cy="3" r="1.5" />
          <circle cx="8" cy="8" r="1.5" />
          <circle cx="8" cy="13" r="1.5" />
        </svg>
      </button>
      {open && (
        <div {...floatMaterial('menu')} {...MENU_LIST} className="absolute right-0 top-full mt-1 z-50 bg-[var(--color-bg)] border border-[var(--color-border)] shadow-lg min-w-[140px]">
          <button
            onClick={() => { setOpen(false); onSettings() }} {...MENU_ROW}
            className="w-full text-left px-3 py-1.5 type-control text-[var(--color-text-secondary)] hover:bg-[var(--color-bg-hover)] hover:text-[var(--color-text-primary)] transition-colors no-drag cursor-pointer"
          >
            Settings
          </button>
          {onDelete && (
            <button
              onClick={() => { setOpen(false); onDelete() }} {...MENU_ROW}
              className="w-full text-left px-3 py-1.5 type-control text-[var(--color-status-error-soft)] hover:bg-[color-mix(in_srgb,var(--color-status-error)_10%,transparent)] hover:text-[var(--color-status-error-bright)] transition-colors no-drag cursor-pointer"
            >
              Delete agent
            </button>
          )}
        </div>
      )}
    </div>
  )
}

// ── Default Agent Selector (per-workspace dropdown, migration 0063) ──────
//
// Agent de-generalization Slice 1: the per-workspace default-agent
// override (`projects.default_agent`). Value semantics: an agent_presets
// preset id (UUID); a stored LEGACY command token like "claude" is
// tolerated read-side by matching the preset command's first token
// (Slice 0's tolerant matching). ''/null = inherit the global
// Settings → Editors & Agents default at resolve time.
//
// Local component with optimistic store update. POST `projects/update`
// (empty string clears the column back to NULL).

function DefaultAgentSelector({ projectId, currentDefaultAgent }: { projectId: string; currentDefaultAgent?: string | null }): React.JSX.Element {
  const presets = usePresetsStore((s) => s.presets)
  const globalDefaultAgent = useSettingsStore((s) => s.defaultAgent)
  const [selected, setSelected] = useState(currentDefaultAgent || '')

  useEffect(() => {
    setSelected(currentDefaultAgent || '')
  }, [currentDefaultAgent])

  // Tolerant resolve: preset id first (canonical), then legacy command
  // token (what the global setting historically stored).
  const resolvePreset = (val: string) =>
    presets.find((p) => p.id === val) ?? presets.find((p) => p.command.split(/\s+/)[0] === val)

  const globalPreset = resolvePreset(globalDefaultAgent)
  const enabledPresets = presets.filter((p) => p.enabled !== 0)
  // A stored legacy token normalizes to its preset id so the dropdown
  // highlights the matching row; a value that matches NO preset falls
  // through to SettingDropdown's placeholder (shown muted) instead of
  // silently reading as "Inherit" or as the first option.
  const selectedPreset = selected ? resolvePreset(selected) : undefined
  const value = selected ? (selectedPreset?.id ?? selected) : ''

  // 0.46.6: the default agent only changes NEW chats. After a change, offer
  // to move the pinned chat too (one tap; the daemon does the move).
  const [offerMove, setOfferMove] = useState<string | null>(null)
  const [moveNote, setMoveNote] = useState('')
  const [moving, setMoving] = useState(false)
  const save = useSaveStatus()

  const handleChange = async (presetId: string): Promise<void> => {
    const before = selected
    setSelected(presetId)
    setMoveNote('')
    try {
      await daemonCliPost(primaryScope(), 'projects/update', { id: projectId, defaultAgent: presetId || '' })
      emitProjectsChanged()
      const store = useProjectsStore.getState()
      const updated = store.projects.map((p) =>
        p.id === projectId ? { ...p, defaultAgent: presetId || null } : p
      )
      useProjectsStore.setState({ projects: updated })
      const chosen = presetId ? resolvePreset(presetId) : globalPreset
      setOfferMove(harnessOfCommand(chosen?.command))
      save.saved()
    } catch (err) {
      console.error('[default-agent-selector] Update failed:', err)
      setSelected(before)
      save.failed(err)
    }
  }

  const handleMove = async (harness: string): Promise<void> => {
    setMoving(true)
    try {
      const r = await movePinnedChat(primaryScope(), projectId, harness)
      setMoveNote(movePinnedChatMessage(r))
      setOfferMove(null)
    } catch (err) {
      setMoveNote(`The pinned chat was not moved: ${err instanceof Error ? err.message : String(err)}`)
    } finally {
      setMoving(false)
    }
  }

  return (
    <SettingRow
      label={<span className="inline-flex items-center gap-2">Default agent<SaveNote state={save.state} /></span>}
      hint={`New chats in this workspace start with this agent${metaChordLabel('Shift+Meta+T') ? `, and so does ${metaChordLabel('Shift+Meta+T')}` : ''}. Edit with AI follows Providers / Models instead.`}
      field
      below={
        offerMove || moveNote || typeof save.state === 'object' ? (
          <div className="space-y-2">
            <SaveError state={save.state} />
            {offerMove && (
              <div className="flex items-center justify-between gap-4" data-testid="default-agent-move-pinned">
                <span className="type-hint text-[var(--color-text-secondary)] leading-relaxed">
                  Move the pinned chat to {harnessLabel(offerMove)} too? New chats use it now. The pinned chat, which gets heartbeats and messages, stays on its current agent until you move it.
                </span>
                <div className="flex gap-2 flex-shrink-0">
                  <Button variant="accent" disabled={moving} onClick={() => { void handleMove(offerMove) }}>
                    {moving ? 'Moving…' : 'Move'}
                  </Button>
                  <Button variant="quiet" disabled={moving} onClick={() => setOfferMove(null)}>
                    Not now
                  </Button>
                </div>
              </div>
            )}
            {moveNote && (
              <p className="type-hint text-[var(--color-text-secondary)]" data-testid="default-agent-move-note">{moveNote}</p>
            )}
          </div>
        ) : undefined
      }
    >
      <SettingDropdown
        fullWidth
        value={value}
        ariaLabel="Default agent"
        options={[
          { value: '', label: `Server default (${globalPreset?.label ?? globalDefaultAgent})` },
          ...enabledPresets.map((p) => ({ value: p.id, label: p.label })),
        ]}
        onChange={handleChange}
        placeholder={selected || undefined}
      />
    </SettingRow>
  )
}

/** Dropdown value that opens the custom ID field; never stored. */
const CUSTOM_MODEL = '__custom__'

function DefaultModelControls({
  project,
}: {
  project: ProjectWithWorkspaces
}): React.JSX.Element {
  const presets = usePresetsStore((s) => s.presets)
  const globalDefaultAgent = useSettingsStore((s) => s.defaultAgent)
  const [model, setModel] = useState(project.defaultModel ?? '')
  const [force, setForce] = useState((project.forceModelOnResume ?? 0) !== 0)
  const [custom, setCustom] = useState('')

  useEffect(() => {
    setModel(project.defaultModel ?? '')
  }, [project.defaultModel])
  useEffect(() => {
    setForce((project.forceModelOnResume ?? 0) !== 0)
  }, [project.forceModelOnResume])

  const resolvePreset = (val: string) =>
    presets.find((p) => p.id === val) ?? presets.find((p) => p.command.split(/\s+/)[0] === val)

  const selectedAgent = project.defaultAgent || globalDefaultAgent
  const agentPreset = selectedAgent ? resolvePreset(selectedAgent) : undefined
  const suggestions = modelSuggestionsForAgent(agentPreset?.command ?? selectedAgent ?? '')

  const save = useSaveStatus()
  const persist = async (nextModel: string, nextForce: boolean): Promise<void> => {
    const stored = nextModel.trim()
    const forceVal = stored && nextForce ? 1 : 0
    try {
      await daemonCliPost(primaryScope(), 'projects/update', {
        id: project.id,
        defaultModel: stored,
        forceModelOnResume: forceVal,
      })
      emitProjectsChanged()
      const store = useProjectsStore.getState()
      const updated = store.projects.map((p) =>
        p.id === project.id
          ? { ...p, defaultModel: stored || null, forceModelOnResume: forceVal }
          : p,
      )
      useProjectsStore.setState({ projects: updated })
      save.saved()
    } catch (err) {
      console.error('[default-model] Update failed:', err)
      setModel(project.defaultModel ?? '')
      setForce((project.forceModelOnResume ?? 0) !== 0)
      save.failed(err)
    }
  }

  const suggested = suggestions.includes(model)
  const [customOpen, setCustomOpen] = useState(false)
  const showCustomField = customOpen || (model.trim() !== '' && !suggested)

  const choose = (value: string): void => {
    if (value === CUSTOM_MODEL) {
      setCustomOpen(true)
      setCustom(suggested ? '' : model)
      return
    }
    setCustomOpen(false)
    setCustom('')
    setModel(value)
    if (!value) setForce(false)
    void persist(value, value ? force : false)
  }

  const handleCustomSubmit = (): void => {
    const next = custom.trim()
    if (!next) return
    setModel(next)
    setCustom('')
    setCustomOpen(false)
    void persist(next, force)
  }

  const handleForce = (next: boolean): void => {
    if (!model.trim()) return
    setForce(next)
    void persist(model, next)
  }

  const empty = !model.trim()
  const options = [
    { value: '', label: "Agent's default" },
    ...suggestions.map((id) => ({ value: id, label: id })),
    ...(!empty && !suggested ? [{ value: model, label: model }] : []),
    { value: CUSTOM_MODEL, label: 'Custom ID…' },
  ]

  return (
    <>
      <SettingRow
        label={<span className="inline-flex items-center gap-2">Default model<SaveNote state={save.state} /></span>}
        settingId="projects.default-model"
        hint="The model new chats in this workspace start with. A running chat keeps its model, and an API call that names a model uses that one."
        field
        below={
          showCustomField || typeof save.state === 'object' ? (
            <div className="space-y-2">
            <SaveError state={save.state} />
            {showCustomField && (
            <div className="flex items-center justify-end gap-2">
              <span className="type-hint text-[var(--color-text-secondary)]">Custom model ID</span>
              <Input
                value={customOpen ? custom : custom || model}
                onChange={(e) => {
                  setCustom(e.target.value)
                  if (!suggestions.includes(e.target.value)) setModel(e.target.value)
                }}
                onBlur={() => {
                  if (custom.trim() && custom.trim() !== (project.defaultModel ?? '')) {
                    handleCustomSubmit()
                  }
                }}
                onKeyDown={(e) => {
                  if (e.key === 'Enter') handleCustomSubmit()
                }}
                placeholder="Custom ID"
                aria-label="Custom model ID"
                className={`${SETTING_FIELD_WIDTH} type-control`}
              />
            </div>
            )}
            </div>
          ) : undefined
        }
      >
        <SettingDropdown
          fullWidth
          value={customOpen ? CUSTOM_MODEL : model}
          ariaLabel="Default model"
          options={options}
          onChange={choose}
        />
      </SettingRow>
      <SettingRow
        label="Use it when a chat resumes too"
        hint={empty ? 'Pick a default model first.' : 'A chat you resume switches to the default model.'}
        settingId="projects.force-model-on-resume"
      >
        <Toggle
          checked={force && !empty}
          disabled={empty}
          aria-label="Use the default model when a chat resumes"
          onChange={handleForce}
        />
      </SettingRow>
    </>
  )
}

// ── Workspace Wake-up Editor — REMOVED in 0.32.6 ──────
// `.k2so/WAKEUP.md` retired; manager wake content now lives in the
// per-row `triage` heartbeat's WAKEUP.md (see Heartbeats panel).

// ── Workspace Knowledge editor (PROJECT.md — the source) ─────────────
// PROJECT.md is the single source for workspace knowledge. K2's
// regen pipeline compiles it (plus each agent's AGENT.md) into the
// per-agent SKILL.md files, then symlinks/marker-injects those into
// every CLI harness file (Claude/OpenCode/Pi/Codex/Gemini/Cursor/etc.).
// Editing PROJECT.md is the right surface; editing the compiled
// SKILL.md (the prior shape of this editor) led to silent overwrites
// because the regen pipeline owns the output.

/** AI File Editor for an arbitrary context-stack markdown path. */
function ContextLayerFileEditor({
  filePath,
  label,
  projectPath,
  projectName,
  onClose,
}: {
  filePath: string
  label: string
  projectPath: string
  projectName: string
  onClose: () => void
}): React.JSX.Element {
  const [content, setContent] = useState('')
  const [previewMode, setPreviewMode] = useState<'preview' | 'edit'>('preview')
  const [previewScale, setPreviewScale] = useState(100)
  const cssScale = Math.round(previewScale * 0.7)
  const agentCommand = useResolvedAgentCommand(undefined, { projectPath, scope: 'global' })
  const watchDir = filePath.includes('/')
    ? filePath.slice(0, filePath.lastIndexOf('/'))
    : projectPath

  useEffect(() => {
    daemonCliGet<{ content: string }>(primaryScope(), 'fs/read-file', { path: filePath })
      .then((r) => setContent(r.content))
      .catch(() => setContent(''))
  }, [filePath])

  const handleClose = useCallback(async () => {
    try {
      await daemonCliPost(primaryScope(), 'agents/regenerate-workspace-skill', { project_path: projectPath })
    } catch (err) {
      console.warn('[context-layer] regen on close failed:', err)
    }
    onClose()
  }, [projectPath, onClose])

  const systemPrompt = useMemo(() => [
    `You're helping the user edit a context-stack file for workspace "${projectName}".`,
    ``,
    `File label: ${label}`,
    `Path: ${filePath}`,
    ``,
    `This file is included in the always-on AGENTS.md stack when enabled.`,
    `Keep it high-signal. Prefer links/pointers over dumping whole docs.`,
    ``,
    `Current contents:`,
    content,
  ].join('\n'), [projectName, label, filePath, content])

  const terminalArgs = useMemo(() => {
    if (!agentCommand) return undefined
    return buildEditorAgentArgs({
      command: agentCommand.command,
      baseArgs: agentCommand.args,
      systemBrief: systemPrompt,
      userMessage: `Read ${filePath}. Help the user refine this context-stack file (${label}).`,
    })
  }, [agentCommand, systemPrompt, filePath, label])

  return (
    <AIFileEditor
      filePath={filePath}
      watchDir={watchDir}
      cwd={projectPath}
      command={agentCommand?.command}
      args={terminalArgs}
      title={`${label}`}
      instructions={`Editing ${filePath} — part of the always-on AGENTS.md context stack. Regen runs when you close this editor.`}
      warningText="This file is included in always-on context when its stack layer is enabled."
      onFileChange={setContent}
      onClose={() => void handleClose()}
      preview={
        <div className="h-full flex flex-col">
          <div className="flex items-center justify-between px-4 py-2 border-b border-[var(--color-border)] flex-shrink-0">
            <div className="type-hint text-[var(--color-text-muted)] truncate">
              <span className="font-medium text-[var(--color-text-primary)]">{label}</span>
              <span className="mx-2">&middot;</span>
              <span className="font-mono type-hint">{filePath}</span>
            </div>
            <div className="flex items-center gap-2 flex-shrink-0">
              {previewMode === 'preview' && (
                <div className="flex items-center gap-0.5">
                  <button
                    onClick={() => setPreviewScale((s) => Math.max(50, s - 10))}
                    className="w-5 h-5 flex items-center justify-center type-control text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] bg-[var(--color-bg-elevated)] border border-[var(--color-border)] no-drag cursor-pointer"
                  >
                    −
                  </button>
                  <span className="type-hint tabular-nums text-[var(--color-text-muted)] w-7 text-center">{previewScale}%</span>
                  <button
                    onClick={() => setPreviewScale((s) => Math.min(200, s + 10))}
                    className="w-5 h-5 flex items-center justify-center type-control text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] bg-[var(--color-bg-elevated)] border border-[var(--color-border)] no-drag cursor-pointer"
                  >
                    +
                  </button>
                </div>
              )}
              <div className="flex border border-[var(--color-border)]">
                <button
                  onClick={() => setPreviewMode('preview')}
                  className={`px-2 py-0.5 type-control no-drag cursor-pointer ${
                    previewMode === 'preview'
                      ? 'bg-[var(--color-accent-fill)] text-[var(--color-on-accent)]'
                      : 'text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)]'
                  }`}
                >
                  Preview
                </button>
                <button
                  onClick={() => setPreviewMode('edit')}
                  className={`px-2 py-0.5 type-control no-drag cursor-pointer ${
                    previewMode === 'edit'
                      ? 'bg-[var(--color-accent-fill)] text-[var(--color-on-accent)]'
                      : 'text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)]'
                  }`}
                >
                  Source
                </button>
              </div>
            </div>
          </div>
          <div className="flex-1 overflow-auto p-4">
            {previewMode === 'preview' ? (
              <div style={{ zoom: cssScale / 100 }} className="prose prose-invert prose-sm max-w-none">
                <Markdown remarkPlugins={[remarkGfm]}>{content || '*Empty file.*'}</Markdown>
              </div>
            ) : (
              <CodeEditor
                code={content}
                filePath={filePath}
                onSave={async (c) => {
                  try {
                    await daemonCliPost(primaryScope(), 'fs/write-file', { path: filePath, content: c })
                  } catch {
                    /* write failed — leave buffer for retry */
                  }
                }}
                onChange={(c) => setContent(c)}
              />
            )}
          </div>
        </div>
      }
    />
  )
}

function ClaudeMdEditor({ projectPath, projectName, onClose }: { projectPath: string; projectName: string; onClose: () => void }): React.JSX.Element {
  const [content, setContent] = useState('')
  const [previewMode, setPreviewMode] = useState<'preview' | 'edit'>('preview')
  const [previewScale, setPreviewScale] = useState(100)
  const cssScale = Math.round(previewScale * 0.7)

  const filePath = `${projectPath}/.k2/PROJECT.md`
  const watchDir = `${projectPath}/.k2`

  // Default agent resolved through the one seam (id-first, legacy-token
  // tolerant, first-enabled fallback), scoped to this project.
  const agentCommand = useResolvedAgentCommand(undefined, { projectPath, scope: 'global' })

  useEffect(() => {
    daemonCliGet<{ content: string }>(primaryScope(), 'fs/read-file', { path: filePath })
      .then((r) => setContent(r.content))
      .catch(() => setContent(''))
  }, [filePath])

  const handleFileChange = useCallback((c: string) => setContent(c), [])

  // Trigger workspace SKILL.md regen on close so PROJECT.md edits
  // propagate to every harness file before the user closes the editor.
  const handleClose = useCallback(async () => {
    try {
      await daemonCliPost(primaryScope(), 'agents/regenerate-workspace-skill', { project_path: projectPath })
    } catch (err) {
      console.warn('[workspace-knowledge] regen on close failed:', err)
    }
    onClose()
  }, [projectPath, onClose])

  const systemPrompt = useMemo(() => [
    `You're helping the user edit the workspace knowledge for "${projectName}".`,
    ``,
    `File: .k2/PROJECT.md (source)`,
    `Path: ${filePath}`,
    ``,
    `This is the SOURCE. ${PRODUCT_NAME} compiles it (plus the agent's ROLE.md) into the`,
    `canonical .k2/skills/<name>/SKILL.md on save. Mirroring this content out`,
    `into the CLI harness files (CLAUDE.md, GEMINI.md, .cursor/rules, AGENTS.md,`,
    `etc.) is OPT-IN per workspace — it only happens if harness fan-out is`,
    `enabled or the user runs the ${PRODUCT_NAME} Canonical Agent. Edit here once regardless.`,
    ``,
    `Good content for this file:`,
    `• Project overview — what this codebase does`,
    `• Tech stack — languages, frameworks, key dependencies`,
    `• Key directories — important paths and what lives in them`,
    `• Conventions — code style, commit format, branch naming, PR process`,
    `• Build & test — how to build, run tests, deploy`,
    `• Important notes — gotchas, known issues, things to watch out for`,
    ``,
    `Do NOT include agent-specific role/persona content — that lives in the`,
    `agent's ROLE.md (.k2/agent/ROLE.md); edit it from Settings → Workspaces`,
    `→ Context → Agent layer → Edit.`,
    ``,
    `Current contents:`,
    content,
  ].join('\n'), [projectName, filePath, content])

  const terminalCommand = agentCommand?.command
  const terminalArgs = useMemo(() => {
    if (!agentCommand) return undefined
    return buildEditorAgentArgs({
      command: agentCommand.command,
      baseArgs: agentCommand.args,
      systemBrief: systemPrompt,
      userMessage: `Read ${filePath}. Help the user define their workspace knowledge for "${projectName}". Start by asking about their tech stack and project structure.`,
    })
  }, [agentCommand, systemPrompt, projectName, filePath])

  return (
    <AIFileEditor
      filePath={filePath}
      watchDir={watchDir}
      cwd={projectPath}
      command={terminalCommand}
      args={terminalArgs}
      title={`Workspace Knowledge: ${projectName}`}
      instructions={`Editing .k2/PROJECT.md — the source for workspace knowledge. ${PRODUCT_NAME} compiles this into the canonical SKILL.md. When harness fan-out is enabled (opt-in), it also mirrors out to CLAUDE.md, AGENTS.md, GEMINI.md, .cursor/rules, .goosehints, etc. Regen runs automatically when you close this editor.`}
      warningText="This is the source file for the workspace's shared knowledge. When harness fan-out is enabled, edits mirror into every chosen CLI LLM harness on save."
      onFileChange={handleFileChange}
      onClose={handleClose}
      preview={
        <div className="h-full flex flex-col">
          <div className="flex items-center justify-between px-4 py-2 border-b border-[var(--color-border)] flex-shrink-0">
            <div className="type-hint text-[var(--color-text-muted)]">
              <span className="font-medium text-[var(--color-text-primary)]">PROJECT.md</span>
              <span className="mx-2">&middot;</span>
              <span>Source — compiled into every agent's SKILL.md</span>
            </div>
            <div className="flex items-center gap-2 flex-shrink-0">
              {previewMode === 'preview' && (
                <div className="flex items-center gap-0.5">
                  <button
                    onClick={() => setPreviewScale((s) => Math.max(50, s - 10))}
                    className="w-5 h-5 flex items-center justify-center type-control text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] bg-[var(--color-bg-elevated)] border border-[var(--color-border)] no-drag cursor-pointer"
                  >
                    −
                  </button>
                  <span className="type-hint tabular-nums text-[var(--color-text-muted)] w-7 text-center">{previewScale}%</span>
                  <button
                    onClick={() => setPreviewScale((s) => Math.min(200, s + 10))}
                    className="w-5 h-5 flex items-center justify-center type-control text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] bg-[var(--color-bg-elevated)] border border-[var(--color-border)] no-drag cursor-pointer"
                  >
                    +
                  </button>
                </div>
              )}
              <div className="flex gap-0.5">
                {(['preview', 'edit'] as const).map((mode) => (
                  <button
                    key={mode}
                    onClick={() => setPreviewMode(mode)}
                    className={`px-2 py-1 type-control transition-colors no-drag cursor-pointer ${
                      previewMode === mode
                        ? 'bg-[var(--color-accent-fill)] text-[var(--color-on-accent)]'
                        : 'bg-[var(--color-bg-elevated)] text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] border border-[var(--color-border)]'
                    }`}
                  >
                    {mode === 'preview' ? 'Preview' : 'Edit'}
                  </button>
                ))}
              </div>
            </div>
          </div>
          {previewMode === 'preview' ? (
            <div className="flex-1 overflow-auto p-4">
              <div className="markdown-content" style={{ fontSize: `${cssScale}%` }}>
                <Markdown remarkPlugins={[remarkGfm]}>
                  {content || '*No SKILL.md yet. Use the AI assistant to set up your workspace knowledge, or click Edit to write it manually.*'}
                </Markdown>
              </div>
            </div>
          ) : (
            <div className="flex-1 overflow-hidden">
              <CodeEditor
                code={content}
                filePath={filePath}
                onSave={async (c) => {
                  try { await daemonCliPost(primaryScope(), 'fs/write-file', { path: filePath, content: c }) } catch {}
                }}
                onChange={(c) => setContent(c)}
              />
            </div>
          )}
        </div>
      }
    />
  )
}

// ── Custom Agent Persona Button ──────────────────────────────────────

function CustomAgentPersonaButton({ projectPath, projectName, onOpenEditor }: { projectPath: string; projectName: string; onOpenEditor: (agentName: string) => void }): React.JSX.Element {
  const derived = projectName.toLowerCase().replace(/\s+/g, '-').replace(/[^a-z0-9-]/g, '')
  const [ready, setReady] = useState(false)
  // Technical agent name from AGENT.md `name:` (the directory-side
  // identifier). Post-0.37.0 unification, every workspace's primary
  // agent lives at `.k2so/agent/AGENT.md`; we just need its `name:`
  // for the Manage Persona open-editor call. Friendly label editing
  // goes through AgentDisplayNameField (`display_name:` frontmatter).
  const [techName, setTechName] = useState<string>(derived)

  useEffect(() => {
    let cancelled = false
    invoke<(K2AgentInfo & { agentType?: string })[]>('k2_agents_list', { projectPath })
      .then((agents) => {
        if (cancelled) return
        // Post-0.37.0 there's at most one agent per workspace. Pick
        // whichever one comes back; if the workspace mode is custom
        // we expect exactly one with `type: custom` (or whatever
        // AGENT.md was scaffolded with), but the picker is mode-blind
        // because the technical name is what we need either way.
        const primary = agents[0]
        setTechName(primary?.name ?? derived)
        setReady(true)
      })
      .catch((e) => {
        if (cancelled) return
        console.error('[custom-agent] list failed:', e)
        setReady(true)
      })
    return () => { cancelled = true }
  }, [projectPath, derived])

  // Refresh the technical name on cross-window sync (e.g. someone
  // edited AGENT.md `name:` via the persona editor in another tab).
  useEffect(() => {
    let unlisten: (() => void) | null = null
    let cancelled = false
    listen('sync:projects', () => {
      invoke<(K2AgentInfo & { agentType?: string })[]>('k2_agents_list', { projectPath })
        .then((agents) => { if (agents[0]?.name) setTechName(agents[0].name) })
        .catch(() => {})
    }).then((u) => { if (cancelled) u(); else unlisten = u })
    return () => { cancelled = true; unlisten?.() }
  }, [projectPath])

  const handleOpenPersona = async (): Promise<void> => {
    if (!ready) return
    // First-time setup: scaffold a custom agent with the
    // workspace-derived technical name. Idempotent — if AGENT.md
    // already exists, k2so_agents_create returns the existing agent's
    // info without overwriting (post-0.37.0 unification behavior).
    try {
      await daemonCliPostQuery(primaryScope(), 'agents/create', {
        project: projectPath,
        name: techName,
        role: 'Custom agent — customize via the persona editor',
        agent_type: 'custom',
      })
    } catch (e) {
      console.warn('[custom-agent] create returned error (may be benign if already exists):', e)
    }
    onOpenEditor(techName)
  }

  return (
    <AgentDisplayNameField
      scope={primaryScope()}
      projectPath={projectPath}
      helpText="The friendly label used in the inbox tab, chat tab, and persona prompts. Edit anytime — does not affect the agent's technical name or live session."
      trailing={
        <button
          onClick={handleOpenPersona}
          disabled={!ready}
          className="px-3 py-1.5 type-control text-[var(--color-accent)] bg-[var(--color-accent)]/10 hover:bg-[var(--color-accent)]/20 border border-[var(--color-accent)]/30 transition-colors no-drag cursor-pointer disabled:opacity-50 flex-shrink-0 self-end whitespace-nowrap"
        >
          Manage Persona
        </button>
      }
    />
  )
}

function K2AgentPersonaButton({ projectPath, projectName, onOpenEditor }: { projectPath: string; projectName: string; onOpenEditor: (agentName: string) => void }): React.JSX.Element {
  const [ready, setReady] = useState(false)
  const [agentName, setAgentName] = useState('k2so-agent')

  // Ensure the K2 agent exists for this workspace
  useEffect(() => {
    const ensure = async () => {
      try {
        const agents = asArray<K2AgentInfo & { agentType?: string }>(await invoke('k2_agents_list', { projectPath }))
        // Stage A dual-read: `k2` and legacy `k2so` are the same builtin type.
        const existing = agents.find((a: any) => isBuiltinAgentType(a.agentType))
        if (existing) {
          setAgentName(existing.name)
        } else {
          await daemonCliPostQuery(primaryScope(), 'agents/create', {
            project: projectPath,
            name: 'k2so-agent',
            role: `${PRODUCT_NAME} planner — builds PRDs, milestones, and technical plans`,
            agent_type: 'k2so',
          })
        }
        setReady(true)
      } catch (e) {
        console.error('[k2-agent] Init failed:', e)
        setReady(true)
      }
    }
    ensure()
  }, [projectPath, projectName])

  return (
    <AgentDisplayNameField
      scope={primaryScope()}
      projectPath={projectPath}
      helpText="The friendly label used in the inbox tab. Edit anytime — does not affect routing or the live session."
      trailing={
        <button
          onClick={() => onOpenEditor(agentName)}
          disabled={!ready}
          className="px-3 py-1.5 type-control text-[var(--color-accent)] bg-[var(--color-accent)]/10 hover:bg-[var(--color-accent)]/20 border border-[var(--color-accent)]/30 transition-colors no-drag cursor-pointer disabled:opacity-50 flex-shrink-0 self-end whitespace-nowrap"
        >
          Manage Persona
        </button>
      }
    />
  )
}

// ── Connected Workspaces Panel ──────────────────────────────────────

interface WorkspaceRelation {
  id: string
  sourceProjectId: string
  targetProjectId: string
  relationType: string
  createdAt: string
}

export function ConnectedWorkspacesPanel({ projectId }: { projectId: string }): React.JSX.Element {
  const [relations, setRelations] = useState<WorkspaceRelation[]>([])
  const [incoming, setIncoming] = useState<WorkspaceRelation[]>([])
  const [loading, setLoading] = useState(true)
  // 0.46.1: one Add connection picker (This server + paired servers).
  const [showAdd, setShowAdd] = useState(false)
  const addButtonRef = useRef<HTMLButtonElement>(null)
  const [remoteConns, setRemoteConns] = useState<RemoteConnectionEntry[]>([])
  const [remoteError, setRemoteError] = useState<string | null>(null)
  const [localError, setLocalError] = useState<string | null>(null)
  // 0159: a gone connection's Re-add is owner/admin only (the daemon checks too).
  const [viewerRole, setViewerRole] = useState<string | null>(null)
  const [reAdding, setReAdding] = useState<string | null>(null)
  const projects = useProjectsStore((s) => s.projects)

  useEffect(() => {
    let cancelled = false
    void fetchViewerRole().then((role) => {
      if (!cancelled) setViewerRole(role)
    })
    return () => {
      cancelled = true
    }
  }, [])

  const sourcePath = useMemo(
    () => projects.find((p) => p.id === projectId)?.path ?? '',
    [projects, projectId],
  )

  const fetchRelations = useCallback(async () => {
    try {
      const [outgoing, inc, remote] = await Promise.all([
        daemonCliGet<WorkspaceRelation[]>(primaryScope(), 'relations/list', { project_id: projectId }),
        daemonCliGet<WorkspaceRelation[]>(primaryScope(), 'relations/list-incoming', { project_id: projectId }),
        listRemoteConnections(sourcePath),
      ])
      setRelations(outgoing)
      setIncoming(inc)
      setRemoteConns(remote)
    } catch {
      setRelations([])
      setIncoming([])
      setRemoteConns([])
    } finally {
      setLoading(false)
    }
  }, [projectId, sourcePath])

  useEffect(() => {
    fetchRelations()
  }, [fetchRelations])

  const connectedIds = useMemo(() => new Set(relations.map((r) => r.targetProjectId)), [relations])

  // Agents already linked as federated connections (by agent::host)
  const linkedRemoteAddrs = useMemo(
    () => new Set(remoteConns.map((r) => r.address.toLowerCase())),
    [remoteConns],
  )

  // The picker stays open after an add (like Home's); it shows errors in
  // its own footer, so these throw instead of setting the panel errors.
  const handleAddLocal = useCallback(
    async (targetProjectId: string, note?: string) => {
      setLocalError(null)
      await daemonCliPost(primaryScope(), 'relations/create', {
        source_project_id: projectId,
        target_project_id: targetProjectId,
        // 0.46.18: K2 delivers the note once to both agents.
        ...(note ? { note } : {}),
      })
      await fetchRelations()
    },
    [projectId, fetchRelations],
  )

  const handleRemoveLocal = useCallback(
    async (id: string, name: string) => {
      const ok = await useConfirmDialogStore.getState().confirm({
        title: `Remove the connection to \u201c${name}\u201d?`,
        message: 'This agent stops being able to message it. You can add it again any time.',
        confirmLabel: 'Remove connection',
        destructive: true,
      })
      if (!ok) return
      setLocalError(null)
      try {
        await daemonCliPost(primaryScope(), 'relations/delete', { id })
        await fetchRelations()
      } catch (e) {
        setLocalError(e instanceof Error ? e.message : String(e))
      }
    },
    [fetchRelations],
  )

  const handleAddFederated = useCallback(
    async (target: string): Promise<string | null> => {
      if (!sourcePath) {
        throw new Error(`${PRODUCT_NAME} can’t find this workspace on this server. Switch to the server it’s on and try again.`)
      }
      setRemoteError(null)
      const { reverseWarning } = await addRemoteConnection(sourcePath, target)
      await fetchRelations()
      return reverseWarning
    },
    [sourcePath, fetchRelations],
  )

  const handleRemoveRemote = useCallback(
    async (address: string) => {
      if (!sourcePath) {
        setRemoteError(
          `${PRODUCT_NAME} can’t find this workspace on this server. Switch to the server it’s on and try again.`,
        )
        return
      }
      const ok = await useConfirmDialogStore.getState().confirm({
        title: `Remove the connection to \u201c${address}\u201d?`,
        message: 'This agent stops being able to message that agent on its server. You can add it again any time.',
        confirmLabel: 'Remove connection',
        destructive: true,
      })
      if (!ok) return
      setRemoteError(null)
      try {
        await removeRemoteConnection(sourcePath, address)
        await fetchRelations()
      } catch (e) {
        const msg = e instanceof Error ? e.message : String(e)
        console.error('[connected-workspaces] Remote disconnect failed:', e)
        setRemoteError(msg || 'Couldn’t remove the connection. Try again.')
      }
    },
    [sourcePath, fetchRelations],
  )

  const handleReAddGone = useCallback(
    async (address: string) => {
      if (!sourcePath) {
        setRemoteError(
          `${PRODUCT_NAME} can’t find this workspace on this server. Switch to the server it’s on and try again.`,
        )
        return
      }
      setReAdding(address)
      setRemoteError(null)
      try {
        const { reverseWarning } = await reAddGoneRemoteConnection(sourcePath, address)
        await fetchRelations()
        if (reverseWarning) setRemoteError(reverseWarning)
      } catch (e) {
        setRemoteError(e instanceof Error ? e.message : String(e))
      } finally {
        setReAdding(null)
      }
    },
    [sourcePath, fetchRelations],
  )

  const projectsById = useMemo(() => {
    const map = new Map<string, (typeof projects)[number]>()
    for (const p of projects) map.set(p.id, p)
    return map
  }, [projects])

  return (
    <>
      <SettingsGroup
        title="On this server"
        card
        hint="Agents this agent can message: on this server and on paired servers."
        action={
          <Button
            ref={addButtonRef}
            variant="accent"
            title="Add connection"
            aria-expanded={showAdd}
            onClick={() => {
              setShowAdd(!showAdd)
              setLocalError(null)
              setRemoteError(null)
            }}
          >
            Add connection
          </Button>
        }
      >
        {showAdd && (
          <AddConnectionPicker
            projectId={projectId}
            connectedLocalIds={connectedIds}
            connectedRemoteAddrs={linkedRemoteAddrs}
            onAddLocal={handleAddLocal}
            onAddRemote={handleAddFederated}
            onClose={() => setShowAdd(false)}
            anchorRef={addButtonRef}
          />
        )}
        {loading ? (
          <LoadingRow label="Loading connections" />
        ) : relations.length === 0 ? (
          <EmptyRow
            testId="connections-local-empty"
            title="No connections on this server yet"
            hint="Workspaces you connect show here, and this agent can message their agents. Use Add connection to pick one."
          />
        ) : (
          relations.map((rel) => {
            const target = projectsById.get(rel.targetProjectId)
            return (
              <div key={rel.id} className="flex items-center gap-3 px-4 py-2.5">
                <span
                  className="w-2.5 h-2.5 flex-shrink-0 rounded-[var(--radius-badge)]"
                  style={{ backgroundColor: target?.color || 'var(--color-neutral)' }}
                  aria-hidden="true"
                />
                <span className="type-row text-[var(--color-text-primary)] flex-1 truncate">
                  {target?.name || 'Unknown workspace'}
                </span>
                <Button variant="quiet" title="Remove connection" onClick={() => void handleRemoveLocal(rel.id, target?.name || 'this workspace')}>
                  Remove
                </Button>
              </div>
            )
          })
        )}
        {localError && (
          <div className="px-4 py-3">
            <Callout tone="error">{localError}</Callout>
          </div>
        )}
      </SettingsGroup>

      {!loading && incoming.length > 0 && (
        <SettingsGroup title="Connected to this workspace" card>
          {incoming.map((rel) => {
            const source = projectsById.get(rel.sourceProjectId)
            return (
              <div key={rel.id} className="flex items-center gap-3 px-4 py-2.5">
                <span
                  className="w-2.5 h-2.5 flex-shrink-0 rounded-[var(--radius-badge)]"
                  style={{ backgroundColor: source?.color || 'var(--color-neutral)' }}
                  aria-hidden="true"
                />
                <span className="type-row text-[var(--color-text-primary)] flex-1 truncate">
                  {source?.name || 'Unknown workspace'}
                </span>
              </div>
            )
          })}
        </SettingsGroup>
      )}

      <SettingsGroup title="On paired servers" card>
        {loading ? (
          <LoadingRow label="Loading connections" />
        ) : remoteConns.length === 0 ? (
          <EmptyRow
            testId="connections-remote-empty"
            title="No connections on paired servers yet"
            hint="Agents on servers you&rsquo;ve paired with show here once you connect them. Use Add connection above and pick one from another server."
          />
        ) : (
          remoteConns.map((rc) => (
            <FederatedConnectionRow
              key={rc.address}
              entry={rc}
              canReAdd={canReAddGoneConnection(viewerRole)}
              busy={reAdding === rc.address}
              onRemove={() => void handleRemoveRemote(rc.address)}
              onReAdd={() => void handleReAddGone(rc.address)}
            />
          ))
        )}
        {remoteError && (
          <div className="px-4 py-3">
            <Callout tone="error">{remoteError}</Callout>
          </div>
        )}
      </SettingsGroup>
    </>
  )
}

/// Compact summary row returned by the new `k2_skills_list` Tauri
/// verb. Shape matches `k2_core::skills::crud::SkillSummary` — see
/// `crates/k2-core/src/skills/crud.rs`.
interface SkillSummary {
  name: string
  title: string | null
  lastModified: number
}

function ProjectAgentsPanel({ projectPath, onOpenEditor }: { projectPath: string; onOpenEditor: (agentName: string) => void }): React.JSX.Element {
  const tip = useTip()
  // `agents` drives the Workspace Manager subsection — it carries the
  // `isCoordinator`/role info the manager block needs. Phase 2.5 polish
  // (0.39.0h): the Skills list got promoted out of this panel into its
  // own top-level `ProjectSkillsPanel` SettingsGroup, so this component
  // is now just Manager + Project Context.
  const [agents, setAgents] = useState<K2AgentInfo[]>([])
  const [wsInboxCount, setWsInboxCount] = useState(0)

  const fetchAgents = useCallback(async () => {
    try {
      const result = await invoke<K2AgentInfo[]>('k2_agents_list', { projectPath })
      setAgents(asArray<K2AgentInfo>(result))
    } catch {
      setAgents([])
    }
  }, [projectPath])

  const fetchWsInbox = useCallback(async () => {
    // Phase 2.1c Item 2 — workspace inbox primitive count endpoint.
    try {
      const count = await invoke<number>('k2_inbox_count', { projectPath })
      setWsInboxCount(count)
    } catch {
      setWsInboxCount(0)
    }
  }, [projectPath])

  useEffect(() => {
    fetchAgents()
    fetchWsInbox()
  }, [fetchAgents, fetchWsInbox])

  const manager = agents.find((a) => a.isCoordinator)

  return (
    <div className="space-y-3">
      {/* Manager section */}
      {manager && (
        <div>
          <h3 className="type-section text-[var(--color-accent)] uppercase tracking-wider mb-1">
            Workspace Manager
          </h3>
          <div className="border border-[var(--color-accent)]/30">
            <div className="px-3 py-2 space-y-2">
              <div className="flex items-center">
                <span className="type-name text-[var(--color-text-primary)] flex-shrink-0">{manager.name}</span>
                <span className="type-hint text-[var(--color-accent)] bg-[var(--color-accent)]/10 px-1.5 py-0.5 ml-1.5 flex-shrink-0">
                  MANAGER
                </span>
                {/* Phase 2.5b followup: only the workspace inbox count
                    survives. `delegated` / `done` came from the
                    per-agent `.k2so/agents/<name>/work/{active,done}/`
                    surface — that's gone under the workspace==agent
                    invariant + Phase 2.5b skill consolidation. Work
                    now lives on the workspace inbox primitive, not
                    per-agent work queues. */}
                <div className="flex items-center justify-end gap-1.5 type-hint flex-1 ml-2">
                  {wsInboxCount > 0 && (
                    <span className="text-[var(--color-accent)]" title={tip('Items in workspace inbox')}>{wsInboxCount} inbox</span>
                  )}
                </div>
              </div>
              <p className="type-hint text-[var(--color-text-muted)] truncate">{manager.role}</p>
              {/* 0.37.4: friendly display label, separate from the
                  internal agent identity (directory basename / AGENT.md
                  `name:`) so the inbox tab can show something more
                  human. Pre-0.39.0f Phase 2.1 the manager identity was
                  the `__lead__` sentinel — removed; the identity is now
                  the workspace's primary agent name. Manage Persona
                  rides as the trailing slot so input | save | persona
                  all sit on one row. */}
              <AgentDisplayNameField
                scope={primaryScope()}
                projectPath={projectPath}
                helpText="Shown on the inbox tab — what you call this manager. The internal agent identity (folder basename) is unchanged."
                trailing={
                  <button
                    onClick={() => onOpenEditor(manager.name)}
                    className="px-3 py-1.5 type-control text-[var(--color-accent)] bg-[var(--color-accent)]/10 hover:bg-[var(--color-accent)]/20 border border-[var(--color-accent)]/30 transition-colors no-drag cursor-pointer flex-shrink-0 self-end whitespace-nowrap"
                    title={tip('Manage workspace manager persona')}
                  >
                    Manage Persona
                  </button>
                }
              />
            </div>
          </div>
        </div>
      )}

      {/* Project Context section removed — it edited the same .k2so/PROJECT.md
          as "Workspace Knowledge" (workspace settings, always-on). One editor. */}

      {/* Workspace Wake-up retired in 0.32.6. Its content migrated to the
          per-workspace `triage` heartbeat row (edit via the Heartbeats
          list above — each row has its own WAKEUP.md now). See the
          migrate_or_scaffold_lead_heartbeat startup pass. */}

      {/* Skills section was promoted out of this panel in 0.39.0h
          Phase 2.5 polish — it now renders as its own top-level
          SettingsGroup (`ProjectSkillsPanel`) above Worktrees. The
          workspace==agent invariant (Phase 2.1) means primary-agent +
          skill-profiles are siblings, not parent-child; the visual
          hierarchy matches that. */}
    </div>
  )
}

// ── Project Skills Panel ────────────────────────────────────────────
//
// Promoted out of ProjectAgentsPanel in 0.39.0h. Renders the Skills
// list as its own top-level Settings group. Always visible — every
// workspace has skill profiles (Phase 2.5b). Fetches its own skills
// + agents (the latter only to filter the workspace manager out of the
// per-row list so it isn't duplicated next to the Workspace Manager
// block in Agent Settings).

function ProjectSkillsPanel({ projectPath, onOpenEditor }: { projectPath: string; onOpenEditor: (agentName: string) => void }): React.JSX.Element {
  const [skills, setSkills] = useState<SkillSummary[]>([])
  const [agents, setAgents] = useState<K2AgentInfo[]>([])
  const [loading, setLoading] = useState(true)
  const [loadError, setLoadError] = useState(false)
  const [showCreate, setShowCreate] = useState(false)
  const [newName, setNewName] = useState('')
  const [newSeed, setNewSeed] = useState('')
  const [creating, setCreating] = useState(false)
  const nameInputRef = useRef<HTMLInputElement>(null)

  const fetchSkills = useCallback(async () => {
    // Phase 2.5b followup: dedicated `.k2so/skills/` enumerator. Returns
    // every skill folder regardless of workspace mode, so the Skills
    // section works under every mode (Off / K2 Agent / Manager /
    // Custom).
    try {
      const result = await invoke<SkillSummary[]>('k2_skills_list', { projectPath })
      setSkills(asArray<SkillSummary>(result))
      setLoadError(false)
    } catch (err) {
      console.error('[skills] list failed:', err)
      setSkills([])
      setLoadError(true)
    } finally {
      setLoading(false)
    }
  }, [projectPath])

  const fetchAgents = useCallback(async () => {
    try {
      const result = await invoke<K2AgentInfo[]>('k2_agents_list', { projectPath })
      setAgents(asArray<K2AgentInfo>(result))
    } catch {
      setAgents([])
    }
  }, [projectPath])

  useEffect(() => {
    fetchSkills()
    fetchAgents()
  }, [fetchSkills, fetchAgents])

  useEffect(() => {
    if (showCreate) {
      requestAnimationFrame(() => nameInputRef.current?.focus())
    }
  }, [showCreate])

  const handleCreate = useCallback(async () => {
    if (!newName.trim()) return
    setCreating(true)
    try {
      await daemonCliPost(primaryScope(), 'skills/create', {
        project_path: projectPath,
        name: newName.trim().toLowerCase().replace(/\s+/g, '-'),
        from_skill: newSeed.trim() ? newSeed.trim() : null,
      })
      setNewName('')
      setNewSeed('')
      setShowCreate(false)
      await fetchSkills()
      await fetchAgents()
    } catch (e) {
      console.error('[skills] Create failed:', e)
    } finally {
      setCreating(false)
    }
  }, [projectPath, newName, newSeed, fetchSkills, fetchAgents])

  const [removeError, setRemoveError] = useState<string | null>(null)
  const handleDelete = useCallback(async (name: string) => {
    const confirmed = await useConfirmDialogStore.getState().confirm({
      title: `Remove the skill \u201c${name}\u201d?`,
      message: 'Its folder goes to the recycle bin, so you can restore it for about 30 days.',
      confirmLabel: 'Remove skill',
      destructive: true,
    })
    if (!confirmed) return
    setRemoveError(null)
    try {
      await daemonCliPost(primaryScope(), 'skills/remove', { project_path: projectPath, name })
      await fetchSkills()
      await fetchAgents()
    } catch (e) {
      console.error('[skills] Remove failed:', e)
      setRemoveError(`Couldn\u2019t remove \u201c${name}\u201d: ${e instanceof Error ? e.message : String(e)}. It\u2019s still here; try again.`)
    }
  }, [projectPath, fetchSkills, fetchAgents])

  const manager = agents.find((a) => a.isCoordinator)
  // Filter the manager out of the per-row skill list so it isn't
  // rendered twice (once in the Workspace Manager block inside Agent
  // Settings, once here). Other skills — including the K2 planner
  // agent + every sub-agent template — render in the list.
  const skillRows = skills.filter((s) => !manager || s.name !== manager.name)

  const SkillListItem = ({ skill }: { skill: SkillSummary }): React.JSX.Element => (
    <div className="flex items-center justify-between gap-3 px-4 py-2.5">
      <div className="flex-1 min-w-0">
        <div className="type-name text-[var(--color-text-primary)] truncate">{skill.name}</div>
        {skill.title && skill.title !== skill.name && (
          <p className="type-hint text-[var(--color-text-secondary)] truncate mt-0.5">{skill.title}</p>
        )}
      </div>
      <div className="flex items-center gap-2 flex-shrink-0">
        <Button variant="quiet" onClick={() => onOpenEditor(skill.name)} title={`Edit .k2/skills/${skill.name}/SKILL.md`}>
          Edit
        </Button>
        <Button variant="quiet" onClick={() => handleDelete(skill.name)} title="Remove skill (recoverable via recycle bin)">
          Remove
        </Button>
      </div>
    </div>
  )

  return (
    <SettingsGroup
      title="Skills"
      card
      settingId="projects.agents"
      badge={skillRows.length > 0 ? <span className="type-badge tabular-nums text-[var(--color-text-secondary)]">{skillRows.length}</span> : undefined}
      action={
        <Button variant={showCreate ? 'quiet' : 'accent'} onClick={() => setShowCreate(!showCreate)}>
          {showCreate ? 'Cancel' : 'New skill'}
        </Button>
      }
    >
      {/* Create form — A19 "any skill can seed any other": the
          optional seed dropdown lets the user start a new skill from
          an existing one's SKILL.md body. Defaults to blank scaffold
          when no seed is picked. */}
      {showCreate && (
        <div className="px-4 py-3 space-y-2">
          <Input
            ref={nameInputRef}
            placeholder="Skill name (e.g. backend-eng)"
            aria-label="Skill name"
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            className="w-full type-control"
            onKeyDown={(e) => e.key === 'Enter' && handleCreate()}
          />
          {skills.length > 0 && (
            <SettingDropdown
              fullWidth
              ariaLabel="Seed skill"
              value={newSeed}
              onChange={setNewSeed}
              options={[
                { value: '', label: 'Blank skill (no seed)' },
                ...skills.map((s) => ({ value: s.name, label: `Seed from: ${s.name}` })),
              ]}
            />
          )}
          <Button variant="accent" onClick={handleCreate} disabled={creating || !newName.trim()}>
            {creating ? 'Creating...' : 'Create skill'}
          </Button>
        </div>
      )}

      {/* Skill list. Counts dropped from per-row display — the
          inbox/active/done numbers came from the legacy multi-agent
          work surface and don't map onto the post-Phase-2.5b skills
          primitive (a skill is a doc profile, not a work queue). */}
      {loading ? (
        <LoadingRow label="Loading skills" testId="skills-loading" />
      ) : loadError ? (
        <div className="px-4 py-3 flex items-center justify-between gap-4" data-testid="skills-load-error">
          <div className="min-w-0">
            <div className="type-row text-[var(--color-text-primary)]">Couldn&rsquo;t load this workspace&rsquo;s skills</div>
            <div className={SETTING_ROW_HINT}>{PRODUCT_NAME} couldn&rsquo;t read the skills folder. Try again in a moment.</div>
          </div>
          <Button variant="quiet" className="flex-shrink-0" onClick={() => { setLoading(true); void fetchSkills() }}>Try again</Button>
        </div>
      ) : skillRows.length === 0 && !showCreate ? (
        <EmptyRow
          testId="skills-empty"
          title="No skills yet"
          hint="A skill is a set of instructions this agent loads when a task calls for it. Use New skill to write one."
        />
      ) : (
        skillRows.map((skill) => <SkillListItem key={skill.name} skill={skill} />)
      )}
      {removeError && (
        <div className="px-4 py-3">
          <Callout tone="error">{removeError}</Callout>
        </div>
      )}
    </SettingsGroup>
  )
}

// ── Cursor IDE Chat Migration Panel ─────────────────────────────────

interface CursorIdeSession {
  composerId: string
  name: string
  createdAt: number
  lastUpdatedAt: number
  mode: string
  alreadyMigrated: boolean
  migratable: boolean
}

function CursorMigrationPanel({ projectPath }: { projectPath: string }): React.JSX.Element | null {
  const [sessions, setSessions] = useState<CursorIdeSession[]>([])
  const [loading, setLoading] = useState(true)
  const [migrating, setMigrating] = useState(false)
  const [migratingIds, setMigratingIds] = useState<Set<string>>(new Set())
  const [justMigratedIds, setJustMigratedIds] = useState<Set<string>>(new Set())
  const [error, setError] = useState<string | null>(null)

  const fetchIdeSessions = useCallback(async () => {
    try {
      const result = await daemonCliGet<CursorIdeSession[]>(primaryScope(), 'chat/discover-ide', { project_path: projectPath })
      setSessions(asArray<CursorIdeSession>(result))
    } catch {
      setSessions([])
    } finally {
      setLoading(false)
    }
  }, [projectPath])

  useEffect(() => {
    fetchIdeSessions()
  }, [fetchIdeSessions])

  const unmigratedSessions = sessions.filter((s) => !s.alreadyMigrated && !justMigratedIds.has(s.composerId) && s.migratable)
  const migratedSessions = sessions.filter((s) => s.alreadyMigrated || justMigratedIds.has(s.composerId))
  const nonMigratableSessions = sessions.filter((s) => !s.migratable && !s.alreadyMigrated)

  const handleMigrateAll = useCallback(async () => {
    if (unmigratedSessions.length === 0) return
    setMigrating(true)
    setError(null)

    let succeeded = 0
    let failed = 0

    // Migrate one at a time so the UI updates per-session
    for (const session of unmigratedSessions) {
      setMigratingIds(new Set([session.composerId]))
      try {
        const r = await daemonCliPost<{ migrated: number }>(primaryScope(), 'chat/migrate-ide', {
          project_path: projectPath,
          composer_ids: [session.composerId],
        })
        const count = r.migrated
        if (count > 0) {
          succeeded++
          setJustMigratedIds((prev) => new Set([...prev, session.composerId]))
        } else {
          failed++
        }
      } catch {
        failed++
      }
    }

    if (failed > 0) {
      setError(`${succeeded} migrated, ${failed} failed (missing conversation data)`)
    }
    setMigrating(false)
    setMigratingIds(new Set())
    await fetchIdeSessions()
  }, [unmigratedSessions, projectPath, fetchIdeSessions])

  if (loading) return <p className="px-4 py-3 type-row text-[var(--color-text-secondary)]">Looking for Cursor conversations…</p>
  if (sessions.length === 0) return <p className="px-4 py-3 type-row text-[var(--color-text-secondary)]">No Cursor IDE conversations found for this workspace.</p>

  return (
    <div className="px-4 py-3 space-y-3">
      <div>
        <div className={SETTING_ROW_LABEL}>
          Cursor IDE conversations{' '}
          <span className="type-badge tabular-nums text-[var(--color-text-secondary)]">{sessions.length}</span>
        </div>
        <div className={SETTING_ROW_HINT}>
          Migrate conversations from the Cursor IDE to CLI format so they can be resumed in {PRODUCT_NAME} terminals.
        </div>
      </div>

      <div className="max-h-[250px] overflow-y-auto divide-y divide-[var(--color-border)] border-y border-[var(--color-border)]">
        {sessions.map((session) => {
          const isMigrated = session.alreadyMigrated || justMigratedIds.has(session.composerId)
          const isCurrentlyMigrating = migratingIds.has(session.composerId)
          const date = new Date(session.lastUpdatedAt || session.createdAt)
          const dateStr = date.toLocaleDateString('en-US', { month: 'short', day: 'numeric' })

          return (
            <div key={session.composerId} className="flex items-center gap-2 py-1.5 type-row">
              <AgentIcon agent="Cursor Agent" size={12} />
              <span className={`flex-1 truncate ${isMigrated ? 'text-[var(--color-text-secondary)]' : 'text-[var(--color-text-primary)]'}`}>
                {session.name || 'Untitled'}
              </span>
              <span className="type-hint text-[var(--color-text-secondary)] flex-shrink-0">{dateStr}</span>
              {isCurrentlyMigrating ? (
                <span className="type-hint text-[var(--color-accent)] flex-shrink-0 animate-pulse">migrating...</span>
              ) : isMigrated ? (
                <span className="type-hint text-[var(--color-status-ok-soft)] flex-shrink-0">migrated</span>
              ) : !session.migratable ? (
                <span className="type-hint text-[var(--color-text-secondary)] flex-shrink-0">chat only</span>
              ) : (
                <span className="type-hint text-[var(--color-text-secondary)] flex-shrink-0">pending</span>
              )}
            </div>
          )
        })}
      </div>

      {error && <Callout tone="error">{error}</Callout>}

      <div className="flex items-center justify-between gap-3">
        <span className="type-hint text-[var(--color-text-secondary)]">
          {migratedSessions.length > 0 && (
            <span className="text-[var(--color-status-ok-soft)]">{migratedSessions.length} migrated</span>
          )}
          {migratedSessions.length > 0 && unmigratedSessions.length > 0 && ' · '}
          {unmigratedSessions.length > 0 && <span>{unmigratedSessions.length} pending</span>}
          {nonMigratableSessions.length > 0 && <span> · {nonMigratableSessions.length} chat-only</span>}
          {migratedSessions.length > 0 && unmigratedSessions.length === 0 && nonMigratableSessions.length === 0 && (
            <span> — all conversations available in Chats</span>
          )}
        </span>
        {unmigratedSessions.length > 0 && (
          <Button variant="accent" onClick={handleMigrateAll} disabled={migrating}>
            {migrating ? `Migrating ${migratingIds.size}...` : `Migrate ${unmigratedSessions.length}`}
          </Button>
        )}
      </div>
    </div>
  )
}

// Per-workspace agent-send mode (`projects.mail_agent_send`): may this
// workspace's agents SEND email, from hosted AND linked inboxes. Every OS
// (linked sends run on macOS too). The daemon owns the value: read via
// GET /cli/mail/config?workspace=, written via POST /cli/mail/config/set
// `{workspace, agentSend}` (Admin floor; the agent's own session is
// refused server-side). Same switch as `k2 mail sending <ws> <mode>`.
// Not on the projects row, so no fetchProjects() here.
type MailAgentSendMode = 'off' | 'approval' | 'on'

function MailAgentSendControl({
  project,
}: {
  project: ProjectWithWorkspaces
}): React.JSX.Element {
  const [mode, setMode] = useState<MailAgentSendMode | null>(null)
  const [inherited, setInherited] = useState(false)
  const [busy, setBusy] = useState(false)
  const [error, setError] = useState<string | null>(null)
  const save = useSaveStatus()

  useEffect(() => {
    let cancelled = false
    daemonCliGet<{
      workspace?: { agentSend?: { effective?: string; override?: string | null } }
    }>(primaryScope(), 'mail/config', { workspace: project.path })
      .then((d) => {
        if (cancelled) return
        const eff = d.workspace?.agentSend?.effective
        setMode(eff === 'on' || eff === 'approval' ? eff : 'off')
        setInherited(d.workspace?.agentSend?.override == null)
      })
      .catch((err) => {
        if (!cancelled) setError(err instanceof Error ? err.message : String(err))
      })
    return () => {
      cancelled = true
    }
  }, [project.path])

  const change = async (next: string): Promise<void> => {
    if (busy || (next !== 'off' && next !== 'approval' && next !== 'on')) return
    const before = mode
    const beforeInherited = inherited
    setBusy(true)
    setError(null)
    setMode(next)
    setInherited(false)
    try {
      await daemonCliPost(primaryScope(), 'mail/config/set', {
        workspace: project.path,
        agentSend: next,
      })
      save.saved()
    } catch (err) {
      save.reset()
      setMode(before)
      setInherited(beforeInherited)
      setError(err instanceof Error ? err.message : String(err))
    } finally {
      setBusy(false)
    }
  }

  return (
    <div data-settings-id="projects.mail-agent-send">
    <SettingRow
      label={<span className="inline-flex items-center gap-2">Let this agent send email<AskedChip row="projects.mail-agent-send" /><SaveNote state={save.state} /></span>}
      hint={
        <>
          For its {PRODUCT_NAME} mailboxes and linked inboxes. Approval holds each email until you send it ({PRODUCT_NAME} mailboxes only; a linked inbox needs On).
          {inherited && mode !== null ? ' Using the server default.' : ''}
        </>
      }
      field
      below={
        <>
          <Callout tone="warn" data-testid="mail-agent-send-on-warning" className="type-hint leading-relaxed">
            With sending on, a stranger&apos;s email can trick this agent into sending your mail and files to anyone, and no one is asked first. Choose Approval for any agent that reads mail from outside.
          </Callout>
          {error && <div role="alert" className="type-hint text-[var(--color-status-error-soft)] mt-2">{error}</div>}
        </>
      }
    >
      <SettingDropdown
        fullWidth
        ariaLabel="Agent email sending"
        value={mode ?? ''}
        placeholder="…"
        disabled={busy || mode === null}
        onChange={(v) => void change(v)}
        options={[
          { value: 'off', label: 'Off' },
          { value: 'approval', label: 'Approval' },
          { value: 'on', label: 'On' },
        ]}
      />
    </SettingRow>
    </div>
  )
}
