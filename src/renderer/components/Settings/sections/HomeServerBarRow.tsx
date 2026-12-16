// Settings → General → Troubleshooting → "Home and Server top bar": the
// Home | Server bar (stores/nav-mode.ts), on by default. Off puts the
// earlier top bar back on this computer. Per computer (`k2.nav.homeServer`,
// '0' when off), not a daemon setting. Shown only where the bar can apply:
// a window that shows pages in the desktop app (not the hosted web client,
// not a Focus or ticket window).

import { Toggle } from '@/components/ui'
import { NAV_HOME_SERVER_KEY, useHomeServerNavSwitch } from '@/stores/nav-mode'
import { zenAvailable } from '@/lib/zen/zen-platform'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveError, SaveNote, SettingSwitchRow, useSaveStatus } from '../controls/SettingControls'
import { PRODUCT_NAME } from '@/lib/brand'

export const HOME_SERVER_BAR_LABEL = 'Home and Server top bar'

/** Did this computer's storage keep the choice? (Blocked storage keeps it
 *  for this window only.) */
function stored(on: boolean): boolean {
  try {
    const v = window.localStorage.getItem(NAV_HOME_SERVER_KEY)
    return on ? v === null || v === '1' : v === '0'
  } catch {
    return false
  }
}

export function HomeServerBarRow(): React.JSX.Element | null {
  const [on, setOn] = useHomeServerNavSwitch()
  const save = useSaveStatus()
  if (!zenAvailable()) return null
  const flip = (next: boolean): void => {
    setOn(next)
    if (stored(next)) save.saved()
    else save.failed(`this computer's storage is blocked, so it lasts until ${PRODUCT_NAME} closes`)
  }
  return (
    <SettingSwitchRow
      settingId="general.home-server-bar"
      control={
        <>
          <SaveNote state={save.state} />
          <Toggle checked={on} onChange={flip} aria-label={HOME_SERVER_BAR_LABEL} />
        </>
      }
    >
      <div className={SETTING_ROW_LABEL}>{HOME_SERVER_BAR_LABEL}</div>
      <div className={SETTING_ROW_HINT}>
        Home (your chats, projects and tickets on every server) and Server, with a switch at the left of the bar. Off: the earlier top bar.
      </div>
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}
