// The avatar and the profile panel, with the Settings split's local switch
// on (`k2.settings.profilePanel`, profile-panel-flag.ts). Off, the avatar
// opens the profile modal as it always has, and nothing here mounts.
//
// On, a click on the avatar opens the profile panel (Settings/ProfilePanel)
// straight on its Profile page: who you are on the window's server. There
// is no menu in between. The panel's foot ("Settings for <server>")
// and the Settings tab open the cog.
//
// The avatar is also the panel's host for the rest of the app: a deep link,
// a search result or ⌘, asks for the panel (panel-open.ts), and this draws
// it. Esc, the ×, a press outside or the avatar again closes it, and focus
// goes back where it was before it opened (a message box, with its caret),
// or to the avatar when that's gone.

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
import { rememberFocus, type FocusReturn } from '@/lib/focus-return'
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
  // Where focus was before the panel opened, to put it back on close
  // (focus-return.ts). A press on the avatar can move focus to it before
  // its click, so the press reads it first.
  const returnTo = useRef<FocusReturn | null>(null)
  const pressed = useRef<{ at: number; focus: FocusReturn | null } | null>(null)
  const remember = useCallback(() => {
    if (openRef.current) return
    const press = pressed.current
    pressed.current = null
    returnTo.current = press && Date.now() - press.at < 2000 ? press.focus : rememberFocus()
  }, [])
  useEffect(() => {
    const onPress = (e: PointerEvent): void => {
      const button = buttonRef.current
      if (openRef.current || !button || !(e.target instanceof Node) || !button.contains(e.target)) return
      pressed.current = { at: Date.now(), focus: rememberFocus() }
    }
    document.addEventListener('pointerdown', onPress, true)
    return () => document.removeEventListener('pointerdown', onPress, true)
  }, [buttonRef])
  useEffect(() => {
    installSettingsOpenRoute()
    return registerPanelHost({
      isOpen: () => openRef.current,
      isShown: () => elementShown(buttonRef.current),
      open: (req) => {
        remember()
        setRequest(req)
        setOpen(true)
      },
    })
  }, [buttonRef, remember])
  const back = useCallback(() => {
    setOpen(false)
    setRequest(null)
    const to = returnTo.current
    returnTo.current = null
    if (!to?.restore()) buttonRef.current?.focus()
  }, [buttonRef])
  const toServerSettings = useCallback(() => {
    setOpen(false)
    setRequest(null)
    returnTo.current = null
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
      remember()
      avatarSeq -= 1
      setRequest({ pageId: OWN_PROFILE_PAGE, seq: avatarSeq })
      setOpen(true)
    },
    node,
  }
}
