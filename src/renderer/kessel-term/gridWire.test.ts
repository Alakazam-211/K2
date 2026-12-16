import { readFileSync } from 'fs'
import { dirname, resolve } from 'path'
import { fileURLToPath } from 'url'
import { describe, expect, it, vi } from 'vitest'

import { decodeGridFrame, peekK1Kind } from './gridWire'
import { decodeK1Queued, queueK1Binary } from './k1FramePipeline'

// Cross-language check: kessel-wire's shared k1 vectors
// (crates/kessel-wire/tests/vectors/k1.json, described in the README
// beside it). The Rust encoder and decoder pass the same file
// (`cargo test -p kessel-wire --test vectors`), so the two decoders
// can't drift apart: each `frames` entry's hex must decode to exactly
// its json (the object JSON.parse gives for the JSON transport), every
// proper prefix of it must be refused, and every `refused` entry must
// be refused.

type Vector = { name: string; about: string; hex: string }
type FrameVector = Vector & { kind: 'snapshot' | 'delta'; json: unknown }
type VectorFile = { format: string; frames: FrameVector[]; refused: Vector[] }

const HERE = dirname(fileURLToPath(import.meta.url))
const VECTORS_PATH = resolve(
  HERE,
  '../../../crates/kessel-wire/tests/vectors/k1.json',
)
const vectors = JSON.parse(readFileSync(VECTORS_PATH, 'utf8')) as VectorFile

function hexToArrayBuffer(hex: string): ArrayBuffer {
  if (hex.length % 2 !== 0) throw new Error(`odd-length hex: ${hex}`)
  const bytes = new Uint8Array(hex.length / 2)
  for (let i = 0; i < bytes.length; i++) {
    bytes[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16)
  }
  return bytes.buffer
}

function frameNamed(name: string): FrameVector {
  const f = vectors.frames.find((v) => v.name === name)
  if (!f) throw new Error(`no vector named ${name}`)
  return f
}

