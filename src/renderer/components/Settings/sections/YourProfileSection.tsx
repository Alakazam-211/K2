// Your profile: who you are on the window's server (the Settings split,
// behind the local switch `k2.settings.profilePanel`). The profile panel no
// longer mounts it: Server Profiles opens each server's row to the same
// `LoadedProfile` (ProfilePanel/ServerProfileParts.tsx).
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
// The cog has no Your profile page. A link that still lands the cog there
// (no avatar was mounted to take it) goes on to the panel's Home Server with the
// switch on, closing the cog, and to General otherwise.

import { useEffect, useState } from 'react'
import { Surface } from '@/components/ui'
import { useSettingsStore } from '@/stores/settings'
import { profilePanelOn } from '../ProfilePanel/profile-panel-flag'
import { OWN_PROFILE_PAGE, requestProfilePanel } from '../ProfilePanel/panel-open'
import { LoadedProfile } from '@/components/TopBar/AdminProfileButton'
import { loadAdminProfile, type AdminProfile } from '@/components/TopBar/admin-profile-api'
import { windowTopBarTarget } from '@/components/TopBar/top-bar-scope'
import { SETTING_ROW_HINT, SettingsLoadState } from '../controls/SettingControls'

/** The cog at `your-profile`: shows nothing and moves on. */
export function YourProfileSection(): null {
  useEffect(() => {
    const settings = useSettingsStore.getState()
    // General first, so the cog's next open doesn't land here again.
    settings.setSection('general')
    if (profilePanelOn() && requestProfilePanel(OWN_PROFILE_PAGE)) settings.closeSettings()
  }, [])
  return null
}

type LoadState = { kind: 'loading' } | { kind: 'ok'; profile: AdminProfile } | { kind: 'error'; message: string }

/** Profile: your rows on the window's server. */
export function YourProfilePage(): React.JSX.Element {
  // The window's own server, like the modal.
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
