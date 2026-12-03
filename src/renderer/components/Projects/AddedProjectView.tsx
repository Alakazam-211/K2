// Home → Projects: an added project, opened from Home (H5; K2 Design's spec
// §3). It is the project on ITS server, read with your sign-in there
// (`homeProjectScopeFor`): every request goes through that Home project
// scope, so a write is held to HOME_PROJECT_WRITES (post, mark read) and a
// server saved with only its key is never asked (`cliFetch` refuses it
// before sending).
//
//   - The bar: its avatar and name, the server tag, "N agents · Point of
//     contact: X", and "Manage on <server> ↗" in place of the settings and
//     admin controls (the window switches there to manage it).
//   - The body: its agents (the dashboard tiles are H6), and the project's
//     chat on the right, posting and marking read on that server.
//   - States: removed (Remove from Home), offline (Retry), sign in (that
//     server's sign-in), no access (Remove from Home), needs an update.
//   - Renamed on its server: the server's name shows, and the saved label
//     is rewritten (synced on the next Homes push).

import React, { useEffect, useMemo, useState } from 'react'
import { useStore } from 'zustand'
import { Button } from '@/components/ui'
import { HomeServerTag } from '@/components/Feedback/HomeTicketsView'
import { roomFailureActions } from '@/components/Home/room/RoomFailure'
import ProjectGroupAvatar from './ProjectGroupAvatar'
import ProjectChatPanel from './ProjectChatPanel'
import { ProjectStateCard, RetryGlyph, StateAction } from './StateCard'
import { projectSummary } from './ProjectBar'
import { memberDisplayName } from './ProjectAgentsSection'
import { fetchProjectGroupShow, type ProjectGroupShow } from './projects-api'
import { parseAddedProjectAddress, useHomeProjectsStore } from '@/stores/home-projects'
import { homeProjectScopeFor, homeProjectsLive, onHomeServer, useHomeProjectsServer } from '@/stores/home-projects-live-instance'
import { openAgentOnHome } from './open-agent-on-home'
import { addedRowView, plainLabel, NOT_SAVED_TITLE } from '@/lib/home-projects-view'
import { useSettingsStore } from '@/stores/settings'
import { useAddServerFocusStore } from '@/stores/add-server-focus'

/** Settings, Servers, with its Add a server form open and focused (as the
 *  server switcher's "Add a server…"). */
function addServerHere(): void {
  useSettingsStore.getState().openSettings('connections')
  useAddServerFocusStore.getState().requestAddServerFocus()
}
import { manageOnServer } from './HomeProjectsNav'
import { useToastStore } from '@/stores/toast'
import { useProjectGroupsStore } from '@/stores/project-groups'

function ExternalGlyph(): React.JSX.Element {
  return (
    <svg aria-hidden="true" width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth={1.6} strokeLinecap="round" strokeLinejoin="round">
      <path d="M9.5 2.5h4v4M13.5 2.5 7.5 8.5M12 9.5v3.5a.5.5 0 0 1-.5.5h-8a.5.5 0 0 1-.5-.5v-8a.5.5 0 0 1 .5-.5H7" />
    </svg>
  )
}

/** Remove an added project from Home and close it here. */
function removeFromHome(address: string, name: string): void {
  if (!useHomeProjectsStore.getState().remove(address)) return
  homeProjectsLive().select(null)
  useToastStore.getState().addToast(`Removed ${name} from your Home.`, 'success')
}

