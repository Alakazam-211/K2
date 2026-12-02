// Profile panel → Server Profiles.
//
// - Every server you're on (this computer's, the window's, home and each
//   saved server), one row each: the server's face and name, your name and
//   picture there, and how it compares with home ("Home", "In sync with
//   home", "Different from home: …"). A server that can't be read says why
//   in its row ("Can't reach alpha right now", "Signed out") and never holds
//   up the others.
// - A row opens in place to your profile on that server, with that
//   server's own login: name, picture, colour, password, recent sign-ins
//   and your phones (pair one with that server's code). The window stays
//   where it is. This computer's own server, from another server's window,
//   opens to name, picture and colour (its owner key). Another server saved
//   with its key, not a login, is never written or asked: the row says so
//   and opens that server.
// - "Sync with home" copies your name, picture and colour from home to that
//   server, as you (server-profiles-model.ts). "Sync all" asks once first,
//   naming each server, then reports each one: synced, skipped (why) or
//   couldn't sync (why). One server failing never stops the others.
// - The account, kept on this computer, is at the foot: Settings → Tunnel's
//   account card (`K2AccountCard`), with the same sign-in and sign-out.

import { useState } from 'react'
import { Button, Callout } from '@/components/ui'
import { Tag } from '@/components/ui/Tag'
import { PresenceChip } from '@/components/Presence/PresenceChip'
import { NavSectionChevron } from '@/components/Sidebar/NavSection'
import { isAirgap } from '@/lib/airgap'
import { ACCOUNT_NAME } from '@/lib/brand-copy'
import { realName } from '@/lib/person-name'
import { useConfirmDialogStore } from '@/stores/confirm-dialog'
import { K2AccountCard, useK2Account } from '../sections/K2AccountCard'
import { SectionErrorBoundary } from '../SectionErrorBoundary'
import { SETTING_LIST_ROW_HOVER, SETTING_ROW_HINT, SettingsGroup, SettingsLoadState } from '../controls/SettingControls'
import { useServerProfiles, type ServerProfiles } from './use-server-profiles'
import {
  HomeProfileFields,
  LOCAL_REST,
  OwnerHere,
  ServerFace,
  ServerProfileBody,
  SignInButton,
  Soc2Tag,
  editableHere,
  profileFieldsOnly,
  stateWords,
  useAdminProfileOn,
} from './ServerProfileParts'
import {
  SKIP_OWNER,
  mayWriteAs,
  outcomeLine,
  syncToServer,
  type ProfileServer,
  type ServerState,
  type SyncOutcome,
} from './server-profiles-model'

/** Why a server that isn't in sync can't be written from here, or null
 *  when it can (or is in sync). */
function skipReason(server: ProfileServer, state: ServerState, sp: ServerProfiles): string | null {
  switch (state.kind) {
    case 'ok': {
      const diffs = sp.diffsOf(server)
      if (!diffs || diffs.length === 0) return null
      return mayWriteAs(server, state.credential) ? null : SKIP_OWNER
    }
    case 'skipped':
      return state.reason
    case 'signed-out':
      return 'you’re signed out there.'
    case 'offline':
      return `can’t reach ${server.name} right now.`
    case 'old':
      return 'it needs a newer server.'
    case 'error':
      return state.message
    case 'loading':
      return 'still checking.'
  }
}

/** A server Sync writes to: yours as a person, read, and different. */
function writable(server: ProfileServer, sp: ServerProfiles): boolean {
  const state = sp.stateOf(server)
  const diffs = sp.diffsOf(server)
  return server.key !== sp.home?.key && state.kind === 'ok' && mayWriteAs(server, state.credential) && !!diffs && diffs.length > 0
}

/** Why nothing can sync while home can't be read. */
const HOME_DOWN = 'Home isn’t reachable.'

/** A row that would sync once home is back: yours as a person, read. */
function waitsForHome(server: ProfileServer, sp: ServerProfiles): boolean {
  const state = sp.stateOf(server)
  return sp.homeDown && server.key !== sp.home?.key && state.kind === 'ok' && mayWriteAs(server, state.credential)
}

function serverList(servers: readonly ProfileServer[]): string {
  const names = servers.map((s) => s.name)
  return names.length <= 1 ? names.join('') : `${names.slice(0, -1).join(', ')} and ${names[names.length - 1]}`
}

