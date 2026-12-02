// Profile panel → Across your servers → Your computers: the machines on
// your account, with Settings → Compute's own Machines card
// (`MachinesPart`), unchanged. Each one's switch says whether it runs jobs
// for the window's server; switching one off asks first, as in Settings.
// The server's node settings stay in its Settings → Compute.

import { Button } from '@/components/ui'
import { useSettingsStore } from '@/stores/settings'
import { MachinesPart } from '../../sections/ComputeAccessParts'
import { SETTING_ROW_HINT, SettingsGroup, SettingsLoadState } from '../../controls/SettingControls'
import { useProfilePanel } from '../profile-panel-context'
import { useWindowComputeNodes } from '../window-compute-nodes'

export default function YourComputersPage(): React.JSX.Element {
  const { serverName, openServerSettings } = useProfilePanel()
  const { state, refresh } = useWindowComputeNodes()
  const openCompute = (): void => {
    openServerSettings()
    useSettingsStore.getState().setSection('compute')
  }

  return (
    <div data-testid="profile-panel-computers">
      <header className="pb-5">
        <h2 className="type-title text-[var(--color-text-primary)]">Your computers</h2>
        <p className={SETTING_ROW_HINT}>The machines on your account, and which of them run jobs for {serverName}.</p>
      </header>
      {state.kind === 'ready' ? (
        <MachinesPart list={state.list} onChanged={refresh} onManage={openCompute} />
      ) : (
        <SettingsGroup
          card
          title="Machines"
          testId="profile-panel-computers-state"
          state={
            state.kind === 'loading' ? (
              <SettingsLoadState kind="loading" title="Looking for your machines…" />
            ) : state.kind === 'disabled' ? (
              <SettingsLoadState kind="empty" title={`Compute is off on ${serverName}`} action={<Button onClick={openCompute}>Open Compute</Button>}>
                Its owner turns it on in Settings → Compute.
              </SettingsLoadState>
            ) : (
              <SettingsLoadState
                kind="error"
                title={`Couldn’t read the machines on ${serverName}`}
                detail={state.reason}
                action={<Button onClick={() => void refresh()}>Try again</Button>}
              />
            )
          }
        />
      )}
    </div>
  )
}
