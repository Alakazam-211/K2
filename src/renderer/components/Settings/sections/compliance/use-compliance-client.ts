// The client the Compliance page and the home chip read through: the
// window's server, or the dev fixture picked on the page (§7.8).

import { useMemo } from 'react'
import { httpComplianceClient, type ComplianceClient } from './compliance-api'
import { fixtureComplianceClient } from './compliance-fixtures'
import { useComplianceSource } from './compliance-location'

export function useComplianceClient(): ComplianceClient {
  const fixture = useComplianceSource((s) => s.fixture)
  return useMemo(() => (fixture ? fixtureComplianceClient(fixture) : httpComplianceClient), [fixture])
}
