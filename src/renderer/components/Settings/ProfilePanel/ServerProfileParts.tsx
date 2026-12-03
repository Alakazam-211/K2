// Small parts Home Server and Server Profiles share: a server's face and
// name, the words for a row's state, your editable name, picture and colour
// on one server (Home Server), and your whole profile on one server
// (an expanded Server Profiles row). Every part takes the server's scope:
// nothing here follows the window's server.

import { useEffect, useState } from 'react'
import { Button, Surface } from '@/components/ui'
import { Tag } from '@/components/ui/Tag'
import { ServerIcon } from '@/components/icons/K2Icons'
import { PersonNameInput, usePersonName } from '@/components/Presence/PersonNameFields'
import { PersonColorPicker, COLOR_NEEDS_NEWER_SERVER } from '@/components/Presence/PersonColorPicker'
import type { PersonColorView } from '@/components/Presence/person-color-api'
import { PresenceChip, type PresenceRole } from '@/components/Presence/PresenceChip'
import { PersonPictureControl } from '@/components/Presence/PersonPictureControl'
import { usePersonPicture } from '@/lib/person-pictures'
import { realName } from '@/lib/person-name'
import { LoadedProfile, ownerAccountOf, roleLabel } from '@/components/TopBar/AdminProfileButton'
import { loadAdminProfile, parseAccounts, type AdminProfile, type ProfileRole, type Read } from '@/components/TopBar/admin-profile-api'
import { parseOwnerAccounts } from '@/components/Settings/sections/notify-api'
import { daemonCliGet } from '@/lib/daemon-cli'
import type { ServerScope } from '@/kessel/server-scope'
import { useConnectHostStore } from '@/stores/connect-host'
import { SettingRow, SettingsLoadState } from '../controls/SettingControls'
import { useProfilePanel } from './profile-panel-context'
import { switchServerThen } from './server-switch-intent'
import { SKIP_OWNER, fieldList, type ProfileField, type ProfileServer, type ServerState } from './server-profiles-model'

/** On this computer's row, from another server's window: where the rest is. */
export const LOCAL_REST = 'Your password and phones for this computer are on its own window.'

/** The server's face: its icon and name. */
export function ServerFace({ server, children }: { server: ProfileServer; children?: React.ReactNode }): React.JSX.Element {
  return (
    <span className="inline-flex items-center gap-2 min-w-0">
      <span aria-hidden="true" className="flex-shrink-0 text-[var(--color-text-secondary)]">
        <ServerIcon />
      </span>
      <span className="type-row font-medium text-[var(--color-text-primary)] truncate" data-server-name="">
        {server.name}
      </span>
      {children}
    </span>
  )
}

/** "Compliance on", only when the server says its compliance is on. */
export function ComplianceTag({ state }: { state: ServerState }): React.JSX.Element | null {
  if (state.kind !== 'ok' || !state.soc2) return null
  return (
    <Tag tone="neutral" data-compliance-tag="" className="flex-shrink-0">
      Compliance on
    </Tag>
  )
}

/** A row's state in a few words. */
export function stateWords(server: ProfileServer, state: ServerState, isHome: boolean, diffs: ProfileField[] | null): string {
  switch (state.kind) {
    case 'loading':
      return 'Checking…'
    case 'signed-out':
      return 'Signed out'
    case 'offline':
      return `Can’t reach ${server.name} right now`
    case 'old':
      return COLOR_NEEDS_NEWER_SERVER
    case 'error':
      return state.message
    case 'skipped':
      return state.reason
    case 'ok':
      if (isHome) return 'Home'
      if (diffs === null) return 'Checking…'
      return diffs.length === 0 ? 'In sync with home' : `Different from home: ${fieldList(diffs)}`
  }
}

/** Can this computer edit your profile on `server` from here? With your
 *  own login, yes; with the owner key, on the window's own server (today's
 *  profile page there) and on this computer's own server (name, picture
 *  and colour). Another server's key, never. */
export function editableHere(server: ProfileServer, state: ServerState): boolean {
  return state.kind === 'ok' && (state.credential === 'person' || server.isWindow || server.local)
}

/** Only name, picture and colour are edited here: this computer's own
 *  server, reached with its owner key from another server's window. Its
 *  password, sign-ins and phones are on its own window. */
export function profileFieldsOnly(server: ProfileServer, state: ServerState): boolean {
  return state.kind === 'ok' && state.credential === 'owner' && server.local && !server.isWindow
}

