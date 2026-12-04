import { useEffect, useRef, useState } from 'react'
import { openUrl } from '@tauri-apps/plugin-opener'
import { desktopOsFromNavigator, logoOpensAppMenu, showsK2Mark, type DesktopOs } from '@/lib/desktop-chrome'
import { isWebClient } from '@/lib/is-web'
import AppMenuPanel from './AppMenuPanel'
import { DASHBOARD_URL } from '@/lib/hosts'
import { PRODUCT_NAME } from '@/lib/brand'
import { APP_LOGO } from '@/lib/app-logo'
import { useTip } from '@/lib/tip'

/**
 * 16×16 app mark (the brand's logo, else K2's: lib/app-logo). Hosted web opens the dashboard.
 * Windows and Linux open the app menu from this icon (the relative
 * parent), not from a separate Menu button in the left slot.
 * macOS desktop draws nothing: the system menu bar has the app menu, and
 * every top bar's flex gap closes up so the page tabs follow the lights.
 */
export default function K2MarkButton(): React.JSX.Element | null {
  const os = desktopOsFromNavigator(typeof navigator === 'undefined' ? null : navigator)
  if (!showsK2Mark(isWebClient(), os)) return null
  return <K2Mark os={os} />
}

function K2Mark({ os }: { os: DesktopOs }): React.JSX.Element {
  const tip = useTip()
  const opensMenu = logoOpensAppMenu(isWebClient(), os)
  const [open, setOpen] = useState(false)
  const rootRef = useRef<HTMLDivElement>(null)

  useEffect(() => {
    if (!opensMenu || !open) return
    const onDown = (e: MouseEvent): void => {
      if (rootRef.current && !rootRef.current.contains(e.target as Node)) setOpen(false)
    }
    const onKey = (e: KeyboardEvent): void => {
      if (e.key === 'Escape') {
        e.stopPropagation()
        setOpen(false)
      }
    }
    document.addEventListener('mousedown', onDown)
    window.addEventListener('keydown', onKey, true)
    return () => {
      document.removeEventListener('mousedown', onDown)
      window.removeEventListener('keydown', onKey, true)
    }
  }, [open, opensMenu])

  // A brand with no dashboard (links.dashboard "") on hosted web: the logo
  // alone, linking nowhere.
  if (!opensMenu && !DASHBOARD_URL) {
    return (
      <div className="relative flex h-4 w-4 flex-shrink-0 items-center justify-center no-drag" title={tip(PRODUCT_NAME)}>
        <img src={APP_LOGO} alt={PRODUCT_NAME} className="h-4 w-4" />
      </div>
    )
  }

  return (
    <div ref={rootRef} className="relative flex-shrink-0 no-drag">
      <button
        type="button"
        onClick={() => {
          if (opensMenu) {
            setOpen((o) => !o)
            return
          }
          void openUrl(DASHBOARD_URL)
        }}
        className="no-drag flex h-4 w-4 items-center justify-center p-0 flex-shrink-0"
        style={{ WebkitAppRegion: 'no-drag' } as React.CSSProperties}
        aria-haspopup={opensMenu ? 'menu' : undefined}
        aria-expanded={opensMenu ? open : undefined}
        title={tip(opensMenu ? 'Menu' : `${PRODUCT_NAME} dashboard`)}
        aria-label={opensMenu ? 'Menu' : `Open the ${PRODUCT_NAME} dashboard`}
      >
        <img src={APP_LOGO} alt="" className="h-4 w-4" />
      </button>
      {opensMenu && open && <AppMenuPanel onClose={() => setOpen(false)} />}
    </div>
  )
}
