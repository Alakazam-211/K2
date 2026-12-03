// Profile panel → Home Server, the page the avatar opens on.
//
// - At the top: which server is home, and "Change", listing the servers
//   you're signed in to. The choice is kept on this computer
//   (home-server.ts) and changes nothing on any server.
// - Below: your profile on the home server, read with that server's own
//   login: picture, colour, first and last name (editable, through the
//   profile page's own controls and routes) and your username there.
// - This computer's own server is edited with its owner key, from any
//   window. Another server saved with its key, not a login, is never written
//   from here: the card says so and opens that server.
// - Password, recent sign-ins and phones are on Server Profiles, per server.

import { SETTING_ROW_HINT, SettingDropdown, SettingsLoadState } from '../../controls/SettingControls'
import { Button, Surface } from '@/components/ui'
import { useServerProfiles } from '../use-server-profiles'
import {
  ComplianceTag,
  HomeProfileFields,
  OwnerHere,
  ServerFace,
  SignInButton,
  editableHere,
  stateWords,
  useProfileFieldsOn,
} from '../ServerProfileParts'
import { mayWriteAs, type ProfileServer, type ServerState } from '../server-profiles-model'

export default function HomeServerPage(): React.JSX.Element {
  const sp = useServerProfiles()
  const home = sp.home
  const homeState = home ? sp.stateOf(home) : null
  // You can make home any server you're signed in to as yourself (never
  // one that answers as another server's owner key).
  const choices = sp.servers.filter((s) => {
    if (s.key === home?.key) return true
    const st = sp.stateOf(s)
    return st.kind === 'ok' && mayWriteAs(s, st.credential)
  })

  return (
    <div className="w-full max-w-[52rem] space-y-6 pb-6" data-testid="home-server">
      <header className="min-w-0">
        <h2 className="type-title text-[var(--color-text-primary)]">Home Server</h2>
        <p className={SETTING_ROW_HINT}>
          Your profile on your home server is the one Server Profiles copies to your other servers. Which server is home is
          kept on this computer.
        </p>
      </header>
      {home && homeState ? (
        <>
          <Surface chamfer material="tile" data-testid="home-server-choice" className="px-4 py-3">
            <div className="flex items-center justify-between gap-4 flex-wrap">
              <div className="min-w-0 flex flex-col gap-0.5">
                <ServerFace server={home}>
                  <ComplianceTag state={homeState} />
                </ServerFace>
                {homeState.kind !== 'ok' ? (
                  <span className="type-hint text-[var(--color-text-secondary)]" data-testid="home-server-state">
                    {stateWords(home, homeState, true, null)}
                  </span>
                ) : null}
              </div>
              <SettingDropdown
                value={home.hostKey}
                options={choices.map((s) => ({ value: s.hostKey, label: s.name }))}
                onChange={(v) => {
                  const next = choices.find((s) => s.hostKey === v)
                  if (next) sp.chooseHome(next)
                }}
                ariaLabel="Change home server"
                triggerLabel="Change"
                triggerData={{ 'data-testid': 'home-server-change' }}
                disabled={choices.length < 2}
              />
            </div>
          </Surface>
          <HomeProfile server={home} state={homeState} onRetry={() => sp.reload(home)} />
        </>
      ) : (
        <SettingsLoadState kind="empty" title="No server to show" testId="home-server-none" />
      )}
    </div>
  )
}

function HomeProfile({ server, state, onRetry }: { server: ProfileServer; state: ServerState; onRetry: () => void }): React.JSX.Element {
  if (state.kind === 'loading') return <SettingsLoadState kind="loading" title="Loading…" testId="home-profile-loading" />
  if (state.kind === 'skipped') return <OwnerHere server={server} />
  if (state.kind !== 'ok') {
    // Home can't be read: say so plainly; nothing older is shown.
    const retry = (
      <Button variant="quiet" data-testid="home-profile-retry" onClick={onRetry}>
        Try again
      </Button>
    )
    return (
      <SettingsLoadState
        kind="empty"
        title={state.kind === 'offline' ? `Can’t reach ${server.name} right now.` : stateWords(server, state, true, null)}
        testId={state.kind === 'signed-out' ? 'home-profile-signed-out' : 'home-profile-unavailable'}
        action={
          <>
            {state.kind === 'signed-out' ? <SignInButton server={server} /> : null}
            {retry}
          </>
        }
      >
        Your profile there will show when it’s back.
      </SettingsLoadState>
    )
  }
  if (!editableHere(server, state)) return <OwnerHere server={server} />
  return <EditableHome server={server} />
}

function EditableHome({ server }: { server: ProfileServer }): React.JSX.Element {
  const load = useProfileFieldsOn(server)
  if (load.kind === 'loading') return <SettingsLoadState kind="loading" title="Loading…" testId="home-profile-loading" />
  if (load.kind === 'error') {
    return <SettingsLoadState kind="error" title={`Couldn’t read who you are on ${server.name}`} detail={load.message} />
  }
  return <HomeProfileFields server={server} profile={load.profile} />
}
