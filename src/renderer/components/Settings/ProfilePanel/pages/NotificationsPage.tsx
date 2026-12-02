// Your Settings → Preferences → Notifications: one card per server you're
// signed in to (Server Profiles' list), each read and written with your own
// login there (notifications-model.ts).
//
// - Each card: the server's face and name, your bell for that server (every
//   push from it on or off) and whether your phone gets them (read only).
// - The agent icon opens that server's agents (one per workspace): Push per
//   agent with Reset, and Email per agent where you have a confirmed
//   address there.
// - A server that's offline, signed out, too old or saved only with its key
//   says so in its own card and never holds up the others.
// - Muting one Thread stays in the Thread; sounds stay per server, in that
//   server's Settings.

import { useState } from 'react'
import { Button, Surface, Toggle } from '@/components/ui'
import { AgentsIcon } from '@/components/icons/K2Icons'
import { useSettingsStore } from '@/stores/settings'
import {
  SETTING_ROW_HINT,
  SETTING_ROW_LABEL,
  SETTING_SERVER_REASON,
  SaveError,
  SaveNote,
  SettingSwitchRow,
  SettingsLoadState,
} from '../../controls/SettingControls'
import { StatusDot } from '../../sections/ConnectionsParts'
import { phoneStatus } from '../../sections/notify-api'
import { useProfilePanel } from '../profile-panel-context'
import { switchServerThen } from '../server-switch-intent'
import { ServerFace, SignInButton } from '../ServerProfileParts'
import type { ProfileServer } from '../server-profiles-model'
import { SOUNDS_LINE, notifyStateWords, type NotifyServerState } from '../notifications-model'
import { useServerNotifications, type ServerNotifications } from '../use-server-notifications'
import { NotificationAgentsSheet } from './NotificationAgentsSheet'

export default function NotificationsPage(): React.JSX.Element {
  const sn = useServerNotifications()
  const [sheet, setSheet] = useState<string | null>(null)
  const sheetServer = sheet ? (sn.servers.find((s) => s.key === sheet) ?? null) : null
  const sheetState = sheetServer ? sn.stateOf(sheetServer) : null

  return (
    <div className="w-full max-w-[52rem] space-y-6 pb-6" data-testid="profile-panel-notifications">
      <header className="min-w-0">
        <h2 className="type-title text-[var(--color-text-primary)]">Notifications</h2>
        <p className={SETTING_ROW_HINT}>How agents on each server reach you, set with your own login there.</p>
        <p className={SETTING_ROW_HINT} data-testid="notifications-sounds-line">
          {SOUNDS_LINE}
        </p>
      </header>
      {sn.servers.length === 0 ? (
        <SettingsLoadState kind="empty" title="No servers saved on this computer" testId="notifications-servers-empty" />
      ) : (
        <ul className="m-0 p-0 list-none space-y-4">
          {sn.servers.map((server) => (
            <ServerCard key={server.key} server={server} sn={sn} onAgents={() => setSheet(server.key)} />
          ))}
        </ul>
      )}
      {sheetServer && sheetState?.kind === 'ok' ? (
        <NotificationAgentsSheet server={sheetServer} state={sheetState} sn={sn} onClose={() => setSheet(null)} />
      ) : null}
    </div>
  )
}

function ServerCard({ server, sn, onAgents }: { server: ProfileServer; sn: ServerNotifications; onAgents: () => void }): React.JSX.Element {
  const state = sn.stateOf(server)
  return (
    <li data-notify-server={server.key} data-notify-status={state.kind}>
      <Surface chamfer material="tile" className="flex flex-col">
        <div className="flex items-center justify-between gap-3 px-4 py-3 border-b border-[var(--color-border)]">
          <ServerFace server={server} />
          {state.kind === 'ok' ? (
            <Button
              variant="quiet"
              data-testid="notify-agents-open"
              aria-label={`Agents on ${server.name}`}
              title={`Agents on ${server.name}`}
              onClick={onAgents}
              className="flex-shrink-0"
            >
              <AgentsIcon />
            </Button>
          ) : null}
        </div>
        <CardBody server={server} state={state} sn={sn} />
      </Surface>
    </li>
  )
}

function CardBody({ server, state, sn }: { server: ProfileServer; state: NotifyServerState; sn: ServerNotifications }): React.JSX.Element {
  if (state.kind === 'loading') {
    return (
      <p className={`${SETTING_ROW_HINT} px-4 py-3 m-0`} role="status" data-testid="notify-server-state">
        Checking…
      </p>
    )
  }
  if (state.kind !== 'ok') {
    return (
      <div className="flex items-center justify-between gap-4 px-4 py-3">
        <p className={`${SETTING_ROW_HINT} m-0`} data-testid="notify-server-state">
          {notifyStateWords(server, state)}
        </p>
        <span className="flex items-center gap-2 flex-shrink-0">
          {state.kind === 'signed-out' ? <SignInButton server={server} /> : null}
          {state.kind === 'skipped' ? <OpenServer server={server} /> : null}
          {state.kind === 'offline' || state.kind === 'error' ? (
            <Button variant="quiet" data-testid="notify-server-retry" onClick={() => sn.reload(server)}>
              Try again
            </Button>
          ) : null}
        </span>
      </div>
    )
  }
  const status = phoneStatus(state.prefs)
  return (
    <div className="divide-y divide-[var(--color-border)]">
      <SettingSwitchRow
        testId="notify-server-bell"
        control={
          <>
            <SaveNote state={sn.saveOf(server, 'bell')} />
            <Toggle
              aria-label={`Notifications from ${server.name}`}
              checked={state.prefs.server.enabled}
              disabled={sn.busy(server)}
              onChange={(next) => sn.setBell(server, next)}
            />
          </>
        }
      >
        <div className={SETTING_ROW_LABEL}>Notifications from this server</div>
        <div className={SETTING_ROW_HINT}>Off silences every push from {server.name}: Threads, tickets and projects.</div>
        <SaveError state={sn.saveOf(server, 'bell')} />
      </SettingSwitchRow>
      <div className="px-4 py-3" data-testid="notify-server-phone" data-tone={status.tone}>
        <div className={`${SETTING_ROW_LABEL} flex items-center gap-2`}>
          <StatusDot tone={status.tone} />
          <span data-testid="notify-server-phone-title">{status.title}</span>
        </div>
        <div className={SETTING_ROW_HINT}>{status.hint}</div>
        {state.prefs.push === 'dormant' && state.prefs.pushReason ? (
          <p className={SETTING_SERVER_REASON}>The server said: {state.prefs.pushReason.replace(/[.\s]+$/, '')}.</p>
        ) : null}
      </div>
    </div>
  )
}

/** A server whose notifications can't be changed from here: open it there.
 *  The window's own server opens its Settings → Notifications; another
 *  switches the window to it first, the server picker's way. */
function OpenServer({ server }: { server: ProfileServer }): React.JSX.Element {
  const { close } = useProfilePanel()
  return (
    <Button
      variant="quiet"
      data-testid="notify-open-server"
      onClick={() => {
        close()
        if (server.isWindow) useSettingsStore.getState().openSettings('notifications')
        else switchServerThen(server.host ?? 'local', 'notifications')
      }}
    >
      Open this server
    </Button>
  )
}
