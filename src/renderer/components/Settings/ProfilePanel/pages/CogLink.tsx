// A quiet link from a This computer page to the other half of its page in
// the Settings cog: it closes the panel and opens the cog on that page.

import { useSettingsStore, type SettingsSection } from '@/stores/settings'
import { useProfilePanel } from '../profile-panel-context'

export function CogLink({ section, children }: { section: SettingsSection; children: React.ReactNode }): React.JSX.Element {
  const { openServerSettings } = useProfilePanel()
  return (
    <button
      type="button"
      data-cog-link={section}
      onClick={() => {
        useSettingsStore.getState().setSection(section)
        openServerSettings()
      }}
      className="flex items-center gap-2 text-left type-hint text-[var(--color-text-secondary)] hover:text-[var(--color-text-primary)] no-drag cursor-pointer"
    >
      <span>{children}</span>
      <span aria-hidden="true">→</span>
    </button>
  )
}
