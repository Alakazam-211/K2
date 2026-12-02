// The avatar and the profile panel, with the Settings split's local switch
// on (`k2.settings.profilePanel`, profile-panel-flag.ts). Off, the avatar
// opens the profile modal as it always has, and nothing here mounts.
//
// On, a click on the avatar opens the profile panel (Settings/ProfilePanel)
// straight on its Profile page: who you are on the window's server. There
// is no menu in between. The panel's foot ("Server settings for <server>")
// and the Settings tab open the cog.
//
// The avatar is also the panel's host for the rest of the app: a deep link,
// a search result or ⌘, asks for the panel (panel-open.ts), and this draws
// it. Esc, the × or a press outside closes it, and focus goes back to the
// avatar.

import { lazy, Suspense, useCallback, useEffect, useRef, useState } from 'react'
import { profilePanelOn } from '@/components/Settings/ProfilePanel/profile-panel-flag'
import {
  elementShown,
  OWN_PROFILE_PAGE,
  registerPanelHost,
  type PanelOpenRequest,
} from '@/components/Settings/ProfilePanel/panel-open'
import { installSettingsOpenRoute } from '@/components/Settings/settings-open-router'
import { useSettingsStore } from '@/stores/settings'
import { windowTopBarTarget } from './top-bar-scope'

const ProfilePanel = lazy(() => import('@/components/Settings/ProfilePanel/ProfilePanel'))

export interface ProfileMenu {
  /** The local switch, read now. */
  enabled(): boolean
  /** The panel is open. */
  shown: boolean
  /** Opens the panel on Profile, or closes it when it is open. */
  toggle(): void
  /** What to render beside the avatar button. */
  node: React.ReactNode
}

/** The avatar's own opens count down, so they never match a request from
 *  panel-open.ts (those count up). */
let avatarSeq = 0

/** The avatar's profile panel. */
export function useProfileMenu(buttonRef: React.RefObject<HTMLButtonElement | null>): ProfileMenu {
  const [open, setOpen] = useState(false)
  // Where the panel opens: the avatar's Profile, or a deep link's page.
  const [request, setRequest] = useState<PanelOpenRequest | null>(null)
  const openRef = useRef(open)
  openRef.current = open
  useEffect(() => {
    installSettingsOpenRoute()
    return registerPanelHost({
      isOpen: () => openRef.current,
      isShown: () => elementShown(buttonRef.current),
      open: (req) => {
        setRequest(req)
        setOpen(true)
      },
    })
  }, [buttonRef])
  const back = useCallback(() => {
    setOpen(false)
    setRequest(null)
    buttonRef.current?.focus()
  }, [buttonRef])
  const toServerSettings = useCallback(() => {
    setOpen(false)
    setRequest(null)
    useSettingsStore.getState().openSettings()
  }, [])

  const node = open ? (
    <Suspense fallback={null}>
      <ProfilePanel
        serverName={windowTopBarTarget().scope.label}
        onClose={back}
        onOpenServerSettings={toServerSettings}
        initialPage={request?.pageId}
        request={request}
      />
    </Suspense>
  ) : null

  return {
    enabled: profilePanelOn,
    shown: open,
    toggle: () => {
      if (openRef.current) {
        back()
        return
      }
      avatarSeq -= 1
      setRequest({ pageId: OWN_PROFILE_PAGE, seq: avatarSeq })
      setOpen(true)
    },
    node,
  }
}
