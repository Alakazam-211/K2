// Profile panel → This computer → Background: "Keep server running when the
// window is closed", always on this computer's own server, whichever server
// the window shows (sections/keep-running.ts). Desktop only.

import { KeepDaemonOnQuitRow } from '../../sections/GeneralSection'
import { SETTING_ROW_HINT, SettingsGroup } from '../../controls/SettingControls'

export const BACKGROUND_HINT = 'Your own server keeps running after you quit, so agents and others can still reach it.'

export default function BackgroundPage(): React.JSX.Element {
  return (
    <div className="w-full max-w-[52rem] space-y-6 pb-6" data-testid="panel-background">
      <header className="min-w-0">
        <h2 className="type-title text-[var(--color-text-primary)]">Background</h2>
        <p className={SETTING_ROW_HINT}>{BACKGROUND_HINT}</p>
      </header>
      <SettingsGroup card>
        <KeepDaemonOnQuitRow local />
      </SettingsGroup>
    </div>
  )
}
