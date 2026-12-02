// Profile panel → Client Preferences → Gardens: Settings → Gardens, whole. Its
// reads always go to this computer's own server. Like Settings, it reads the
// Gardens list and the access switch once per open.

import { useEffect } from 'react'
import { zenAvailable } from '@/lib/zen/zen-platform'
import { loadZenSettings } from '@/lib/zen/zen-settings'
import { loadGardenAccessSwitch } from '@/lib/zen/garden-access-api'
import { ZenGardensSection } from '../../sections/ZenGardensSection'

export default function GardensPage(): React.JSX.Element {
  useEffect(() => {
    if (!zenAvailable()) return
    void loadZenSettings()
    void loadGardenAccessSwitch()
  }, [])
  return <ZenGardensSection />
}