export default function ProfilePage(): React.JSX.Element {
  const sp = useServerProfiles()
  const [open, setOpen] = useState<ReadonlySet<string>>(new Set())
  const [busy, setBusy] = useState<string | null>(null)
  const [report, setReport] = useState<SyncOutcome[] | null>(null)
  const home = sp.home
  const account = !isAirgap()
  const targets = sp.servers.filter((s) => writable(s, sp))

  const toggle = (key: string): void =>
    setOpen((cur) => {
      const next = new Set(cur)
      if (next.has(key)) next.delete(key)
      else next.add(key)
      return next
    })

  const run = async (servers: ProfileServer[], skipped: SyncOutcome[], key: string): Promise<void> => {
    setBusy(key)
    setReport(null)
    try {
      const homeProfile = await sp.homeProfile()
      const outcomes: SyncOutcome[] = homeProfile
        ? await Promise.all(servers.map((s) => syncToServer(s, homeProfile, sp.fieldsFor(s, homeProfile), sp.stateOf(s))))
        : servers.map((s): SyncOutcome => ({ kind: 'failed', server: s, reason: HOME_DOWN }))
      setReport([...outcomes, ...skipped])
      for (const s of servers) sp.reload(s)
    } finally {
      setBusy(null)
    }
  }

  const syncAll = async (): Promise<void> => {
    if (!home || targets.length === 0) return
    const n = targets.length
    const yes = await useConfirmDialogStore.getState().confirm({
      title: 'Sync all with home?',
      message: `Copy your name, picture and colour from ${home.name} to ${n} ${n === 1 ? 'server' : 'servers'}: ${serverList(targets)}?`,
      confirmLabel: 'Sync',
    })
    if (!yes) return
    const skipped: SyncOutcome[] = []
    for (const s of sp.servers) {
      if (s.key === home.key || targets.includes(s)) continue
      const reason = skipReason(s, sp.stateOf(s), sp)
      if (reason) skipped.push({ kind: 'skipped', server: s, reason })
    }
    await run(targets, skipped, 'all')
  }

  return (
    <div className="flex flex-col h-full min-h-0 overflow-hidden" data-testid="profile-panel-server-profiles">
      <header className="flex-shrink-0 pl-6 pr-12 pt-6 pb-4 border-b border-[var(--color-border)]">
        <div className="min-w-0 max-w-[52rem] flex items-start justify-between gap-4">
          <div className="min-w-0">
            <h2 className="type-title text-[var(--color-text-primary)]">Server Profiles</h2>
            <p className={SETTING_ROW_HINT}>
              {home
                ? `Your name, picture and colour on each server. Sync copies them from your home server, ${home.name}. Usernames, email, passwords and sign-ins stay each server’s own.`
                : 'Your name, picture and colour on each server.'}
            </p>
          </div>
          {sp.homeDown ? (
            <span className="flex-shrink-0 flex items-center gap-2">
              <span className="type-hint text-[var(--color-text-secondary)]" data-testid="server-profiles-home-down">
                {HOME_DOWN}
              </span>
              <Button variant="accent" data-testid="server-profiles-sync-all" disabled>
                Sync all
              </Button>
            </span>
          ) : targets.length > 0 ? (
            <Button
              variant="accent"
              data-testid="server-profiles-sync-all"
              disabled={busy !== null}
              onClick={() => void syncAll()}
              className="flex-shrink-0"
            >
              {busy === 'all' ? 'Syncing…' : 'Sync all'}
            </Button>
          ) : null}
        </div>
      </header>
      <div className="flex-1 min-h-0 overflow-y-auto px-6 py-5">
        <div className="max-w-[52rem] space-y-6">
          {report && report.length > 0 ? (
            <Callout
              tone={report.every((o) => o.kind === 'written') ? 'ok' : 'warn'}
              role="status"
              data-testid="server-profiles-report"
            >
              <ul className="m-0 p-0 list-none space-y-0.5">
                {report.map((o) => (
                  <li key={o.server.key} data-sync-outcome={o.kind} data-sync-server={o.server.key}>
                    {outcomeLine(o)}
                  </li>
                ))}
              </ul>
            </Callout>
          ) : null}
          <SettingsGroup
            card
            testId="profile-panel-servers"
            state={
              sp.servers.length === 0 ? (
                <SettingsLoadState kind="empty" title="No servers saved on this computer" testId="profile-panel-servers-empty" />
              ) : undefined
            }
          >
            <ul className="divide-y divide-[var(--color-border)]">
              {sp.servers.map((server) => (
                <ServerRow
                  key={server.key}
                  server={server}
                  sp={sp}
                  open={open.has(server.key)}
                  onToggle={() => toggle(server.key)}
                  busy={busy}
                  canSync={writable(server, sp)}
                  waiting={waitsForHome(server, sp)}
                  onSync={() => void run([server], [], server.key)}
                />
              ))}
            </ul>
          </SettingsGroup>
          {account ? (
            <section className="space-y-2" data-testid="profile-panel-account">
              <div>
                <h3 className="type-section text-[var(--color-text-secondary)]">Your {ACCOUNT_NAME} account</h3>
                <p className={SETTING_ROW_HINT}>Kept on this computer.</p>
              </div>
              <SectionErrorBoundary>
                <AccountCard />
              </SectionErrorBoundary>
            </section>
          ) : null}
        </div>
      </div>
    </div>
  )
}

