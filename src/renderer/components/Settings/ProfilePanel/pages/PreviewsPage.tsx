// Profile panel → This computer → Previews: Settings → Multiplayer's
// preview switches, kept on this computer. The live views' switches show to
// whoever can change the server's multiplayer, as they do in the cog.

import { MultiplayerSection } from '../../sections/MultiplayerSection'

export default function PreviewsPage(): React.JSX.Element {
  return <MultiplayerSection only="local" />
}
