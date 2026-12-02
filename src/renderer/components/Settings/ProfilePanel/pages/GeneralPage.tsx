// Profile panel → This computer → General: the app's version, updates and
// the command line, and the This computer card. Settings → General's own
// page, its local half (it owns its padding and scrolling).

import { GeneralSection } from '../../sections/GeneralSection'

export default function GeneralPage(): React.JSX.Element {
  return <GeneralSection only="local" />
}
