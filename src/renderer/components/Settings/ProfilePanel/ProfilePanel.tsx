// The profile panel: what is yours across servers and what is kept on this
// computer, opened from the avatar's popover ("Settings…"). A large overlay
// in today's Settings shell: the same nav tile, row metrics and content
// area, with the pages from profile-panel-pages.ts.
//
// - Focus stays inside it (Tab wraps). Esc, the × and a press outside
//   close it; the caller puts focus back on the avatar.
// - The app's dialogs (its confirm, the vault's) open over it and take Esc,
//   Tab and presses while they are open; then focus comes back here
//   (panel-layers.ts). Opening the server's Settings from a page closes it.
// - It fades in (opacity only), and not at all with reduced motion.
// - Its foot links to the window's server's own Settings (the cog).

import { Suspense, useCallback, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { DialogCloseButton, DialogScrim, Surface, useDialogCancel } from '@/components/ui'
import { floatMaterial } from '@/components/ui/float-material'
import { mediumMotionTiming } from '@/lib/motion-timing'
import { REDUCED_MOTION_QUERY, zenMediaMatches } from '@/lib/zen/zen-theme'
import { SectionErrorBoundary } from '../SectionErrorBoundary'
import { SettingsLoadState } from '../controls/SettingControls'
import { ProfilePanelContext, type ProfilePanelActions } from './profile-panel-context'
import { FOCUSABLE, focusablesIn, useCloseWhenSettingsOpens, useDialogsOver } from './panel-layers'
import { profilePanelNav } from './profile-panel-pages'
import type { ProfilePanelPage } from './profile-panel-types'

export interface ProfilePanelProps {
  /** The window's own server, by name. */
  serverName: string
  onClose(): void
  /** Close and open today's Settings. */
  onOpenServerSettings(): void
  /** Close and open your profile on the window's server. */
  onOpenOwnProfile(): void
  /** The page to open on (default: the first). */
  initialPage?: string
}

export default function ProfilePanel({
  serverName,
  onClose,
  onOpenServerSettings,
  onOpenOwnProfile,
  initialPage,
}: ProfilePanelProps): React.JSX.Element {
  const nav = useMemo(() => profilePanelNav(), [])
  const pages = useMemo(() => nav.flatMap((g) => g.pages), [nav])
  const [pageId, setPageId] = useState(() => pages.find((p) => p.id === initialPage)?.id ?? pages[0]?.id ?? null)
  const page = pages.find((p) => p.id === pageId) ?? null
  const dialogRef = useRef<HTMLDivElement>(null)
  const homeFocus = useCallback(
    () => dialogRef.current?.querySelector<HTMLElement>('[data-profile-nav][aria-current="page"]') ?? null,
    [],
  )
  // A dialog over the panel (a page's confirm) owns Esc and presses until it
  // closes: the panel leaves the cancel stack meanwhile.
  const layers = useDialogsOver(dialogRef, homeFocus)
  const cancel = useDialogCancel(layers.over ? undefined : onClose)
  const topLayer = layers.top
  useCloseWhenSettingsOpens(onClose)

  const actions = useMemo<ProfilePanelActions>(
    () => ({ serverName, close: onClose, openServerSettings: onOpenServerSettings, openOwnProfile: onOpenOwnProfile }),
    [serverName, onClose, onOpenServerSettings, onOpenOwnProfile],
  )

  // In: focus the open page's nav row, and fade in (opacity only). No
  // `fill`, so nothing is left held after it ends.
  useLayoutEffect(() => {
    const dialog = dialogRef.current
    if (!dialog) return
    const current = dialog.querySelector<HTMLElement>('[data-profile-nav][aria-current="page"]')
    ;(current ?? dialog.querySelector<HTMLElement>(FOCUSABLE))?.focus()
    if (zenMediaMatches(REDUCED_MOTION_QUERY) || typeof dialog.animate !== 'function') return
    const anim = dialog.animate([{ opacity: 0 }, { opacity: 1 }], mediumMotionTiming())
    return () => anim.cancel()
  }, [])

  // Tab wraps inside the panel (the profile modal's trap), or inside the
  // dialog open over it while there is one.
  useLayoutEffect(() => {
    const onKey = (e: KeyboardEvent): void => {
      if (e.key !== 'Tab') return
      const dialog = dialogRef.current
      if (!dialog) return
      const box = topLayer() ?? dialog
      const items = focusablesIn(box)
      if (items.length === 0) return
      const first = items[0]
      const last = items[items.length - 1]
      const active = document.activeElement
      const inside = active instanceof Node && box.contains(active)
      if (e.shiftKey && (active === first || !inside)) {
        e.preventDefault()
        last.focus()
      } else if (!e.shiftKey && (active === last || !inside)) {
        e.preventDefault()
        first.focus()
      }
    }
    window.addEventListener('keydown', onKey, true)
    return () => window.removeEventListener('keydown', onKey, true)
  }, [topLayer])

  return createPortal(
    <>
      <DialogScrim data-testid="profile-panel-scrim" zIndex={layers.z - 1} data-profile-panel-layer="" />
      <Surface
        ref={dialogRef}
        role2="solid"
        {...floatMaterial('dialog')}
        elevation={5}
        chamfer
        className="no-drag"
        role="dialog"
        aria-modal="true"
        aria-label="Your settings"
        data-testid="profile-panel"
        data-profile-panel-layer=""
        style={{
          position: 'fixed',
          top: '50%',
          left: '50%',
          transform: 'translate(-50%, -50%)',
          // Under the app's dialogs (panel-layers.ts).
          zIndex: layers.z,
          // In the window at any app zoom (globals.css --k2-vw / --k2-vh).
          width: 'min(1040px, calc(var(--k2-vw) - 64px))',
          height: 'min(704px, calc(var(--k2-vh) - 64px))',
          display: 'flex',
          overflow: 'hidden',
          // Glass sets the nav tile on the panel's own ground; 0 in Terminal.
          padding: 'var(--gap-pane)',
        }}
        {...cancel}
      >
        <ProfilePanelContext.Provider value={actions}>
          <div data-settings-shell="" className="flex flex-1 w-full min-h-0">
            <div
              data-material="tile"
              data-clip=""
              className="w-48 flex-shrink-0 border-r border-[var(--color-border)] bg-[var(--color-bg-surface)] flex flex-col min-h-0"
            >
              <div className="flex items-center px-4 py-3 border-b border-[var(--color-border)] flex-shrink-0">
                <span className="type-name text-[var(--color-text-secondary)] uppercase tracking-wider">Your settings</span>
              </div>
              <nav aria-label="Your settings" className="settings-nav-scroll flex-1 py-1 overflow-y-scroll overflow-x-hidden">
                {nav.map((group) => (
                  <div key={group.id} data-profile-group={group.id} className="mt-2 first:mt-0">
                    <div className="px-4 pt-2 pb-1 type-section uppercase tracking-wider text-[var(--color-text-muted)]">
                      {group.title}
                    </div>
                    {group.pages.map((p) => (
                      <PanelNavButton key={p.id} page={p} active={p.id === pageId} onClick={() => setPageId(p.id)} />
                    ))}
                  </div>
                ))}
              </nav>
              <div className="px-4 py-3 border-t border-[var(--color-border)] flex-shrink-0">
                <button
                  type="button"
                  data-testid="profile-panel-server-settings"
                  onClick={onOpenServerSettings}
                  className="w-full flex items-center gap-2 text-left type-hint text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] no-drag cursor-pointer"
                >
                  <span className="flex-1 min-w-0">
                    Server settings for <span className="text-[var(--color-text-primary)]">{serverName}</span>
                  </span>
                  <span aria-hidden="true">→</span>
                </button>
              </div>
            </div>
            <div data-material="tile" data-profile-page={pageId ?? ''} className="flex-1 min-w-0 min-h-0 relative overflow-hidden">
              {page ? <PageBody page={page} /> : null}
            </div>
          </div>
        </ProfilePanelContext.Provider>
        <DialogCloseButton placement="corner" onClick={onClose} data-testid="profile-panel-close" />
      </Surface>
    </>,
    document.body,
  )
}

function PageBody({ page }: { page: ProfilePanelPage }): React.JSX.Element {
  const Page = page.page
  const body = (
    <SectionErrorBoundary>
      <Suspense fallback={<SettingsLoadState kind="loading" title="Loading…" />}>
        <Page />
      </Suspense>
    </SectionErrorBoundary>
  )
  if (page.layout === 'fill') return <div className="h-full min-h-0 flex flex-col">{body}</div>
  return (
    <div className="h-full min-h-0 overflow-y-auto p-6">
      <div className="max-w-[52rem]">{body}</div>
    </div>
  )
}

/** Settings' own nav row (Settings.tsx SettingsNavButton), for a panel page. */
function PanelNavButton({
  page,
  active,
  onClick,
}: {
  page: ProfilePanelPage
  active: boolean
  onClick: () => void
}): React.JSX.Element {
  return (
    <button
      type="button"
      data-profile-nav={page.id}
      aria-current={active ? 'page' : undefined}
      data-k2-chamfer="control"
      onClick={onClick}
      className={`ml-1.5 w-[calc(100%-6px)] border-transparent rounded-[var(--radius-selector)] text-left flex items-center justify-between pl-[22px] pr-2.5 py-1.5 type-control no-drag cursor-pointer transition-colors ${
        active
          ? 'bg-[var(--color-bg-elevated)] text-[var(--color-text-primary)]'
          : 'text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] hover:bg-[var(--color-bg-elevated)]'
      }`}
    >
      <span>{page.label}</span>
      {page.useBadge ? <NavBadge id={page.id} useCount={page.useBadge} /> : null}
    </button>
  )
}

function NavBadge({ id, useCount }: { id: string; useCount: () => number }): React.JSX.Element | null {
  const count = useCount()
  if (!count || count <= 0) return null
  return (
    <span
      data-profile-badge={id}
      aria-label={`${count} waiting`}
      className="ml-auto min-w-[16px] text-center type-badge px-1 py-0.5 rounded-[var(--radius-badge)] bg-[var(--color-accent-fill)] text-[var(--color-on-accent)]"
    >
      {count > 99 ? '99+' : count}
    </span>
  )
}
