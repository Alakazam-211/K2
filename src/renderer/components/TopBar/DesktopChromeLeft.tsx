import TrafficLightSpacer from './TrafficLightSpacer'
import LinuxStoplights from './LinuxStoplights'
import TopBarMerge from './TopBarMerge'
import { getDesktopChrome } from '@/lib/desktop-chrome'
import { useHomeServerNav } from '@/stores/nav-mode'

/**
 * Left chrome: macOS traffic-light spacer, or Linux square stoplights.
 * Do not turn the spacer on for Linux — this returns only the spacer
 * when that flag is set, which would be an empty gap. The logo, not
 * this slot, opens the Win/Linux menu.
 *
 * With the Home | Server bar's switch on, the bar's merged glass layer
 * comes first (TopBarMerge): this is the first thing in every bar's left
 * cluster, so the bar's glass pieces all paint over it.
 */
export default function DesktopChromeLeft(): React.JSX.Element | null {
  const merge = useHomeServerNav()
  const chrome = getDesktopChrome()
  const own = chrome.trafficLightSpacer ? <TrafficLightSpacer /> : chrome.linuxStoplights ? <LinuxStoplights /> : null
  if (!merge) return own
  return (
    <>
      <TopBarMerge />
      {own}
    </>
  )
}