export function AddedProjectView({ address }: { address: string }): React.JSX.Element | null {
  const chatOpen = useProjectGroupsStore((st) => !st.chatCollapsed)
  const listed = useHomeProjectsStore((s) => s.projects.find((p) => p.address === address) ?? null)
  const live = homeProjectsLive()
  const reads = useStore(live.store, (s) => s.servers)
  // One of your home server's projects, opened from Home's top section
  // while the window is on another server: not a Homes item (nothing to
  // remove or relabel), named as its server names it.
  const homeKey = useHomeProjectsServer()
  const parsed = parseAddedProjectAddress(address)
  const homeProject = !listed && parsed !== null && onHomeServer(parsed.hostKey, homeKey)
  const homeGroup = homeProject && parsed ? reads[parsed.hostKey]?.groups?.find((g) => g.id === parsed.groupId) : undefined
  const project = listed ?? (homeProject && parsed ? { address, label: homeGroup?.name ?? parsed.groupId } : null)
  const view = project ? addedRowView(project, reads[project.address.slice(project.address.indexOf('::') + 2)]) : null
  const hostKey = view?.hostKey ?? ''
  const read = hostKey ? reads[hostKey] : undefined
  const serverLabel = read?.label ?? hostKey
  const scope = useMemo(() => (hostKey ? homeProjectScopeFor(hostKey) : null), [hostKey])

  // Taken off Home (here or on another device): nothing is open.
  const gone = project === null
  useEffect(() => {
    if (gone) live.select(null)
  }, [gone, live])

  // Renamed on its server: the saved label follows (no notice).
  useEffect(() => {
    if (listed && view?.renamed && view.state === 'live' && view.group) {
      useHomeProjectsStore.getState().relabel(address, view.group.name)
    }
  }, [address, listed, view?.renamed, view?.state, view?.group])

  // The project itself (members, point of contact) from its server, read
  // again whenever that server's list is read again.
  const [show, setShow] = useState<{ address: string; show: ProjectGroupShow } | null>(null)
  const [showError, setShowError] = useState<string | null>(null)
  const isLive = view?.state === 'live'
  const fetchedAt = read?.fetchedAt ?? null
  useEffect(() => {
    if (!isLive || !scope || !view) return
    let cancelled = false
    fetchProjectGroupShow(scope, view.groupId)
      .then((s) => {
        if (cancelled) return
        setShow({ address, show: s })
        setShowError(null)
      })
      .catch((e) => {
        if (!cancelled) setShowError(e instanceof Error ? e.message : String(e))
      })
    return () => {
      cancelled = true
    }
    // view.groupId is part of address.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [isLive, scope, address, fetchedAt])

  if (!project || !view) return null
  const shown = show?.address === address ? show.show : null
  const name = view.name

  const hint = (() => {
    switch (view.state) {
      case 'live':
        return shown ? projectSummary(shown) : ''
      case 'offline':
        return `${serverLabel} is offline`
      case 'removed':
        return `Last seen on ${serverLabel}`
      case 'not-saved':
        return NOT_SAVED_TITLE
      default:
        return ''
    }
  })()

  const body = ((): React.ReactNode => {
    switch (view.state) {
      case 'checking':
        return <ProjectStateCard kind="loading" title={`Opening ${name} on ${serverLabel}…`} />
      case 'removed':
        return (
          <ProjectStateCard
            kind="empty"
            title={`This project was removed from ${serverLabel}`}
            testId="added-project-removed"
            action={listed ? <StateAction onClick={() => removeFromHome(address, name)}>Remove from Home</StateAction> : undefined}
          >
            {listed ? 'There’s nothing left to open. Removing it here only takes it off your Home.' : 'There’s nothing left to open.'}
          </ProjectStateCard>
        )
      case 'not-saved':
        // Never Remove as the way out: the project is fine, this computer
        // just doesn't have its server (Remove stays in the row's menu).
        return (
          <ProjectStateCard
            kind="empty"
            title={`${serverLabel} isn’t saved on this computer`}
            testId="added-project-not-saved"
            action={<StateAction onClick={addServerHere}>{`Add ${serverLabel} and sign in`}</StateAction>}
          >
            {`This project is on ${serverLabel}. Add that server here and sign in to open it.`}
          </ProjectStateCard>
        )
      case 'offline':
        return (
          <ProjectStateCard
            kind="error"
            title={`${serverLabel} is offline. Retrying…`}
            detail={read?.detail}
            testId="added-project-offline"
            action={
              <StateAction glyph={<RetryGlyph />} onClick={() => void live.refresh([hostKey])}>
                Retry
              </StateAction>
            }
          >
            {`Its chat, agents and dashboard come back when ${serverLabel} answers.`}
          </ProjectStateCard>
        )
      case 'sign-in':
        return (
          <ProjectStateCard
            kind="error"
            title={`Sign in to ${serverLabel} to open this project.`}
            testId="added-project-sign-in"
            action={<StateAction onClick={() => roomFailureActions(hostKey).signIn()}>{`Sign in to ${serverLabel}`}</StateAction>}
          />
        )
      case 'no-access':
        return (
          <ProjectStateCard
            kind="error"
            title={`Your login on ${serverLabel} can’t open this project.`}
            testId="added-project-no-access"
            action={listed ? <StateAction onClick={() => removeFromHome(address, name)}>Remove from Home</StateAction> : undefined}
          />
        )
      case 'update-needed':
        return (
          <ProjectStateCard kind="error" title={`Update ${serverLabel} to open its projects from Home.`} testId="added-project-update" />
        )
      case 'live':
        if (showError && !shown) {
          return (
            <ProjectStateCard
              kind="error"
              title={`${name} didn’t open`}
              detail={showError}
              action={
                <StateAction glyph={<RetryGlyph />} onClick={() => void live.refresh([hostKey])}>
                  Try again
                </StateAction>
              }
            />
          )
        }
        if (!shown) return <ProjectStateCard kind="loading" title={`Opening ${name} on ${serverLabel}…`} />
        return (
          <section aria-label="Agents" data-added-project-agents="" className="flex-1 min-h-0 overflow-y-auto p-3">
            <h3 className="m-0 px-1 pb-1 type-hint font-semibold text-[var(--color-text-secondary)]">Agents</h3>
            {shown.members.length === 0 ? (
              <p className="m-0 px-1 type-hint text-[var(--color-text-secondary)]">No agents in this project yet.</p>
            ) : (
              <ul className="m-0 p-0 list-none">
                {shown.members.map((m) => (
                  <li key={m.workspaceId} className="flex items-center gap-2.5 px-1 py-1.5">
                    <span className="min-w-0 flex-1 truncate type-name text-[var(--color-text-primary)]">
                      {plainLabel(memberDisplayName(m))}
                    </span>
                    {m.workspaceId === shown.pocWorkspaceId && (
                      <span className="flex-shrink-0 type-hint text-[var(--color-text-secondary)]">Point of contact</span>
                    )}
                    {m.sessionAlive !== undefined && (
                      <span className="flex-shrink-0 type-hint text-[var(--color-text-secondary)]">
                        {m.sessionAlive ? 'Running' : 'Idle'}
                      </span>
                    )}
                    <Button
                      variant="quiet"
                      size="sm"
                      className="flex-shrink-0"
                      aria-label={`Open ${plainLabel(memberDisplayName(m))} in Chats, on Home`}
                      title={`Open ${plainLabel(memberDisplayName(m))}'s room on Home (the window stays on its server)`}
                      data-added-agent-open={m.workspaceId}
                      onClick={() => openAgentOnHome(m, hostKey, serverLabel)}
                    >
                      Open in Chats
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </section>
        )
    }
  })()

  return (
    <div className="flex-1 flex min-h-0 min-w-0" data-added-project-view={address} data-added-project-state={view.state}>
      <div className="flex-1 flex flex-col min-h-0 min-w-0">
        <div className="flex items-center gap-3 px-4 h-12 flex-shrink-0 border-b border-[var(--color-border)]" data-added-project-bar="">
          <span className={view.state === 'removed' ? 'opacity-60' : undefined}>
            <ProjectGroupAvatar name={name} groupId={view.groupId} size={32} color={view.group?.color ?? null} noFetch />
          </span>
          <div className="min-w-0 flex-1">
            <h2 className="m-0 truncate type-heading text-[var(--color-text-primary)]">{name}</h2>
            <div className="flex items-center gap-1.5 min-w-0 type-hint text-[var(--color-text-secondary)]">
              <HomeServerTag
                label={serverLabel}
                state={view.state === 'removed' ? 'live' : view.state === 'not-saved' ? 'checking' : view.state}
              />
              {hint && <span className="truncate">{hint}</span>}
            </div>
          </div>
          {view.state !== 'removed' && (
            <Button
              variant="quiet"
              size="md"
              className="inline-flex items-center gap-1.5 flex-shrink-0"
              title={`Open this project on ${serverLabel}: the window switches there`}
              aria-label={`Manage on ${serverLabel}. The window switches to ${serverLabel}`}
              onClick={() => manageOnServer(hostKey)}
              data-added-project-manage=""
            >
              {`Manage on ${serverLabel}`}
              <ExternalGlyph />
            </Button>
          )}
          {/* Then "Chat", as the project bar has it: shown while the chat is
              closed (its × closes it; the choice is this computer's, as for
              every project). */}
          {view.state === 'live' && shown && !chatOpen && (
            <Button
              variant="quiet"
              size="md"
              className="inline-flex items-center gap-1.5 flex-shrink-0"
              title="Open the project chat"
              onClick={() => useProjectGroupsStore.getState().setChatCollapsed(false)}
              data-added-project-chat-button=""
            >
              <ChatGlyph />
              <span>Chat</span>
              {(view.counts?.unread ?? 0) > 0 && (
                <span
                  data-added-project-chat-unread=""
                  aria-label={`${view.counts?.unread ?? 0} unread`}
                  className="min-w-[16px] h-4 px-1 inline-flex items-center justify-center rounded-[var(--radius-badge)] bg-[var(--color-accent-fill)] text-[var(--color-on-accent)] type-badge tabular-nums"
                >
                  {(view.counts?.unread ?? 0) > 99 ? '99+' : view.counts?.unread}
                </span>
              )}
            </Button>
          )}
        </div>
        <div className="flex-1 flex flex-col min-h-0 min-w-0">
          {view.state === 'live' && shown ? body : <div className="flex-1 flex items-center justify-center p-6">{body}</div>}
        </div>
      </div>
      {view.state === 'live' && shown && scope && chatOpen && (
        <ProjectChatPanel key={address} show={shown} scope={scope} serverLabel={serverLabel} shown />
      )}
    </div>
  )
}

function ChatGlyph(): React.JSX.Element {
  return (
    <svg aria-hidden="true" width="14" height="14" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" strokeLinejoin="round" className="block flex-shrink-0">
      <path d="M21 15a2 2 0 01-2 2H7l-4 4V5a2 2 0 012-2h14a2 2 0 012 2z" />
    </svg>
  )
}
