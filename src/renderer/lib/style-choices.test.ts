// Style choices: a manifest's `choices`, picked in Settings → Themes like a
// dial is set. These pin the contract (the schema and the build's checks, which
// cover what JSON Schema can't), the pure helpers, and the docs.

import { readFileSync } from 'node:fs'
import { dirname, join } from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import type { StyleChoiceMeta } from '@/styles.generated'
import { choiceStorageKey, resolveChoiceOption } from './style-choices'
import { choiceErrors } from '../../../scripts/style-choices.mjs'

const REPO = join(dirname(fileURLToPath(import.meta.url)), '..', '..', '..')
const read = (p: string): string => readFileSync(join(REPO, p), 'utf8')
const json = (p: string): Record<string, unknown> => JSON.parse(read(p)) as Record<string, unknown>

// ── A small JSON Schema reader: the keywords style.schema.json uses ──────

type Schema = {
  type?: string | string[]
  required?: string[]
  properties?: Record<string, Schema>
  additionalProperties?: boolean | Schema
  propertyNames?: Schema
  items?: Schema
  minItems?: number
  maxItems?: number
  pattern?: string
  enum?: unknown[]
  const?: unknown
  $ref?: string
}

const schemaDoc = json('styles/style.schema.json') as { $defs: Record<string, Schema> }

function typeOf(v: unknown): string {
  if (Array.isArray(v)) return 'array'
  if (v === null) return 'null'
  if (typeof v === 'number') return Number.isInteger(v) ? 'integer' : 'number'
  return typeof v
}

/** The paths where `value` breaks `schema`; empty when it is valid. */
function validate(schema: Schema, value: unknown, path = '$'): string[] {
  if (schema.$ref) {
    const name = /^#\/\$defs\/(.+)$/.exec(schema.$ref)?.[1]
    return validate(schemaDoc.$defs[name ?? ''] ?? {}, value, path)
  }
  const errors: string[] = []
  if (schema.type !== undefined) {
    const types = Array.isArray(schema.type) ? schema.type : [schema.type]
    const t = typeOf(value)
    if (!types.includes(t) && !(t === 'integer' && types.includes('number'))) return [`${path}: not ${types.join('|')}`]
  }
  if (schema.const !== undefined && value !== schema.const) errors.push(`${path}: not ${String(schema.const)}`)
  if (schema.enum && !schema.enum.includes(value)) errors.push(`${path}: not one of ${schema.enum.join(', ')}`)
  if (schema.pattern && typeof value === 'string' && !new RegExp(schema.pattern).test(value)) errors.push(`${path}: does not match ${schema.pattern}`)
  if (Array.isArray(value)) {
    if (schema.minItems !== undefined && value.length < schema.minItems) errors.push(`${path}: fewer than ${schema.minItems}`)
    if (schema.maxItems !== undefined && value.length > schema.maxItems) errors.push(`${path}: more than ${schema.maxItems}`)
    if (schema.items) value.forEach((v, i) => errors.push(...validate(schema.items!, v, `${path}[${i}]`)))
  }
  if (typeOf(value) === 'object') {
    const obj = value as Record<string, unknown>
    for (const key of schema.required ?? []) if (!(key in obj)) errors.push(`${path}: missing ${key}`)
    for (const [key, v] of Object.entries(obj)) {
      if (schema.propertyNames) errors.push(...validate(schema.propertyNames, key, `${path}{${key}}`))
      const sub = schema.properties?.[key]
      if (sub) errors.push(...validate(sub, v, `${path}.${key}`))
      else if (schema.additionalProperties === false) errors.push(`${path}: unexpected ${key}`)
      else if (typeof schema.additionalProperties === 'object') errors.push(...validate(schema.additionalProperties, v, `${path}.${key}`))
    }
  }
  return errors
}

const manifestSchema: Schema = { $ref: '#/$defs/manifest' }
const glass = (): Record<string, unknown> & { choices: Record<string, unknown>[] } =>
  json('styles/glass/style.json') as Record<string, unknown> & { choices: Record<string, unknown>[] }

