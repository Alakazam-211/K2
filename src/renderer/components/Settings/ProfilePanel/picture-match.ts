// Do two profile pictures look alike? A server re-encodes every picture it
// takes, so the same picture has a different hash on each server. Both are
// drawn at 12 × 12 and compared by colour; a sync's copy reads as alike, a
// different picture doesn't. Done once per pair per page open, in memory.

const SIDE = 12
/** Mean difference per channel (0–255) still counted as the same picture. */
const ALIKE = 10
const LOAD_TIMEOUT_MS = 3000

function thumb(url: string): Promise<Uint8ClampedArray | null> {
  return new Promise((resolve) => {
    let done = false
    const finish = (v: Uint8ClampedArray | null): void => {
      if (done) return
      done = true
      clearTimeout(timer)
      resolve(v)
    }
    const timer = setTimeout(() => finish(null), LOAD_TIMEOUT_MS)
    try {
      const img = new Image()
      img.onload = () => {
        try {
          const canvas = document.createElement('canvas')
          canvas.width = SIDE
          canvas.height = SIDE
          const ctx = canvas.getContext('2d')
          if (!ctx) return finish(null)
          ctx.drawImage(img, 0, 0, SIDE, SIDE)
          finish(ctx.getImageData(0, 0, SIDE, SIDE).data)
        } catch {
          finish(null)
        }
      }
      img.onerror = () => finish(null)
      img.src = url
    } catch {
      finish(null)
    }
  })
}

/** True when the two data URLs show the same picture. Unknown (a picture
 *  that won't draw) is false. */
export async function picturesLookAlike(a: string, b: string): Promise<boolean> {
  if (a === b) return true
  const [x, y] = await Promise.all([thumb(a), thumb(b)])
  if (!x || !y || x.length !== y.length) return false
  let sum = 0
  let n = 0
  for (let i = 0; i < x.length; i += 4) {
    for (let c = 0; c < 3; c += 1) {
      sum += Math.abs(x[i + c] - y[i + c])
      n += 1
    }
  }
  return n > 0 && sum / n <= ALIKE
}
