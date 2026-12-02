// Settings → Your profile (the Settings split, behind the local switch
// `k2.settings.profilePanel`): who you are on this server, at the top of the
// cog for every role. The avatar's "Your profile on <server>" opens it.
//
// It is the profile modal's own body (`LoadedProfile` in
// TopBar/AdminProfileButton.tsx), imported, in page mode, read the same way
// (`loadAdminProfile` for the window's own server). So every row keeps its
// component, its confirm and its route:
//   - the header: chip, name, username, role;
//   - picture, colour, first and last name;
//   - Your account (the owner key only);
//   - password;
//   - recent sign-ins (the Owner only);
//   - your phones (`PhonePairing`).
//
// With the switch off there is no nav entry, and a stale link to this page
// lands on General.

import { useEffect, useState } from 'react'
import { Surface } from '@/components/ui'
import { useSettingsStore } from '@/stores/settings'
import { profilePanelOn } from '../ProfilePanel/profile-panel-flag'
import { LoadedProfile } from '@/components/TopBar/AdminProfileButton'
import { loadAdminProfile, type AdminProfile } from '@/components/TopBar/admin-profile-api'
import { windowTopBarTarget } from '@/components/TopBar/top-bar-scope'
import { SETTING_ROW_HINT, SettingsLoadState } from '../controls/SettingControls'

/** Whether Settings lists Your profile: the profile panel switch, read now. */
export function yourProfileShown(): boolean {
  return profilePanelOn()
}

export function YourProfileSection(): React.JSX.Element | null {
  const shown = yourProfileShown()
  useEffect(() => {
    if (!shown) useSettingsStore.getState().setSection('general')
  }, [shown])
  return shown ? <YourProfilePage /> : null
}

type LoadState = { kind: 'loading' } | { kind: 'ok'; profile: AdminProfile } | { kind: 'error'; message: string }

function YourProfilePage(): React.JSX.Element {
  // The window's own server, like the modal: the cog is that server's.
  const scope = windowTopBarTarget().scope
  const [state, setState] = useState<LoadState>({ kind: 'loading' })

  useEffect(() => {
    let cancelled = false
    loadAdminProfile(scope).then(
      (profile) => {
        if (!cancelled) setState({ kind: 'ok', profile })
      },
      (e: unknown) => {
        if (!cancelled) setState({ kind: 'error', message: e instanceof Error ? e.message : String(e) })
      },
    )
    return () => {
      cancelled = true
    }
  }, [scope])

  return (
    <div className="w-full max-w-[52rem] space-y-6 pb-6" data-testid="your-profile">
      <header className="min-w-0">
        <h2 className="type-title text-[var(--color-text-primary)]">Your profile</h2>
        <p className={SETTING_ROW_HINT}>
          Who you are on {scope.label}. Your name, picture and colour are set on each server.
        </p>
      </header>
      {state.kind === 'ok' ? (
        <Surface chamfer material="tile" data-testid="your-profile-card" className="flex flex-col">
          <LoadedProfile profile={state.profile} scope={scope} closeButton={null} page />
        </Surface>
      ) : state.kind === 'loading' ? (
        <SettingsLoadState kind="loading" title="Loading…" testId="your-profile-loading" />
      ) : (
        <SettingsLoadState
          kind="error"
          title={`Couldn’t read who you are on ${scope.label}`}
          detail={state.message}
          testId="your-profile-error"
        />
      )}
    </div>
  )
}
