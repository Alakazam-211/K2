// Profile panel → Home Server, the page the avatar opens on: which server
// is your home, and your profile there (pages/HomeServerPage). Your rows on
// each server, password and phones included, are on Server Profiles.

import HomeServerPage from './HomeServerPage'

export default function OwnProfilePage(): React.JSX.Element {
  return (
    <div data-testid="profile-panel-own">
      <HomeServerPage />
    </div>
  )
}
