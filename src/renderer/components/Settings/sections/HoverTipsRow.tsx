// Settings → General → This computer → "Show hover tips": on by default.
// Off hides the small notes that appear when the pointer rests on a button
// or a name (lib/tip.ts). Per client (localStorage,
// `stores/hover-tips`), not a daemon setting.

import { Toggle } from '@/components/ui'
import { PRODUCT_NAME } from '@/lib/brand'
import { readShowHoverTips, useHoverTipsStore } from '@/stores/hover-tips'
import { SETTING_ROW_HINT, SETTING_ROW_LABEL, SaveError, SaveNote, SettingSwitchRow, useSaveStatus } from '../controls/SettingControls'

export const HOVER_TIPS_LABEL = 'Show hover tips'

export function HoverTipsRow(): React.JSX.Element {
  const shown = useHoverTipsStore((s) => s.shown)
  const setShown = useHoverTipsStore((s) => s.setShown)
  const save = useSaveStatus()
  const flip = (next: boolean): void => {
    setShown(next)
    // Read back: blocked storage keeps it for this window only.
    if (readShowHoverTips() === next) save.saved()
    else save.failed(`this computer's storage is blocked, so it lasts until ${PRODUCT_NAME} closes`)
  }
  return (
    <SettingSwitchRow
      settingId="general.hover-tips"
      control={
        <>
          <SaveNote state={save.state} />
          <Toggle checked={shown} onChange={flip} aria-label={HOVER_TIPS_LABEL} />
        </>
      }
    >
      <div className={SETTING_ROW_LABEL}>{HOVER_TIPS_LABEL}</div>
      <div className={SETTING_ROW_HINT}>
        The notes that appear when you rest the pointer on a button or a name. Off, they stay hidden; screen readers still read every button.
      </div>
      <SaveError state={save.state} />
    </SettingSwitchRow>
  )
}
