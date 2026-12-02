// Profile panel → This computer → Compute: Settings → Compute's This
// computer tab (whether a server may run jobs here). The server's machines
// and jobs stay in the cog.

import { ComputeSection } from '../../sections/ComputeSection'
import { CogLink } from './CogLink'

export default function ComputePage(): React.JSX.Element {
  return (
    <div className="space-y-2" data-testid="panel-compute">
      <ComputeSection only="local" />
      <CogLink section="compute">This server’s machines and jobs are in Server settings</CogLink>
    </div>
  )
}
