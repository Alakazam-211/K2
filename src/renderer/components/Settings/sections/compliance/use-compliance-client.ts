// The client the Compliance page and the home chip read through: the server
// `scope` names (the one the window shows), or the dev fixture picked on the
// page.

import { useMemo } from 'react'
import type { ServerScope } from '@/kessel/server-scope'
import { httpComplianceClientOn, type ComplianceClient } from './compliance-api'
import { fixtureComplianceClient } from './compliance-fixtures'
import { useComplianceSource } from './compliance-location'

export function useComplianceClient(scope: ServerScope): ComplianceClient {
  const fixture = useComplianceSource((s) => s.fixture)
  return useMemo(() => (fixture ? fixtureComplianceClient(fixture) : httpComplianceClientOn(scope)), [fixture, scope])
}
