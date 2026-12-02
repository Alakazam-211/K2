// The profile panel: who you are on the window's server, what is yours
// across servers, and what is kept on this computer. The avatar opens it on
// Profile (TopBar/profile-panel-host.tsx). A large overlay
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
// - A deep link, a search result or ⌘, opens it at a page (and row):
//   `request`, from panel-open.ts. ⌘F searches both halves of Settings.
// - In a narrow window it fills the window under the top bar: the nav is a
//   list, and a row drills in with "‹ Your settings" (settings-drill.tsx).
//   Esc goes back to the list first.

import { Suspense, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react'
import { createPortal } from 'react-dom'
import { DialogCloseButton, DialogScrim, Surface, useDialogCancel } from '@/components/ui'
import { floatMaterial } from '@/components/ui/float-material'
import { mediumMotionTiming } from '@/lib/motion-timing'
import { REDUCED_MOTION_QUERY, zenMediaMatches } from '@/lib/zen/zen-theme'
import { TOPBAR_HEIGHT_CSS } from '@shared/constants'
import { SectionErrorBoundary } from '../SectionErrorBoundary'
import { SettingsLoadState } from '../controls/SettingControls'
import { revealSetting } from '../settings-reveal'
import type { SettingEntry } from '../searchManifest'
import { DrillBackBar, DrillChevron, drillRowClass, useSettingsDrill } from '../settings-drill'
import { ProfilePanelContext, type ProfilePanelActions } from './profile-panel-context'
import { FOCUSABLE, focusablesIn, useCloseWhenSettingsOpens, useDialogsOver } from './panel-layers'
import { profilePanelNav } from './profile-panel-pages'
import type { ProfilePanelPage } from './profile-panel-types'
import type { PanelOpenRequest } from './panel-open'
import { usePanelSearch } from './PanelSearch'

export interface ProfilePanelProps {
  /** The window's own server, by name. */
  serverName: string
  onClose(): void
  /** Close and open today's Settings. */
  onOpenServerSettings(): void
  /** The page to open on (default: the first, Profile). */
  initialPage?: string
  /** A deep link, search result or ⌘, (panel-open.ts): open at its page and
   *  bring its row into view, now and on each new request. */
  request?: PanelOpenRequest | null
}

/** Where focus rests in the panel: the back button on a drilled-in page,
 *  else the open page's nav row. */
function restingFocus(dialog: HTMLElement | null): HTMLElement | null {
  if (!dialog) return null
  return (
    dialog.querySelector<HTMLElement>('[data-drill-back]') ??
    dialog.querySelector<HTMLElement>('[data-profile-nav][aria-current="page"]')
  )
}

export default function ProfilePanel({
  serverName,
  onClose,
  onOpenServerSettings,
  initialPage,
  request = null,
}: ProfilePanelProps): React.JSX.Element {
  const nav = useMemo(() => profilePanelNav(), [])
  const pages = useMemo(() => nav.flatMap((g) => g.pages), [nav])
  const [pageId, setPageId] = useState(() => pages.find((p) => p.id === initialPage)?.id ?? pages[0]?.id ?? null)
  const page = pages.find((p) => p.id === pageId) ?? null
  const dialogRef = useRef<HTMLDivElement>(null)
  // Narrow: the avatar and a deep link open on their page; ⌘, on the list.
  const drill = useSettingsDrill(true, dialogRef, () => '[data-profile-nav][aria-current="page"]', Boolean(initialPage))
  const homeFocus = useCallback(() => restingFocus(dialogRef.current), [])
  // A dialog over the panel (a page's confirm) owns Esc and presses until it
  // closes: the panel leaves the cancel stack meanwhile.
  const layers = useDialogsOver(dialogRef, homeFocus)
  const cancel = useDialogCancel(layers.over ? undefined : onClose, false, { escape: drill.escape })
  const topLayer = layers.top
  useCloseWhenSettingsOpens(onClose)

  const actions = useMemo<ProfilePanelActions>(
    () => ({ serverName, close: onClose, openServerSettings: onOpenServerSettings }),
    [serverName, onClose, onOpenServerSettings],
  )

  const pick = (id: string): void => {
    setPageId(id)
    drill.open()
  }

  // Open at a page (and row): a request, or a search result.
  const goTo = useCallback(
    (id: string | undefined, rowId: string | undefined) => {
      if (id && pages.some((p) => p.id === id)) {
        setPageId(id)
        drill.open()
      }
      if (rowId) revealSetting(rowId)
    },
    [pages, drill],
  )
  const handled = useRef<number | null>(null)
  useEffect(() => {
    if (!request || handled.current === request.seq) return
    handled.current = request.seq
    goTo(request.pageId, request.rowId)
  }, [request, goTo])

  // ⌘F: a panel result moves here; a server's own result closes the panel
  // and the cog opens at it.
  const search = usePanelSearch(layers.over, (entry: SettingEntry) => goTo(entry.panelPage, entry.id), onClose)

  // In: focus the open page's nav row (or, opened on a page in a narrow
  // window, the back button), and fade in (opacity only). No `fill`, so
  // nothing is left held after it ends.
  useLayoutEffect(() => {
    const dialog = dialogRef.current
    if (!dialog) return
    const current = restingFocus(dialog)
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

  const narrow = drill.narrow
  // Wide: centred, up to 1040 × 704. Narrow: the window under the top bar.
  const box: React.CSSProperties = narrow
    ? {
        top: `calc(${TOPBAR_HEIGHT_CSS} + var(--inset-window) + var(--gap-pane))`,
        left: 'var(--inset-window)',
        right: 'var(--inset-window)',
        bottom: 'var(--inset-window)',
      }
    : {
        top: '50%',
        left: '50%',
        transform: 'translate(-50%, -50%)',
        // In the window at any app zoom (globals.css --k2-vw / --k2-vh).
        width: 'min(1040px, calc(var(--k2-vw) - 64px))',
        height: 'min(704px, calc(var(--k2-vh) - 64px))',
      }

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
        data-narrow={narrow || undefined}
        data-drilled={drill.drilled || undefined}
        style={{
          position: 'fixed',
          ...box,
          // Under the app's dialogs (panel-layers.ts).
          zIndex: layers.z,
          display: 'flex',
          overflow: 'hidden',
          // Glass sets the nav tile on the panel's own ground; 0 in Terminal.
          padding: 'var(--gap-pane)',
        }}
        {...cancel}
      >
        <ProfilePanelContext.Provider value={actions}>
          <div data-settings-shell="" className={`flex ${narrow ? 'flex-col' : ''} flex-1 w-full min-h-0`}>
            <div
              data-material="tile"
              data-clip=""
              data-drill-pane="list"
              className={`${narrow ? (drill.drilled ? 'hidden' : 'flex flex-1 w-full') : 'flex w-48 border-r border-[var(--color-border)]'} flex-shrink-0 bg-[var(--color-bg-surface)] flex-col min-h-0`}
            >
              <div className={`flex items-center justify-between gap-2 px-4 ${narrow ? 'py-3.5' : 'py-3'} border-b border-[var(--color-border)] flex-shrink-0`}>
                <span
                  className={
                    narrow
                      ? 'type-heading text-[var(--color-text-primary)]'
                      : 'type-name text-[var(--color-text-secondary)] uppercase tracking-wider'
                  }
                >
                  Your settings
                </span>
                <button
                  type="button"
                  data-testid="profile-panel-search-open"
                  onClick={search.open}
                  aria-label="Search settings"
                  title="Search settings (⌘F)"
                  className={`flex items-center justify-center w-5 h-5 text-[var(--color-text-muted)] hover:text-[var(--color-text-primary)] transition-colors cursor-pointer no-drag ${narrow ? 'mr-9' : ''}`}
                >
                  <svg className="w-3.5 h-3.5" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth={2} strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                    <circle cx="11" cy="11" r="8" />
                    <line x1="21" y1="21" x2="16.65" y2="16.65" />
                  </svg>
                </button>
              </div>
              <nav aria-label="Your settings" className="settings-nav-scroll flex-1 py-1 overflow-y-scroll overflow-x-hidden">
                {nav.map((group) => (
                  <div key={group.id} data-profile-group={group.id} className="mt-2 first:mt-0">
                    <div className={`px-4 ${narrow ? 'pt-3' : 'pt-2'} pb-1 type-section uppercase tracking-wider text-[var(--color-text-muted)]`}>
                      {group.title}
                    </div>
                    {group.hint ? (
                      <div data-profile-group-hint="" className="px-4 pb-1 type-hint text-[var(--color-text-muted)]">
                        {group.hint}
                      </div>
                    ) : null}
                    {group.pages.map((p) => (
                      <PanelNavButton key={p.id} page={p} active={p.id === pageId} narrow={narrow} onClick={() => pick(p.id)} />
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
            <div
              data-material="tile"
              data-drill-pane="page"
              data-profile-page={pageId ?? ''}
              className={`${narrow && !drill.drilled ? 'hidden' : 'flex'} flex-col flex-1 min-w-0 min-h-0 relative overflow-hidden`}
            >
              {drill.drilled && page ? <DrillBackBar backLabel="Your settings" title={page.label} onBack={drill.back} closeRoom /> : null}
              <div className="flex-1 min-h-0 relative">{page ? <PageBody page={page} /> : null}</div>
            </div>
          </div>
        </ProfilePanelContext.Provider>
        <DialogCloseButton placement="corner" onClick={onClose} data-testid="profile-panel-close" />
      </Surface>
      {search.node}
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

/** Settings' own nav row (Settings.tsx SettingsNavButton), for a panel page.
 *  Narrow: the list's larger row, with a chevron. */
function PanelNavButton({
  page,
  active,
  narrow,
  onClick,
}: {
  page: ProfilePanelPage
  active: boolean
  narrow: boolean
  onClick: () => void
}): React.JSX.Element {
  return (
    <button
      type="button"
      data-profile-nav={page.id}
      aria-current={active ? 'page' : undefined}
      data-k2-chamfer="control"
      onClick={onClick}
      className={`ml-1.5 w-[calc(100%-6px)] border-transparent rounded-[var(--radius-selector)] text-left flex items-center justify-between pl-[22px] pr-2.5 ${drillRowClass(narrow)} no-drag cursor-pointer transition-colors ${
        active && !narrow
          ? 'bg-[var(--color-bg-elevated)] text-[var(--color-text-primary)]'
          : `${narrow ? 'text-[var(--color-text-primary)]' : 'text-[var(--color-text-secondary)]'} hover:text-[var(--color-text-primary)] hover:bg-[var(--color-bg-elevated)]`
      }`}
    >
      <span>{page.label}</span>
      {page.useBadge ? <NavBadge id={page.id} useCount={page.useBadge} /> : null}
      {narrow ? <DrillChevron /> : null}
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
