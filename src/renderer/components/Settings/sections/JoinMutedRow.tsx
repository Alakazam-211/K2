// "Join with my microphone off": this computer's own call preference
// (`k2.voice.prefs.v1`, stores/voice.ts), the same on every server. Settings
// → Voice Rooms shows it; with the Settings split's switch on it is the
// profile panel's, on its Voice page, instead.

import { Toggle } from '@/components/ui'
import { useVoice, voice } from '@/stores/voice'
import { SETTING_ROW_HINT, SettingsGroup, SettingSwitchRow } from '../controls/SettingControls'

export function JoinMutedRow(): React.JSX.Element {
  const joinMuted = useVoice((s) => s.prefs.joinMuted)
  return (
    <SettingsGroup title="On this computer" card settingId="voice-rooms.join-muted">
      <SettingSwitchRow
        control={
          <Toggle
            data-testid="voice-join-muted"
            aria-label="Join with my microphone off"
            checked={joinMuted}
            onChange={(on) => voice.setPrefs({ joinMuted: on })}
          />
        }
      >
        <div className="type-row text-[var(--color-text-primary)]">Join with my microphone off</div>
        <div className={SETTING_ROW_HINT}>Every call you join from this computer starts muted. Unmute any time in the call.</div>
      </SettingSwitchRow>
    </SettingsGroup>
  )
}
