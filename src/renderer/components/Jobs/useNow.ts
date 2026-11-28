import { useEffect, useState } from 'react'

/** The time now, re-read every `fastMs` while `fast` (a run is going: its
 *  "Running for 38s" ticks), else every `slowMs` ("Ran 2m ago" stays true). */
export function useNow(fast: boolean, fastMs = 1_000, slowMs = 30_000): number {
  const [now, setNow] = useState(() => Date.now())
  useEffect(() => {
    setNow(Date.now())
    const id = setInterval(() => setNow(Date.now()), fast ? fastMs : slowMs)
    return () => clearInterval(id)
  }, [fast, fastMs, slowMs])
  return now
}
