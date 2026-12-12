import { useState, useEffect, type CSSProperties } from 'react'
// Plan B — project-icon lookup is host-aware daemon data: route through
// the `/cli/projects/get-icon` HTTP layer (local OR remote) instead of
// the localhost-pinned Tauri `projects_get_icon` invoke proxy.
import { daemonCliGet } from '@/lib/daemon-cli'
import { primaryScope } from '@/kessel/server-scope'
import { chamferCutFor } from '@/components/Thread/chamfer'
import { TrueCurveBorder, trueCurve } from '@/lib/true-curve'

// Cache icon results across component instances
type IconResult = { found: boolean; dataUrl: string | null }
const iconCache = new Map<string, IconResult>()
const iconInflight = new Map<string, Promise<IconResult>>()

/** What this cache already knows about `projectPath`'s icon (undefined:
 *  not asked yet). Zen's agent rows read the same cache the Agents page
 *  paints from. */
export function cachedProjectIcon(projectPath: string): IconResult | undefined {
  return iconCache.get(projectPath)
}

/** Ask the connected daemon for `projectPath`'s icon (`projects/get-icon`)
 *  once, and cache the answer. A failed lookup is cached as no image (the
 *  letter paints), like the avatar always did. */
export function loadProjectIcon(projectPath: string, projectId?: string): Promise<IconResult> {
  const cached = iconCache.get(projectPath)
  if (cached) return Promise.resolve(cached)
  const running = iconInflight.get(projectPath)
  if (running) return running
  const job = daemonCliGet<IconResult>(primaryScope(), 'projects/get-icon', { path: projectPath, project_id: projectId })
    .then((result) => {
      iconCache.set(projectPath, result)
      return result
    })
    .catch(() => {
      const none = { found: false, dataUrl: null }
      iconCache.set(projectPath, none)
      return none
    })
    .finally(() => iconInflight.delete(projectPath))
  iconInflight.set(projectPath, job)
  return job
}

interface ProjectAvatarProps {
  projectPath: string
  projectName: string
  projectColor: string
  projectId?: string
  iconUrl?: string | null
  size?: number
  /** False skips the connected daemon's icon lookup — for an agent that
   *  lives on another server (Home rows), whose path means nothing here. */
  fetchIcon?: boolean
}

export default function ProjectAvatar({
  projectPath,
  projectName,
  projectColor,
  projectId,
  iconUrl: iconUrlProp,
  size = 28,
  fetchIcon = true
}: ProjectAvatarProps): React.JSX.Element {
  const [iconUrl, setIconUrl] = useState<string | null>(() => {
    if (iconUrlProp) return iconUrlProp
    // Check cache synchronously to avoid flash
    const cached = iconCache.get(projectPath)
    return cached?.found && cached.dataUrl ? cached.dataUrl : null
  })
  const [loaded, setLoaded] = useState(() => {
    return !fetchIcon || !!iconUrlProp || iconCache.has(projectPath)
  })

  // Sync prop changes. With `fetchIcon` off the prop is the only source, so
  // a prop that goes to null paints the letter again (vs-live P29); with it
  // on, a fetched image is kept.
  useEffect(() => {
    if (iconUrlProp) {
      setIconUrl(iconUrlProp)
      setLoaded(true)
    } else if (!fetchIcon) {
      setIconUrl(null)
    }
  }, [iconUrlProp, fetchIcon])

  useEffect(() => {
    // If iconUrl was provided via prop, skip the query
    if (iconUrlProp || !fetchIcon) return

    // Check cache first
    const cached = iconCache.get(projectPath)
    if (cached) {
      if (cached.found && cached.dataUrl) {
        setIconUrl(cached.dataUrl)
      }
      setLoaded(true)
      return
    }

    let cancelled = false
    void loadProjectIcon(projectPath, projectId).then((result) => {
      if (!cancelled && result.found && result.dataUrl) {
        setIconUrl(result.dataUrl)
      }
      if (!cancelled) setLoaded(true)
    })

    return () => {
      cancelled = true
    }
  }, [projectPath, iconUrlProp, projectId, fetchIcon])

  const curve = trueCurve(size, iconUrl ? 2 : 0)
  const firstLetter = projectName.charAt(0).toUpperCase()
  // Terminal's cut, sized like every other control. `--k2-ch-bw` tells the
  // shared edge how thick this border is, so the diagonal matches it.
  const cutVars = { '--k2-ch-cut': `${chamferCutFor(size)}px`, '--k2-ch-bw': '2px' } as CSSProperties

  if (iconUrl) {
    return (
      <span
        className="flex-shrink-0"
        data-k2-chamfer="surface"
        data-k2-avatar=""
        {...curve.attrs}
        style={{
          ...cutVars,
          ...curve.style,
          width: size,
          height: size,
          border: `2px solid ${projectColor}`,
          display: 'block',
        }}
      >
        <img
          src={iconUrl}
          alt={projectName}
          style={{
            width: '100%',
            height: '100%',
            objectFit: 'cover',
            objectPosition: 'center',
            display: 'block',
          }}
        />
        <TrueCurveBorder size={size} width={2} color={projectColor} />
      </span>
    )
  }

  return (
    <span className="flex-shrink-0" style={{ width: size, height: size }}>
      <span
        className="flex items-center justify-center"
        data-k2-chamfer="surface"
        data-k2-avatar=""
        {...curve.attrs}
        style={{
          ...cutVars,
          ...curve.style,
          '--k2-ch-bw': '0px',
          width: size,
          height: size,
          backgroundColor: loaded ? projectColor : 'var(--color-bg-elevated)',
          color: 'var(--color-on-accent)',
          fontSize: size * 0.5,
          fontWeight: 700,
          lineHeight: 1,
          fontFamily: 'inherit',
          display: 'flex'
        } as CSSProperties}
      >
        {firstLetter}
      </span>
    </span>
  )
}