describe('gridWire k1 decoder against the shared kessel-wire vectors', () => {
  it('reads a k1 vectors file with frames and refusals', () => {
    expect(vectors.format).toBe('k1')
    expect(vectors.frames.length).toBeGreaterThan(0)
    expect(vectors.refused.length).toBeGreaterThan(0)
  })

  it.each(vectors.frames.map((f) => [f.name, f] as const))(
    'decodes %s to exactly its json',
    (_name, f) => {
      const frame = decodeGridFrame(hexToArrayBuffer(f.hex))
      expect(frame.kind).toBe(f.kind)
      // toStrictEqual: key ABSENCE matters — a run without `wrapped` or
      // `cols` must not carry the key, matching serde's
      // skip_serializing_if on the JSON path.
      expect(frame.payload).toStrictEqual(f.json)
    },
  )

  it.each(vectors.frames.map((f) => [f.name, f] as const))(
    'goes through the k1 apply pipeline unchanged: %s',
    (_name, f) => {
      const queued = queueK1Binary(hexToArrayBuffer(f.hex))
      expect(queued.kind).toBe(f.kind)
      expect(decodeK1Queued(queued).payload).toStrictEqual(f.json)
    },
  )

  it.each(vectors.frames.map((f) => [f.name, f] as const))(
    'refuses every proper prefix of %s',
    (_name, f) => {
      const full = new Uint8Array(hexToArrayBuffer(f.hex))
      for (let cut = 0; cut < full.length; cut++) {
        expect(
          () => decodeGridFrame(full.slice(0, cut).buffer),
          `the first ${cut} of ${full.length} bytes`,
        ).toThrow(/k1 wire decode error/)
      }
    },
  )

  it.each(vectors.refused.map((v) => [v.name, v] as const))(
    'refuses %s',
    (_name, v) => {
      expect(() => decodeGridFrame(hexToArrayBuffer(v.hex))).toThrow()
    },
  )

  it('omits the wrapped key on non-wrapped runs and sets it on wrapped ones', () => {
    const frame = decodeGridFrame(hexToArrayBuffer(frameNamed('snapshot-mixed').hex))
    if (frame.kind !== 'snapshot') throw new Error('expected snapshot')
    const [first, second] = frame.payload.grid[0]
    expect(Object.prototype.hasOwnProperty.call(first, 'wrapped')).toBe(false)
    expect(second.wrapped).toBe(true)
  })

  it('omits the cols key on single-width runs and decodes the trailing u16 on wide ones', () => {
    const frame = decodeGridFrame(hexToArrayBuffer(frameNamed('snapshot-mixed').hex))
    if (frame.kind !== 'snapshot') throw new Error('expected snapshot')
    const [first, second] = frame.payload.grid[0]
    expect(Object.prototype.hasOwnProperty.call(first, 'cols')).toBe(false)
    // "\u{1F40D}中文" = 3 chars spanning 6 terminal columns.
    expect(second.cols).toBe(6)
  })

  it('refuses bytes after the end of a frame, and says so', () => {
    const empty = new Uint8Array(hexToArrayBuffer(frameNamed('snapshot-empty').hex))
    const padded = new Uint8Array(empty.length + 1)
    padded.set(empty)
    expect(() => decodeGridFrame(padded.buffer)).toThrow(
      /1 byte\(s\) after the end of the frame/,
    )
  })

  it.each(['huge-row-count', 'huge-damaged-count'])(
    'never sizes an array from an untrusted count (%s)',
    (name) => {
      const refused = vectors.refused.find((v) => v.name === name)
      if (!refused) throw new Error(`no refused vector named ${name}`)
      // Record every `new Array(n)` the decoder makes: a count read from
      // the frame must never size an allocation before its bytes exist
      // (20,000,000 slots would be ~150 MB for a frame of under 40 bytes).
      const sizes: number[] = []
      const RealArray = globalThis.Array
      vi.stubGlobal(
        'Array',
        new Proxy(RealArray, {
          construct(target, args, newTarget) {
            if (args.length === 1 && typeof args[0] === 'number') sizes.push(args[0])
            return Reflect.construct(target, args, newTarget)
          },
        }),
      )
      try {
        expect(() => decodeGridFrame(hexToArrayBuffer(refused.hex))).toThrow(/truncated/)
      } finally {
        vi.unstubAllGlobals()
      }
      expect(globalThis.Array).toBe(RealArray)
      expect(sizes.filter((n) => n > 1024)).toStrictEqual([])
    },
  )

  it('names the reason when it refuses a header', () => {
    expect(() =>
      decodeGridFrame(new Uint8Array([0x00, 0x01, 0x01]).buffer),
    ).toThrow(/bad magic/)
    expect(() =>
      decodeGridFrame(new Uint8Array([0x6b, 0x02, 0x01]).buffer),
    ).toThrow(/unsupported wire version/)
    expect(() =>
      decodeGridFrame(new Uint8Array([0x6b, 0x01, 0x09]).buffer),
    ).toThrow(/unknown frame kind/)
    expect(() => decodeGridFrame(new ArrayBuffer(0))).toThrow(/truncated/)
  })

  it('peeks kind from the 3-byte header without walking the body', () => {
    const snapshot = hexToArrayBuffer(frameNamed('snapshot-mixed').hex)
    expect(peekK1Kind(snapshot)).toBe('snapshot')
    expect(peekK1Kind(hexToArrayBuffer(frameNamed('delta-mixed').hex))).toBe('delta')
    expect(peekK1Kind(snapshot.slice(0, 3))).toBe('snapshot')
    expect(() => peekK1Kind(new ArrayBuffer(0))).toThrow(/truncated/)
    expect(() =>
      peekK1Kind(new Uint8Array([0x00, 0x01, 0x01]).buffer),
    ).toThrow(/bad magic/)
  })
})