/** "Signed in as the owner here…", with a way to open that server.
 *  `switchOff`: a sync is running, so the window mustn't switch servers. */
export function OwnerHere({ server, switchOff = false }: { server: ProfileServer; switchOff?: boolean }): React.JSX.Element {
  const { close } = useProfilePanel()
  return (
    <SettingsLoadState
      kind="empty"
      title={SKIP_OWNER}
      testId="server-profile-owner-skip"
      action={
        <Button
          variant="quiet"
          data-testid="server-profile-open-server"
          disabled={switchOff}
          onClick={() => {
            close()
            switchServerThen(server.host ?? 'local', 'your-profile')
          }}
        >
          Open this server
        </Button>
      }
    />
  )
}

/** "Sign in" for a signed-out saved server: the panel closes and the
 *  sign-in opens without switching the window. */
export function SignInButton({ server }: { server: ProfileServer }): React.JSX.Element | null {
  const { close } = useProfilePanel()
  const signIn = useConnectHostStore((s) => s.signInForManagement)
  if (!server.host) return null
  const host = server.host
  return (
    <Button
      variant="quiet"
      data-testid="server-profile-sign-in"
      onClick={() => {
        close()
        signIn(host)
      }}
    >
      Sign in
    </Button>
  )
}

type Load = { kind: 'loading' } | { kind: 'ok'; profile: AdminProfile } | { kind: 'error'; message: string }

function asRole(v: unknown): ProfileRole | null {
  return v === 'owner' || v === 'admin' || v === 'member' ? v : null
}

async function readOr<T>(fn: () => Promise<T>): Promise<Read<T>> {
  try {
    return { kind: 'ok', value: await fn() }
  } catch (e) {
    return { kind: 'error', message: e instanceof Error ? e.message : String(e) }
  }
}

const NOT_READ: Read<never> = { kind: 'role', needs: 'the profile page on that server' }

/** Only what the name, picture and colour card shows (`HomeProfileFields`):
 *  who you are (whoami), and with the owner key the logins linked as the
 *  owner's and the account rows, since the card shows that account's
 *  username and role and its names can be changed only once one is linked.
 *  Sign-ins, the sign-in audit and the tunnel are never read. The card's
 *  own controls read the name, colour and picture. */
export async function loadProfileFields(scope: ServerScope): Promise<AdminProfile> {
  const who = await daemonCliGet<{ owner?: unknown; username?: unknown; role?: unknown }>(scope, 'auth/whoami')
  const ownerToken = who.owner === true
  const username = typeof who.username === 'string' && who.username !== '' ? who.username : null
  const role = asRole(who.role) ?? (ownerToken ? 'owner' : null)
  const [linked, allUsers] = ownerToken
    ? await Promise.all([
        readOr(async () => parseOwnerAccounts(await daemonCliGet<unknown>(scope, 'owner/accounts')).accounts),
        readOr(async () => parseAccounts(await daemonCliGet<unknown>(scope, 'users'))),
      ])
    : ([NOT_READ, NOT_READ] as const)
  return { ownerToken, username, role, linked, accounts: NOT_READ, signIns: NOT_READ, publicUrl: null, allUsers, audit: NOT_READ }
}

function useLoad(server: ProfileServer, loader: (scope: ServerScope) => Promise<AdminProfile>): Load {
  const [load, setLoad] = useState<Load>({ kind: 'loading' })
  useEffect(() => {
    let cancelled = false
    setLoad({ kind: 'loading' })
    loader(server.scope).then(
      (profile) => !cancelled && setLoad({ kind: 'ok', profile }),
      (e: unknown) => !cancelled && setLoad({ kind: 'error', message: e instanceof Error ? e.message : String(e) }),
    )
    return () => {
      cancelled = true
    }
  }, [server.scope, loader])
  return load
}

/** Who you are on `server`, read with that server's own login: the whole
 *  profile page (an expanded Server Profiles row). */
export function useAdminProfileOn(server: ProfileServer): Load {
  return useLoad(server, loadAdminProfile)
}

/** Only what `HomeProfileFields` shows, read with that server's own login. */
export function useProfileFieldsOn(server: ProfileServer): Load {
  return useLoad(server, loadProfileFields)
}

/** Your whole profile on `server` (an expanded Server Profiles row): the
 *  profile page's own rows, with their confirms and routes, password and
 *  phones included, pointed at that server. */
