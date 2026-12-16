// Settings → Network → Server handle / Connected Servers and Settings → Access →
// Admin Access (sidebar; one K2 Server group before 0.45.7). Tunnel has two
// sides under a fixed header, like Settings → Projects and Providers /
// Models: status, the account and addresses on the left, Policies and
// Advanced on the right, each side scrolling on its own. Admin Access is
// one column at the Settings content width, like General: People, then
// Password rules. Deep-link: `connections` →
// Connected Servers; `k2-connect` → Tunnel; `k2-access` → Admin Access.

import React from 'react'
import { useSettingsStore } from '@/stores/settings'
import { isAirgap } from '@/lib/airgap'
import { K2ConnectSection } from './K2ConnectSection'
import { ConnectionsSection } from './ConnectionsSection'
import { SectionErrorBoundary } from '../SectionErrorBoundary'
import { AccessAuditLink } from '../shared/AccessAuditLink'
import { SETTING_ROW_HINT } from '../controls/SettingControls'
import { PRODUCT_NAME } from '@/lib/brand'
import { ZONE } from '@/lib/hosts'

type ConnectTab = 'tunnel' | 'people' | 'servers'

const PAGE: Record<ConnectTab, { title: string; blurb: string }> = {
  tunnel: {
    title: 'Server handle',
    blurb: `Your server’s name on the internet, like name.${ZONE}. Your phone, other people and agents reach this server and its agents there.`,
  },
  people: {
    title: 'Admin Access',
    blurb: 'The people who can sign in to this server, what each one can do, and the rules for their passwords.',
  },
  servers: {
    title: 'Connected Servers',
    blurb:
      `The ${PRODUCT_NAME} servers you use, and the agents on other servers connected to your workspaces.`,
  },
}

function tabFromSection(section: string, hideTunnel: boolean): ConnectTab {
  if (section === 'k2-access') return 'people'
  if (section === 'connections') return 'servers'
  if (hideTunnel) return 'servers'
  return 'tunnel'
}

/** `section`: the section Settings is showing. The nav moves first and the
 *  content follows, so while another page loads this keeps its own tab
 *  instead of following the store. */
export function K2ConnectSettingsShell({ section }: { section?: string } = {}): React.JSX.Element {
  const activeSection = useSettingsStore((s) => s.activeSection)
  const hideTunnel = isAirgap()
  const tab = tabFromSection(section ?? activeSection, hideTunnel)

  if (tab === 'tunnel' && !hideTunnel) {
    // The two sides fill the page edge to edge, each with its own scroll
    // and side padding (controls/halves), under the header's hairline.
    return (
      <div className="flex flex-col h-full min-h-0 overflow-hidden">
        <header className="flex-shrink-0 px-6 pt-6 pb-4 border-b border-[var(--color-border)]">
          <div className="min-w-0 max-w-[52rem]">
            <h2 className="type-title text-[var(--color-text-primary)]">{PAGE.tunnel.title}</h2>
            <p className={SETTING_ROW_HINT}>{PAGE.tunnel.blurb}</p>
          </div>
        </header>
        <div className="flex-1 min-h-0 overflow-hidden flex flex-col">
          <SectionErrorBoundary>
            <K2ConnectSection panel="tunnel" />
          </SectionErrorBoundary>
        </div>
      </div>
    )
  }

  return (
    <div className="flex flex-col h-full min-h-0 overflow-hidden p-6">
      <div className={`flex-shrink-0 ${tab === 'servers' ? 'pb-3' : 'pb-5 max-w-[52rem]'}`}>
        <h2 className="type-title text-[var(--color-text-primary)]">
          {PAGE[tab].title}
        </h2>
        <p className="type-hint text-[var(--color-text-secondary)] mt-0.5">{PAGE[tab].blurb}</p>
        {tab === 'people' && <AccessAuditLink />}
      </div>

      <div className="flex-1 min-h-0 overflow-hidden">
        {tab === 'servers' ? (
          hideTunnel ? (
            /* F10: Tunnel pane is hidden under air-gap; host policies
               (Enable federation) live here so pairing still works. */
            <div className="flex h-full min-h-0">
              <div className="w-[min(22rem,40%)] flex-shrink-0 overflow-y-auto pr-3 [scrollbar-gutter:stable]">
                <SectionErrorBoundary>
                  <K2ConnectSection panel="policies" />
                </SectionErrorBoundary>
              </div>
              <div className="flex-1 min-w-0 overflow-y-auto border-l border-[var(--color-border)] pl-6 pr-3 [scrollbar-gutter:stable]">
                <SectionErrorBoundary>
                  <ConnectionsSection />
                </SectionErrorBoundary>
              </div>
            </div>
          ) : (
          <div className="h-full min-h-0 overflow-y-auto pr-3 [scrollbar-gutter:stable]">
            <SectionErrorBoundary>
              <ConnectionsSection />
            </SectionErrorBoundary>
          </div>
          )
        ) : (
          /* Admin Access: one column at the Settings content width, like
             General: People, then Password rules. */
          <div className="h-full min-h-0 overflow-y-auto pr-3 pb-8 [scrollbar-gutter:stable]">
            <div className="w-full max-w-[52rem]">
              <SectionErrorBoundary>
                <K2ConnectSection panel="people" />
              </SectionErrorBoundary>
            </div>
          </div>
        )}
      </div>
    </div>
  )
}
