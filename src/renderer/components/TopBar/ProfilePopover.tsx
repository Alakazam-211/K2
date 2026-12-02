// The avatar's popover, with the Settings split's local switch on
// (`k2.settings.profilePanel`, profile-panel-flag.ts). Off, the avatar opens
// the profile modal as it always has, and nothing here mounts.
//
// The popover: who you are on the window's server (name and role, from the
// same reads as the profile modal), then
//   - "Your profile on <server>": Settings → Your profile, the modal's rows
//     as a page in the cog (Settings/sections/YourProfileSection);
//   - "Settings…": the profile panel (Settings/ProfilePanel), whose own
//     server's "Your profile on" row opens the same page.
// The modal has no sign-out, so neither does this.
//
// Esc or a press outside closes the popover; Esc, the × or a press outside
// closes the panel. Either way focus goes back to the avatar.

import { lazy, Suspense, useCallback, useEffect, useRef, useState } from 'react'
import { useAnchoredMenu } from '@/hooks/useAnchoredMenu'
import { floatMaterial, MENU_LIST, MENU_ROW } from '@/components/ui/float-material'
import { Tag } from '@/components/ui'
import { usePersonName } from '@/components/Presence/PersonNameFields'
import { realName } from '@/lib/person-name'
import { primaryOwnerAccount } from '@/components/Settings/sections/YourAccountRow'
import { profilePanelOn } from '@/components/Settings/ProfilePanel/profile-panel-flag'
import { elementShown, registerPanelHost, type PanelOpenRequest } from '@/components/Settings/ProfilePanel/panel-open'
import { installSettingsOpenRoute } from '@/components/Settings/settings-open-router'
import { useSettingsStore } from '@/stores/settings'
import type { ServerScope } from '@/kessel/server-scope'
import { loadAdminProfile, type AdminProfile, type ProfileRole } from './admin-profile-api'
import { windowTopBarTarget } from './top-bar-scope'

const ProfilePanel = lazy(() => import('@/components/Settings/ProfilePanel/ProfilePanel'))

const ROLE_WORD: Record<ProfileRole, string> = { owner: 'Owner', admin: 'Admin', member: 'Member' }

type View = 'closed' | 'popover' | 'panel'

export interface ProfileMenu {
  /** The local switch, read now. */
  enabled(): boolean
  /** The popover or the panel is open. */
  shown: boolean
  /** Opens the popover, or closes it when it is open. */
  toggle(): void
  /** What to render beside the avatar button. */
  node: React.ReactNode
}

/** The avatar's popover and panel. */
export function useProfileMenu(buttonRef: React.RefObject<HTMLButtonElement | null>): ProfileMenu {
  const [view, setView] = useState<View>('closed')
  // A deep link, search result or ⌘, (panel-open.ts): the page to open on.
  const [request, setRequest] = useState<PanelOpenRequest | null>(null)
  const viewRef = useRef(view)
  viewRef.current = view
  useEffect(() => {
    installSettingsOpenRoute()
    return registerPanelHost({
      isOpen: () => viewRef.current === 'panel',
      isShown: () => elementShown(buttonRef.current),
      open: (req) => {
        setRequest(req)
        setView('panel')
      },
    })
  }, [buttonRef])
  const back = useCallback(() => {
    setView('closed')
    setRequest(null)
    buttonRef.current?.focus()
  }, [buttonRef])
  // Your profile on the window's server: Settings → Your profile.
  const toYourProfile = useCallback(() => {
    setView('closed')
    setRequest(null)
    useSettingsStore.getState().openSettings('your-profile')
  }, [])
  const toServerSettings = useCallback(() => {
    setView('closed')
    setRequest(null)
    useSettingsStore.getState().openSettings()
  }, [])
  const toPanel = useCallback(() => {
    setRequest(null)
    setView('panel')
  }, [])

  let node: React.ReactNode = null
  if (view === 'popover') {
    node = <ProfilePopover anchor={buttonRef} onClose={back} onOpenProfile={toYourProfile} onOpenSettings={toPanel} />
  } else if (view === 'panel') {
    node = (
      <Suspense fallback={null}>
        <ProfilePanel
          serverName={windowTopBarTarget().scope.label}
          onClose={back}
          onOpenServerSettings={toServerSettings}
          onOpenOwnProfile={toYourProfile}
          initialPage={request?.pageId}
          request={request}
        />
      </Suspense>
    )
  }

  return {
    enabled: profilePanelOn,
    shown: view !== 'closed',
    toggle: () => setView((v) => (v === 'closed' ? 'popover' : 'closed')),
    node,
  }
}