function ServerRow({
  server,
  sp,
  open,
  onToggle,
  busy,
  canSync,
  waiting,
  onSync,
}: {
  server: ProfileServer
  sp: ServerProfiles
  open: boolean
  onToggle: () => void
  busy: string | null
  canSync: boolean
  /** Would sync, but home can't be read: the button shows, off. */
  waiting: boolean
  onSync: () => void
}): React.JSX.Element {
  const state = sp.stateOf(server)
  const isHome = server.key === sp.home?.key
  const diffs = sp.diffsOf(server)
  const words = waiting ? HOME_DOWN : stateWords(server, state, isHome, diffs)
  const bodyId = `server-profile-${server.key}`
  const you =
    state.kind === 'ok'
      ? (realName({ firstName: state.values.firstName, lastName: state.values.lastName }) ?? state.username ?? 'Owner')
      : null
  const status = waiting ? 'home-down' : state.kind !== 'ok' ? state.kind : isHome ? 'home' : diffs === null ? 'loading' : diffs.length === 0 ? 'in-sync' : 'differs'

  return (
    <li data-profile-server={server.key} data-profile-status={status}>
      <div className="flex items-center gap-3 pr-4">
        <button
          type="button"
          aria-expanded={open}
          aria-controls={bodyId}
          data-profile-server-toggle={server.key}
          onClick={onToggle}
          className={`flex-1 min-w-0 text-left pl-4 py-3 flex items-center gap-3 cursor-pointer no-drag ${SETTING_LIST_ROW_HOVER}`}
        >
          <NavSectionChevron collapsed={!open} />
          <span className="min-w-0 flex flex-col gap-1">
            <ServerFace server={server}>
              {isHome ? (
                <Tag tone="accent" className="flex-shrink-0">
                  Home
                </Tag>
              ) : null}
              <Soc2Tag state={state} />
            </ServerFace>
            <span className="flex items-center gap-2 min-w-0 type-hint text-[var(--color-text-secondary)]">
              {you !== null ? (
                <>
                  <PresenceChip name={you} role="member" size={16} imageUrl={sp.pictureUrlOf(server)} color={null} title="" />
                  <span className="truncate" data-testid="server-profile-you">
                    {you}
                  </span>
                  <span aria-hidden="true">·</span>
                </>
              ) : null}
              <span className="truncate" data-testid="server-profile-status">
                {words}
              </span>
            </span>
          </span>
        </button>
        {state.kind === 'signed-out' ? <SignInButton server={server} /> : null}
        {waiting ? (
          <Button variant="quiet" data-testid="server-profile-sync" disabled title={HOME_DOWN} className="flex-shrink-0">
            Sync with home
          </Button>
        ) : null}
        {canSync ? (
          <Button variant="quiet" data-testid="server-profile-sync" disabled={busy !== null} onClick={onSync} className="flex-shrink-0">
            {busy === server.key ? 'Syncing…' : 'Sync with home'}
          </Button>
        ) : null}
      </div>
      {open ? (
        <div id={bodyId} className="px-4 pb-4" data-testid="server-profile-body">
          <RowBody server={server} state={state} words={words} />
        </div>
      ) : null}
    </li>
  )
}

function RowBody({ server, state, words }: { server: ProfileServer; state: ServerState; words: string }): React.JSX.Element {
  if (profileFieldsOnly(server, state)) return <LocalFields server={server} />
  if (state.kind === 'ok') return editableHere(server, state) ? <ServerProfileBody server={server} /> : <OwnerHere server={server} />
  if (state.kind === 'skipped') return <OwnerHere server={server} />
  if (state.kind === 'loading') return <SettingsLoadState kind="loading" title="Checking…" />
  return <SettingsLoadState kind="empty" title={words} action={state.kind === 'signed-out' ? <SignInButton server={server} /> : undefined} />
}

/** This computer's row from another server's window: name, picture and
 *  colour with its owner key; the rest on its own window. */
function LocalFields({ server }: { server: ProfileServer }): React.JSX.Element {
  const load = useAdminProfileOn(server)
  if (load.kind === 'loading') return <SettingsLoadState kind="loading" title="Loading…" />
  if (load.kind === 'error') {
    return <SettingsLoadState kind="error" title={`Couldn’t read who you are on ${server.name}`} detail={load.message} />
  }
  return (
    <div className="space-y-2">
      <HomeProfileFields server={server} profile={load.profile} />
      <p className={SETTING_ROW_HINT}>{LOCAL_REST}</p>
    </div>
  )
}

/** The account card on its own: restored from this computer's keychain
 *  while the page shows. */
function AccountCard(): React.JSX.Element {
  const account = useK2Account()
  return <K2AccountCard account={account} />
}
