// The sample code the code editor's live preview shows (Settings → Code
// editor, and the custom theme creator): one file of each kind of token a
// theme colours (imports, types, a union, doc comments, numbers, strings,
// template strings, a hook, try/catch), about nothing in particular. It
// names no product, so every brand's build shows it as it is.

export const PREVIEW_CODE = `import { useState, useEffect, useCallback } from 'react'

// Greenhouse — watering schedule for a small plant shelf
// "Water early, water deep, and check the soil first."

interface Plant {
  name: string
  kind: 'herb' | 'succulent' | 'fern'
  litresPerWeek: number
  lastWatered?: Date
}

type ShelfStatus = 'idle' | 'watering' | 'dry' | 'done'

/**
 * Works out how much water a plant needs today.
 * Hot days and dry soil both push the amount up.
 */
export function dailyWater(
  plant: Plant,
  temperatureC: number,
  soilMoisture: number
): { litres: number; note: string } {
  const base = plant.litresPerWeek / 7
  const heat = temperatureC > 28 ? 1.35 : temperatureC < 12 ? 0.7 : 1
  const dryness = soilMoisture < 0.25 ? 1.5 : soilMoisture > 0.6 ? 0.4 : 1

  // Never more than two litres in one go
  const litres = Math.min(2, Math.max(0, base * heat * dryness))

  const note =
    litres > 1.5 ? 'A good long drink today.' :
    litres > 0.5 ? 'The usual amount.' :
    litres > 0.1 ? 'Just a splash.' :
    'Skip today: the soil is still wet.'

  return { litres: Math.round(litres * 100) / 100, note }
}

export function useShelf(plants: Plant[]) {
  const [status, setStatus] = useState<ShelfStatus>('idle')
  const [watered, setWatered] = useState<string[]>([])
  const [sensorError, setSensorError] = useState(false)

  // Water one plant, reading its soil first
  const waterPlant = useCallback(async (name: string) => {
    const plant = plants.find((p) => p.name === name)
    if (!plant) {
      setStatus('dry')
      return { ok: false, message: 'No plant by that name.' }
    }

    try {
      const moisture = await readSoilMoisture(name)
      setWatered((prev) => [...prev, name])
      setStatus(moisture < 0.25 ? 'watering' : 'done')
      return { ok: true, message: \`Watered \${name}.\` }
    } catch {
      setSensorError(true)
      setStatus('dry')
      return { ok: false, message: 'The soil sensor did not answer.' }
    }
  }, [plants])

  // Check the shelf every minute while anything is still dry
  useEffect(() => {
    if (status !== 'dry') return

    const check = setInterval(() => {
      const stillDry = plants.some((p) => !p.lastWatered)
      if (stillDry && !sensorError) {
        setStatus('watering')
        console.info('[greenhouse] Watering the rest of the shelf.')
      }
    }, 60000)

    return () => clearInterval(check)
  }, [status, plants, sensorError])

  return { status, watered, sensorError, waterPlant }
}

async function readSoilMoisture(name: string): Promise<number> {
  const response = await fetch(\`/api/shelf/\${encodeURIComponent(name)}/moisture\`)
  if (!response.ok) throw new Error('Sensor offline')
  return response.json()
}
`