/** Your name and role on `scope`, read the way the profile modal reads them:
 *  your own login's, or for the owner key its linked account's. */
function useWhoAmI(scope: ServerScope): { name: string | null; role: ProfileRole | null; failed: boolean } {
  const [profile, setProfile] = useState<AdminProfile | null>(null)
  const [failed, setFailed] = useState(false)
  useEffect(() => {
    let cancelled = false
    loadAdminProfile(scope).then(
      (p) => {
        if (!cancelled) setProfile(p)
      },
      () => {
        if (!cancelled) setFailed(true)
      },
    )
    return () => {
      cancelled = true
    }
  }, [scope])
  const linked = profile?.linked.kind === 'ok' ? profile.linked.value : []
  const personName = usePersonName(scope, undefined, linked.join(','))
  if (!profile) return { name: null, role: null, failed }
  const ownerLogin = profile.ownerToken ? primaryOwnerAccount(linked) : null
  const account =
    ownerLogin && profile.allUsers.kind === 'ok'
      ? profile.allUsers.value.find((a) => a.username.trim().toLowerCase() === ownerLogin) ?? null
      : null
  const real = realName(personName.state.kind === 'ok' ? personName.state.view : null)
  const name = real ?? (profile.ownerToken ? account?.username ?? 'Owner' : profile.username ?? 'unknown')
  return { name, role: account ? account.role : profile.role, failed }
}

function ProfilePopover({
  anchor,
  onClose,
  onOpenProfile,
  onOpenSettings,
}: {
  anchor: React.RefObject<HTMLButtonElement | null>
  onClose: () => void
  onOpenProfile: () => void
  onOpenSettings: () => void
}): React.ReactNode {
  // The window's own server, like the modal: a followed room doesn't change
  // who you are signed in as here.
  const scope = windowTopBarTarget().scope
  const server = scope.label
  const menu = useAnchoredMenu<HTMLButtonElement>({
    open: true,
    onClose,
    width: 'min',
    minWidth: 240,
    align: 'end',
    gap: 4,
    tabOrder: true,
  })
  menu.anchorRef.current = anchor.current
  const who = useWhoAmI(scope)
  const firstRef = useRef<HTMLButtonElement>(null)
  useEffect(() => {
    firstRef.current?.focus()
  }, [])

  const row =
    'no-drag relative w-full px-3 py-1.5 text-left type-control transition-colors cursor-pointer text-[var(--color-text-secondary)] hover:bg-[var(--color-wash-1)] hover:text-[var(--color-text-primary)] focus:outline-none focus-visible:bg-[var(--color-wash-1)] focus-visible:text-[var(--color-text-primary)]'

  return menu.portal(
    <div
      ref={menu.menuRef}
      role="dialog"
      aria-label="You"
      data-testid="profile-popover"
      {...floatMaterial('menu')}
      className="no-drag w-[260px] max-w-[22rem] bg-[var(--color-bg)] border border-[var(--color-border)] [box-shadow:var(--shadow-3)] flex flex-col"
      style={menu.style}
    >
      <div className="px-3 pt-2.5 pb-2 border-b border-[var(--color-border)]" data-testid="profile-popover-who">
        {who.name ? (
          <div className="flex items-center gap-2 min-w-0">
            <span className="type-row font-medium text-[var(--color-text-primary)] truncate" data-testid="profile-popover-name">
              {who.name}
            </span>
            {who.role ? (
              <Tag tone="neutral" data-testid="profile-popover-role">
                {ROLE_WORD[who.role]}
              </Tag>
            ) : null}
          </div>
        ) : (
          <div className="type-row text-[var(--color-text-secondary)]">{who.failed ? 'You' : 'Loading…'}</div>
        )}
        <div className="type-hint text-[var(--color-text-muted)] truncate">on {server}</div>
      </div>
      <div {...MENU_LIST} className="flex flex-col py-1">
        <button
          ref={firstRef}
          type="button"
          data-k2-focus=""
          {...MENU_ROW}
          data-testid="profile-popover-profile"
          className={row}
          onClick={onOpenProfile}
        >
          Your profile on {server}
        </button>
        <button
          type="button"
          data-k2-focus=""
          {...MENU_ROW}
          data-testid="profile-popover-settings"
          className={row}
          onClick={onOpenSettings}
        >
          Settings…
        </button>
      </div>
    </div>,
  )
}
