// Profile panel → Across your servers → App Approvals: what waits on each
// server you own or admin, one row each. Read only: a row opens that
// server's own App Approvals, where each request is approved or denied.
//
// Its only read is one refresh of the badge store on open: the same reads
// the store makes when the window regains focus.

import { useEffect } from 'react'
import { Tag } from '@/components/ui'
import { useAppApprovalsStore } from '@/stores/app-approvals'
import { useSettingsStore } from '@/stores/settings'
import { useConnectHostStore } from '@/stores/connect-host'
import { savedHostForKey } from '@/lib/host-key'
import { SETTING_LIST_ROW_HOVER, SETTING_ROW_HINT, SettingsGroup, SettingsLoadState } from '../../controls/SettingControls'
import { useProfilePanel } from '../profile-panel-context'
import { useApprovalSummary, type ApprovalSummaryRow } from '../approvals-summary'
import { switchServerThen } from '../server-switch-intent'

export default function AppApprovalsSummaryPage(): React.JSX.Element {
  const { openServerSettings, close } = useProfilePanel()
  const hosts = useConnectHostStore((s) => s.hosts)
  const rows = useApprovalSummary()

  useEffect(() => {
    void useAppApprovalsStore.getState().refresh()
  }, [])

  const open = (row: ApprovalSummaryRow): void => {
    if (row.isWindow) {
      openServerSettings()
      useSettingsStore.getState().setSection('app-approvals')
      return
    }
    // Another server's: the window switches to it (the server picker's
    // way), then its App Approvals opens.
    const target = row.hostKey === 'local' ? 'local' : savedHostForKey(hosts, row.hostKey)
    if (!target) return
    close()
    switchServerThen(target, 'app-approvals')
  }

  return (
    <div data-testid="profile-panel-approvals">
      <header className="pb-5">
        <h2 className="type-title text-[var(--color-text-primary)]">App Approvals</h2>
        <p className={SETTING_ROW_HINT}>
          Requests waiting on the servers you own or admin. Approve or deny them in each server’s Settings.
        </p>
      </header>
      <SettingsGroup
        card
        title="Waiting on your servers"
        testId="profile-panel-approvals-servers"
        state={
          rows.length === 0 ? (
            <SettingsLoadState kind="empty" title="No servers to show yet">
              Servers where you’re an owner or admin show here once you’re signed in to them.
            </SettingsLoadState>
          ) : undefined
        }
      >
        <ul className="divide-y divide-[var(--color-border)]">
          {rows.map((row) => (
            <li key={row.hostKey}>
              <button
                type="button"
                data-approvals-server={row.hostKey}
                data-own={row.isWindow || undefined}
                onClick={() => open(row)}
                className={`w-full text-left px-4 py-3 flex items-center justify-between gap-3 type-row text-[var(--color-text-primary)] cursor-pointer no-drag ${SETTING_LIST_ROW_HOVER}`}
              >
                <span className="min-w-0 truncate font-medium">{row.label}</span>
                <span className="flex-shrink-0 flex items-center gap-3">
                  {row.waiting ? (
                    <Tag tone="accent" data-approvals-count={row.hostKey}>
                      {row.waiting} waiting
                    </Tag>
                  ) : null}
                  <span aria-hidden="true" className="text-[var(--color-text-muted)]">
                    →
                  </span>
                </span>
              </button>
            </li>
          ))}
        </ul>
      </SettingsGroup>
    </div>
  )
}
