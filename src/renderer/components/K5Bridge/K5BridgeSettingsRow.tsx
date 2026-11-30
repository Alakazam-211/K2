// State 3: Settings → General's row, an info Callout under the app's
// version row (K2 Design §A and the research notes: today's "K2 x is
// available" pattern), with [Download K5]. It stays after Remind me later.
import { Button, Callout } from '@/components/ui'
import { useUpdateStore } from '@/stores/update'
import { useK5BridgeStore } from '@/stores/k5-bridge'
import { W } from '@/lib/k5-bridge/words'

export default function K5BridgeSettingsRow(): React.JSX.Element | null {
  const offered = useUpdateStore((s) => s.successor !== null)
  if (!offered) return null
  return (
    <Callout tone="info" data-testid="k5-settings-row" className="space-y-2">
      <div>
        <div className="font-medium text-[var(--color-text-primary)]">{W.settingsTitle}</div>
        <div className="[text-wrap:pretty]">{W.settingsDetail}</div>
      </div>
      <Button
        variant="accent"
        onClick={() => {
          const s = useK5BridgeStore.getState()
          s.openSheet()
          // deb, rpm and Arch: the sheet shows the package command.
          if (!s.packageCommand) void s.startDownload()
        }}
      >
        {W.download}
      </Button>
    </Callout>
  )
}