export function ServerProfileBody({ server }: { server: ProfileServer }): React.JSX.Element {
  const load = useAdminProfileOn(server)
  if (load.kind === 'loading') return <SettingsLoadState kind="loading" title="Loading…" testId="server-profile-loading" />
  if (load.kind === 'error') {
    return <SettingsLoadState kind="error" title={`Couldn’t read who you are on ${server.name}`} detail={load.message} />
  }
  return (
    <Surface chamfer material="tile" data-testid="server-profile-card" data-profile-scope={server.scope.id} className="flex flex-col">
      <LoadedProfile profile={load.profile} scope={server.scope} closeButton={null} page />
    </Surface>
  )
}

/** Home Server's card: your username on the home server, read only, then
 *  your picture, colour and first and last name there, editable. The role
 *  tag in the header says the role, so the chip has no corner mark. */
export function HomeProfileFields({ server, profile }: { server: ProfileServer; profile: AdminProfile }): React.JSX.Element {
  const scope = server.scope
  const linked = profile.linked.kind === 'ok' ? profile.linked.value : []
  const account = ownerAccountOf(profile, linked)
  const personName = usePersonName(scope, undefined, linked.join(','))
  const nameView = personName.state.kind === 'ok' ? personName.state.view : null
  const [colorView, setColorView] = useState<PersonColorView | null | undefined>(undefined)
  const pictureLogin = profile.ownerToken ? 'owner' : profile.username
  const picture = usePersonPicture(scope, pictureLogin)
  const name = realName(nameView) ?? (profile.ownerToken ? (account?.username ?? 'Owner') : (profile.username ?? 'unknown'))
  const namesEditable = nameView !== null && (!profile.ownerToken || account !== null)
  const username = profile.ownerToken ? (account?.username ?? null) : profile.username
  const role = account ? account.role : profile.role
  const waitForAccount = profile.ownerToken && account === null ? 'Pick Your account first' : undefined

  return (
    <Surface chamfer material="tile" data-testid="home-profile-card" data-profile-scope={scope.id} className="flex flex-col">
      <div className="flex items-center gap-3 px-[18px] py-[14px] border-b border-[var(--color-border)]">
        <PresenceChip
          name={name}
          role={(role ?? 'member') as PresenceRole}
          size={36}
          color={colorView?.color ?? null}
          names={nameView}
          imageUrl={picture}
          title=""
          roleMark={false}
        />
        <div className="min-w-0 flex items-center gap-2 flex-wrap">
          <span className="type-row font-semibold text-[var(--color-text-primary)] truncate" data-testid="home-profile-name">
            {name}
          </span>
          <Tag tone="neutral">{roleLabel(role)}</Tag>
        </div>
      </div>
      <div className="px-[18px] pt-1.5 pb-4">
        {/* Who you are first: the username, then what you can change. */}
        {username ? (
          <SettingRow columns label="Username" testId="home-profile-username">
            <span className="type-row text-[var(--color-text-secondary)]">{username}</span>
          </SettingRow>
        ) : null}
        {pictureLogin ? (
          <SettingRow columns label="Picture" testId="home-profile-picture">
            <PersonPictureControl scope={scope} login={pictureLogin} testId="home-picture" />
          </SettingRow>
        ) : null}
        <SettingRow columns label="Colour" testId="home-profile-color">
          <PersonColorPicker scope={scope} onView={setColorView} />
        </SettingRow>
        {personName.state.kind !== 'error' ? (
          <>
            <SettingRow columns label="First name" testId="home-profile-first-name">
              <PersonNameInput
                label="First name"
                value={nameView?.firstName ?? null}
                disabled={!namesEditable || personName.busy}
                placeholder={waitForAccount}
                onCommit={(v) => void personName.save({ firstName: v })}
              />
            </SettingRow>
            <SettingRow columns label="Last name" testId="home-profile-last-name">
              <div className="flex flex-col gap-1 min-w-0 w-full">
                <PersonNameInput
                  label="Last name"
                  value={nameView?.lastName ?? null}
                  disabled={!namesEditable || personName.busy}
                  placeholder={waitForAccount}
                  onCommit={(v) => void personName.save({ lastName: v })}
                />
                {personName.writeError ? (
                  <p role="alert" className="m-0 type-hint text-[var(--color-status-error-soft)]">
                    {personName.writeError}
                  </p>
                ) : null}
              </div>
            </SettingRow>
          </>
        ) : null}
      </div>
    </Surface>
  )
}
