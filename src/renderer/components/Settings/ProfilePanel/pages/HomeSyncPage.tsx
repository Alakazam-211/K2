// Profile panel → Across your servers → Home Sync: Settings' own Home Sync
// page, unchanged. It always reads this computer's server
// (`scopeForHost('local')`), whichever server the window is on.

import { HomesSyncSection } from '../../sections/HomesSyncSection'

export default function HomeSyncPage(): React.JSX.Element {
  return (
    <div data-testid="profile-panel-home-sync">
      <HomesSyncSection />
    </div>
  )
}
