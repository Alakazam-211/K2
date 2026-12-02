// Profile panel → This computer → Key Bindings: Settings → Key Bindings,
// whole. With the panel's switch on, shortcuts are kept on this device and
// are the same on every server (lib/local-keybindings.ts).

import { KeybindingsSection } from '../../sections/KeybindingsSection'

export default function KeybindingsPage(): React.JSX.Element {
  return <KeybindingsSection />
}
