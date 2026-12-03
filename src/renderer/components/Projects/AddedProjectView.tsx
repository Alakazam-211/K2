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
import { useHomeProjectsStore } from '@/stores/home-projects'
import { homeProjectScopeFor, homeProjectsLive } from '@/stores/home-projects-live-instance'
import { addedRowView, plainLabel } from '@/lib/home-projects-view'
import { manageOnServer } from './HomeProjectsNav'
import { useToastStore } from '@/stores/toast'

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
  const project = useHomeProjectsStore((s) => s.projects.find((p) => p.address === address) ?? null)
  const live = homeProjectsLive()
  const reads = useStore(live.store, (s) => s.servers)
  const view = project ? addedRowView(project, reads[project.address.slice(project.address.indexOf('::') + 2)]) : null
  const hostKey = view?.hostKey ?? ''
  const read = hostKey ? reads[hostKey] : undefined
  const serverLabel = read?.label ?? hostKey
  const scope = useMemo(() => (hostKey ? homeProjectScopeFor(hostKey) : null), [hostKey])

  // Taken off Home (here or on another device): nothing is open.
  useEffect(() => {
    if (!project) live.select(null)
  }, [project, live])

  // Renamed on its server: the saved label follows (no notice).
  useEffect(() => {
    if (view?.renamed && view.state === 'live' && view.group) {
      useHomeProjectsStore.getState().relabel(address, view.group.name)
    }
  }, [address, view?.renamed, view?.state, view?.group])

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
            action={<StateAction onClick={() => removeFromHome(address, name)}>Remove from Home</StateAction>}
          >
            There’s nothing left to open. Removing it here only takes it off your Home.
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
            action={<StateAction onClick={() => removeFromHome(address, name)}>Remove from Home</StateAction>}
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
              <HomeServerTag label={serverLabel} state={view.state === 'removed' ? 'live' : view.state} />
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
        </div>
        <div className="flex-1 flex flex-col min-h-0 min-w-0">
          {view.state === 'live' && shown ? body : <div className="flex-1 flex items-center justify-center p-6">{body}</div>}
        </div>
      </div>
      {view.state === 'live' && shown && scope && (
        <ProjectChatPanel key={address} show={shown} scope={scope} serverLabel={serverLabel} shown />
      )}
    </div>
  )
}