describe('the choices schema', () => {
  it('guard: every style manifest is valid, Glass with its choices', () => {
    for (const id of ['glass', 'terminal']) {
      expect([id, validate(manifestSchema, json(`styles/${id}/style.json`))]).toEqual([id, []])
    }
    expect(glass().choices.length).toBeGreaterThan(0)
  })

  it('guard: the schema rejects a choice without options, an option without a label, a token that is not a custom property, and unknown fields', () => {
    const noOptions = glass()
    delete noOptions.choices[0].options
    expect(validate(manifestSchema, noOptions).join('\n')).toMatch(/missing options/)

    const noLabel = glass()
    delete (noLabel.choices[0].options as Record<string, unknown>[])[0].label
    expect(validate(manifestSchema, noLabel).join('\n')).toMatch(/missing label/)

    const badToken = glass()
    ;(badToken.choices[0].options as Record<string, unknown>[])[0].tokens = { 'corner-shape-box': 'round' }
    expect(validate(manifestSchema, badToken)).not.toEqual([])

    const extra = glass()
    extra.choices[0].colour = 'red'
    expect(validate(manifestSchema, extra).join('\n')).toMatch(/unexpected colour/)

    const one = glass()
    one.choices[0].options = [(one.choices[0].options as unknown[])[0]]
    expect(validate(manifestSchema, one)).not.toEqual([])
  })
})

describe('the build checks choices', () => {
  const FILE = 'styles/glass/style.json'

  it('guard: Glass and Terminal pass', () => {
    expect(choiceErrors(FILE, glass())).toEqual([])
    expect(choiceErrors('styles/terminal/style.json', json('styles/terminal/style.json'))).toEqual([])
  })

  it('guard: a default that names no option fails the build', () => {
    const m = glass()
    m.choices[0].default = 'oval'
    expect(choiceErrors(FILE, m).join('\n')).toMatch(/default "oval".*names no option/)
  })

  it('guard: duplicate ids, a non-kebab id, a token that is not a custom property, and a token a dial owns all fail', () => {
    const dupe = glass()
    dupe.choices.push({ ...dupe.choices[0] })
    expect(choiceErrors(FILE, dupe).join('\n')).toMatch(/duplicate choice id "corner-shape"/)

    const dupeOption = glass()
    const opts = dupeOption.choices[0].options as Record<string, unknown>[]
    opts.push({ ...opts[0] })
    expect(choiceErrors(FILE, dupeOption).join('\n')).toMatch(/duplicate option id "round"/)

    const caps = glass()
    caps.choices[0].id = 'CornerShape'
    expect(choiceErrors(FILE, caps).join('\n')).toMatch(/kebab-case/)

    const badToken = glass()
    ;(badToken.choices[0].options as Record<string, unknown>[])[0].tokens = { 'corner-shape-box': 'round' }
    expect(choiceErrors(FILE, badToken).join('\n')).toMatch(/must be a CSS custom property/)

    const dialToken = glass()
    ;(dialToken.choices[0].options as Record<string, unknown>[])[0].tokens = { '--radius-base': '0px' }
    expect(choiceErrors(FILE, dialToken).join('\n')).toMatch(/--radius-base.*dial/)

    const emptyRequires = glass()
    emptyRequires.choices[0].requires = ''
    expect(choiceErrors(FILE, emptyRequires).join('\n')).toMatch(/requires/)
  })
})

describe('choice helpers', () => {
  const shape: StyleChoiceMeta = {
    id: 'corner-shape',
    label: 'Corner shape',
    default: 'squircle',
    options: [
      { id: 'round', label: 'Round', tokens: { '--corner-shape-box': 'round' } },
      { id: 'squircle', label: 'Squircle' },
    ],
  }

  it('guard: the storage key is k2.choice.<styleId>.<choiceId>', () => {
    expect(choiceStorageKey('glass', 'corner-shape')).toBe('k2.choice.glass.corner-shape')
  })

  it('guard: a saved option id resolves to that option; anything else to null', () => {
    expect(resolveChoiceOption(shape, 'round')?.id).toBe('round')
    expect(resolveChoiceOption(shape, 'squircle')?.id).toBe('squircle')
    for (const raw of [null, undefined, '', 'oval', ' round', 'ROUND']) expect([raw, resolveChoiceOption(shape, raw)]).toEqual([raw, null])
  })
})

describe('the docs', () => {
  it('guard: styles/README.md documents choices: the fields, the default stamping nothing, and requires', () => {
    const readme = read('styles/README.md')
    const at = readme.indexOf('### Choices')
    expect(at).toBeGreaterThan(-1)
    const section = readme.slice(at, readme.indexOf('\n## ', at))
    for (const word of ['`id`', '`label`', '`default`', '`requires`', '`options`', '`tokens`', 'k2.choice.']) expect([word, section.includes(word)]).toEqual([word, true])
    expect(section).toMatch(/default[^.]*stamps nothing/i)
    expect(section).toMatch(/CSS\.supports/)
  })
})
