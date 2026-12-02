// Profile panel → Profile: who you are on the window's server. The Your
// profile page (sections/YourProfileSection), unchanged: the profile modal's
// own rows in page mode, each with its own confirm and route.

import { YourProfilePage } from '../../sections/YourProfileSection'

export default function OwnProfilePage(): React.JSX.Element {
  return (
    <div data-testid="profile-panel-own">
      <YourProfilePage />
    </div>
  )
}
