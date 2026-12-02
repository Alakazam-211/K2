// Profile panel → Client Preferences → Voice: Settings → Voice, whole (this
// computer's voice prefs), then Voice Rooms' Join muted, which is this
// computer's too (the cog's Voice Rooms leaves it out with the switch on).

import { VoiceSection } from '../../sections/VoiceSection'
import { JoinMutedRow } from '../../sections/JoinMutedRow'

export default function VoicePage(): React.JSX.Element {
  return (
    <div className="space-y-6">
      <VoiceSection />
      <JoinMutedRow />
    </div>
  )
}
