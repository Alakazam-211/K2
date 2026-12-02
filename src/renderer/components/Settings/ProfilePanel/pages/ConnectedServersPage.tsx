// Profile panel → Across your servers → Connected Servers: the servers
// saved on this computer (its address book: connect-hosts.json, the
// keychain), with Settings' own rows, add and edit dialog, and Remove
// (which asks first). The window's server's paired servers and their agents
// stay in that server's Settings.
//
// The list is managed while the window is on this computer, as in Settings
// today; on another server the page says how to get back to it.

import { useConnectHostStore } from '@/stores/connect-host'
import { PRODUCT_NAME } from '@/lib/brand'
import { ConnectionsSection } from '../../sections/ConnectionsSection'
import { SETTING_ROW_HINT, SettingsLoadState } from '../../controls/SettingControls'

export default function ConnectedServersPage(): React.JSX.Element {
  const onThisComputer = useConnectHostStore((s) => s.activeHost === 'local')
  return (
    <div data-testid="profile-panel-connected-servers">
      <header className="pb-5">
        <h2 className="type-title text-[var(--color-text-primary)]">Connected Servers</h2>
        <p className={SETTING_ROW_HINT}>The {PRODUCT_NAME} servers you use, saved on this computer.</p>
      </header>
      {onThisComputer ? (
        <ConnectionsSection part="saved-list" />
      ) : (
        <SettingsLoadState kind="empty" title="Your saved servers show here on This computer" testId="profile-panel-servers-elsewhere">
          To add, edit or remove one, switch to This computer from the server menu in the top bar.
        </SettingsLoadState>
      )}
    </div>
  )
}
