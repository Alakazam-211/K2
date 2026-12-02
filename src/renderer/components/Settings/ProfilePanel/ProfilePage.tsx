// Profile panel → Profile.
//
// - The account, kept on this computer: Settings → Tunnel's account card
//   (`K2AccountCard`), on its own, with the same sign-in and sign-out. No
//   tunnel status, addresses or policies: those stay under the cog. The
//   account is this computer's, so it shows on a remote window too.
// - Your profile on each server: this computer's, then each saved server's.
//   Another server's row switches the window to it first.

import { useMemo } from 'react'
import { useConnectHostStore } from '@/stores/connect-host'
import { isWebClient } from '@/lib/is-web'
import { isAirgap } from '@/lib/airgap'
import { ACCOUNT_NAME } from '@/lib/brand-copy'
import { K2AccountCard, useK2Account } from '../sections/K2AccountCard'
import { SectionErrorBoundary } from '../SectionErrorBoundary'
import { SETTING_LIST_ROW_HOVER, SETTING_ROW_HINT, SettingsGroup } from '../controls/SettingControls'
import { useProfilePanel } from './profile-panel-context'
import { profileServerRows, type ProfileServerRow } from './profile-servers'
import { switchServerThen } from './server-switch-intent'

export default function ProfilePage(): React.JSX.Element {
  const { openOwnProfile, close } = useProfilePanel()
  const hosts = useConnectHostStore((s) => s.hosts)
  const activeHost = useConnectHostStore((s) => s.activeHost)
  const rows = useMemo(() => profileServerRows(hosts, activeHost, isWebClient()), [hosts, activeHost])
  const account = !isAirgap()

  const open = (row: ProfileServerRow): void => {
    if (row.own) {
      openOwnProfile()
      return
    }
    // Another server's: the window switches to it (the server picker's
    // way), then its Your profile opens.
    const target = row.key === 'local' ? 'local' : hosts.find((h) => h.id === row.key)
    if (!target) return
    close()
    switchServerThen(target, 'your-profile')
  }

  return (
    <div className="flex flex-col h-full min-h-0 overflow-hidden" data-testid="profile-panel-profile">
      <header className="flex-shrink-0 pl-6 pr-12 pt-6 pb-4 border-b border-[var(--color-border)]">
        <div className="min-w-0 max-w-[52rem]">
          <h2 className="type-title text-[var(--color-text-primary)]">Profile</h2>
          <p className={SETTING_ROW_HINT}>
            {account
              ? `Your ${ACCOUNT_NAME} account, kept on this computer. Your name, picture and colour are set on each server.`
              : 'Your name, picture and colour are set on each server.'}
          </p>
        </div>
      </header>
      <div className="flex-1 min-h-0 overflow-y-auto px-6 py-5">
        <div className="max-w-[52rem] space-y-6">
          {account ? (
            <div data-testid="profile-panel-account">
              <SectionErrorBoundary>
                <AccountCard />
              </SectionErrorBoundary>
            </div>
          ) : null}
          <SettingsGroup title="Your profile on each server" card testId="profile-panel-servers">
            <ul className="divide-y divide-[var(--color-border)]">
              {rows.map((row) => (
                <li key={row.key}>
                  <button
                    type="button"
                    data-profile-server={row.key}
                    data-own={row.own || undefined}
                    onClick={() => open(row)}
                    className={`w-full text-left px-4 py-3 flex items-center justify-between gap-3 type-row text-[var(--color-text-primary)] cursor-pointer no-drag ${SETTING_LIST_ROW_HOVER}`}
                  >
                    <span className="min-w-0 truncate">
                      Your profile on <span className="font-medium">{row.name}</span>
                    </span>
                    <span aria-hidden="true" className="flex-shrink-0 text-[var(--color-text-muted)]">
                      →
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          </SettingsGroup>
        </div>
      </div>
    </div>
  )
}

/** The account card on its own: restored from this computer's keychain
 *  while the page shows. */
function AccountCard(): React.JSX.Element {
  const account = useK2Account()
  return <K2AccountCard account={account} />
}
