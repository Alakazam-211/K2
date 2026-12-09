// Every refusal an edit can meet, in plain words: never the code, never the
// kit's own message. Some also refresh the drawing (it changed under you)
// or turn editing off for the file (it can't be changed here at all).

import { describe, expect, it } from 'vitest'
import { NO_DIGEST } from './edit-flow'
import { NO_ROUTE, NOT_SENT, WRITER_OFF, WRITER_OFF_WORDS } from './edit-source'
import { refusalWords, viewOnlyWhy, whyWords, WHY_WORDS, type EditVerb } from './edit-words'
import { localRefusal } from './tool-result'

const PACK = [
  'DXF-E001', 'DXF-E002', 'DXF-E003',
  'DXF-E010', 'CAD-E010', 'DXF-E011', 'CAD-E011', 'DXF-E014', 'CAD-E014', 'DXF-E020', 'DXF-E021', 'DXF-E022', 'DXF-E027',
  'DXF-E040', 'DXF-E041', 'DXF-E042', 'DXF-E043', 'DXF-E044', 'DXF-E045', 'DXF-E046', 'DXF-E047',
  'DXF-E048', 'DXF-E049', 'DXF-E050', 'DXF-E051', 'DXF-E053', 'DXF-E054', 'DXF-E055', 'DXF-E090', 'CAD-E004',
]
const KIT = [
  'MPC-E110', 'MPC-E122', 'MPC-E301', 'MPC-E701', 'MPC-E713', 'MPC-E719', 'MPC-E723', 'MPC-E724',
  'MPC-E725', 'MPC-E726', 'MPC-E727', 'MPC-E728', 'MPC-E729', 'MPC-E823',
]
const OURS = [NO_ROUTE, NOT_SENT, NO_DIGEST]
// (A writer that's off shows the server's own words: tested on its own below.)
const say = (id: string, message = '', details: Record<string, unknown> = {}, verb: EditVerb = 'move') =>
  refusalWords(localRefusal(id, message, details), { verb, layerOf: () => 'A-WALL' })

describe('refusalWords', () => {
  it('every refusal has its own words, which never show a code or the kit’s message', () => {
    const seen = new Set<string>()
    for (const id of [...PACK, ...KIT, ...OURS]) {
      const w = say(id, `@h:41 kit message for ${id}`).words
      expect(w, id).not.toMatch(/[A-Z]{3}-E\d|@h:|kit message/)
      expect(w, id).not.toContain(id)
      expect(w, id).toMatch(/^[A-Z“]/)
      expect(w, id).toMatch(/[.?]$/)
      seen.add(w)
    }
    // Different refusals read differently (a few share their words on purpose: every failed check reads the same).
    expect(seen.size).toBeGreaterThan(28)
  })

  it('leads with what didn’t happen', () => {
    expect(say('DXF-E045').words).toMatch(/^Not moved\. /)
    expect(say('DXF-E045', '', {}, 'rotate').words).toMatch(/^Not rotated\. /)
    expect(say('DXF-E048', '', {}, 'relabel').words).toMatch(/^Not changed\. /)
  })

  it('CAD v0.6.0: a find past its limit says to narrow it; a delete by area whose count is off refreshes', () => {
    for (const id of ['DXF-E014', 'CAD-E014'])
      expect(say(id), id).toEqual({ words: 'Not moved. That’s more than 10,000 items at once. Narrow it to a layer, a kind or an area, and try again.', refresh: false, off: null })
    expect(say('DXF-E055', 'the selector matched 4 entities, not 3', { expected: 3, matched: 4 })).toEqual({
      words: 'Not moved. The items in that area changed since they were counted. The drawing has been refreshed; select them again.',
      refresh: true,
      off: null,
    })
  })

  it('a locked layer is named', () => {
    expect(say('DXF-E045', '@h:41 is on a locked layer').words).toBe('Not moved. A-WALL is locked. Unlock it in your CAD app, then try again.')
  })

  it('an overlap and an outside save read as written, and refresh the drawing', () => {
    expect(say('MPC-E723')).toMatchObject({ words: 'Not moved. Someone changed this since you looked. The drawing has been refreshed.', refresh: true })
    expect(say('MPC-E719')).toMatchObject({ words: 'Not moved. The file was saved by another app. Look again before changing it.', refresh: true })
    for (const id of ['MPC-E110', 'MPC-E729', 'DXF-E010', 'DXF-E022', 'DXF-E047']) expect(say(id).refresh, id).toBe(true)
    expect(say('DXF-E045').refresh).toBe(false)
  })

  it('a drawing that can’t be changed here at all turns editing off, saying why', () => {
    expect(say('DXF-E040').off).toMatch(/before DXF 2000/)
    expect(say('DXF-E041').off).toMatch(/handles/)
    expect(say('DXF-E001').off).toMatch(/binary/i)
    expect(say('DXF-E045').off).toBeNull()
  })

  it('names who holds it, or whose lease it is', () => {
    expect(say('MPC-E301', '', { by: 'Atlas' }).words).toBe('Not moved. Atlas is working on these. Try again when they’re done.')
    expect(say('MPC-E701', '', { holder: 'Sam' }).words).toMatch(/^Not moved\. Sam has this file locked/)
    expect(say('MPC-E701').words).toMatch(/^Not moved\. Someone has this file locked/)
  })

  it('a kind the verbs don’t change says which reason, from the message’s word', () => {
    expect(say('DXF-E021', '@h:6B isn’t changed by the edit verbs (dimension)').words).toBe(`Not moved. ${WHY_WORDS.dimension}`)
    expect(say('DXF-E021', '@h:4C isn’t changed by the edit verbs (reactors)').words).toBe(`Not moved. ${WHY_WORDS.reactors}`)
    expect(say('DXF-E021', 'anything else').words).toBe(`Not moved. ${WHY_WORDS.unknown}`)
  })

  it('a value that can’t be written says what’s wrong with it', () => {
    const v = (m: string) => say('DXF-E054', `the value can't be written on one line here: ${m}`, {}, 'relabel').words
    expect(v('a line break or control character')).toMatch(/one line/)
    expect(v('longer than 255 bytes')).toMatch(/255/)
    expect(v('a \\U+ sequence, which the format reads as an escape')).toMatch(/\\U\+/)
    expect(v("a character this file's code page can't name")).toMatch(/character/)
  })

  it('block insert: each refusal says why the block can’t be placed', () => {
    const i = (id: string, m = '') => say(id, m, {}, 'insert')
    expect(i('DXF-E051', 'block DOOR2 is missing').words).toBe('Not inserted. That block isn’t in the drawing anymore. The drawing has been refreshed.')
    expect(i('DXF-E051', 'block DOOR2 is missing').refresh).toBe(true)
    expect(i('DXF-E051', 'block SITE is an external reference').words).toBe('Not inserted. That block is a linked drawing. Insert it in your CAD app.')
    expect(i('DXF-E051', 'block *Paper_Space is a layout').words).toBe('Not inserted. That’s a layout’s own block, not one you can place.')
    expect(i('DXF-E051', 'block *U4 is anonymous').words).toBe('Not inserted. That block is one your CAD app made for itself, so it can’t be placed.')
    expect(i('DXF-E051', 'block TAG is annotative').words).toBe('Not inserted. That block is annotative, which can’t be placed here yet. Insert it in your CAD app.')
    expect(i('DXF-E051', 'something else').words).toBe('Not inserted. That block can’t be placed here.')
    expect(i('DXF-E043').words).toBe('Not inserted. That block holds an object made by another app. Insert it in that app.')
    expect(i('DXF-E044').words).toBe('Not inserted. That’s a dynamic block. Insert it in your CAD app, where its settings work.')
    expect(i('DXF-E047')).toMatchObject({ words: 'Not inserted. One of those labels can’t be filled in: the block sets it itself, or no longer has it. The drawing has been refreshed.', refresh: true })
    // Other verbs keep their own words for these.
    expect(say('DXF-E044').words).toBe(`Not moved. ${WHY_WORDS.dynamic}`)
  })

  it('text set: in a text’s words, and anything but single-line text says so', () => {
    const t = (id: string, m: string) => say(id, m, {}, 'text').words
    expect(t('DXF-E054', 'a line break or control character')).toBe('Not changed. Text must be one line, with no hidden characters.')
    expect(t('DXF-E054', 'longer than 255 bytes')).toBe('Not changed. It’s longer than the 255 bytes a line of text can hold.')
    expect(t('DXF-E021', '@h:60 isn’t changed by text set (mtext)')).toBe('Not changed. Only single-line text can be changed here. Change multi-line text in your CAD app.')
  })
})

describe('whyWords', () => {
  it('every word a draw row can give has words; an unknown one reads as unknown', () => {
    for (const k of Object.keys(WHY_WORDS)) expect(whyWords(k), k).toBe(WHY_WORDS[k as keyof typeof WHY_WORDS])
    expect(whyWords('something new')).toBe(WHY_WORDS.unknown)
    expect(whyWords('locked-layer', 'A-WALL')).toBe('It’s on A-WALL, which is locked. Unlock it in your CAD app first.')
  })
})

describe('a writer that’s off', () => {
  it('shows the server’s words as given, and turns editing off with them', () => {
    const hint = 'K2 can’t save drawing edits yet; this file opens read-only.'
    expect(say(WRITER_OFF, hint)).toEqual({ words: hint, refresh: false, off: hint })
  })
  it('with no words from the server, says the server can’t save them, without naming the product', () => {
    expect(WRITER_OFF_WORDS).toBe('This server can’t save drawing edits yet; this file opens read-only.')
    expect(say(WRITER_OFF).off).toBe(WRITER_OFF_WORDS)
  })
})

describe('the refusals made on this side', () => {
  it('say what failed, and name no product', () => {
    expect(say(NO_ROUTE).words).toBe('Not moved. This server can’t change drawings yet. Ask its owner to update it.')
    expect(say(NOT_SENT).words).toBe('Not moved. Couldn’t reach the server. Try again.')
    expect(say(NO_DIGEST).words).toBe('Not moved. Couldn’t check this change. Please report it with the file.')
    expect(say('DXF-E002').words).toBe('Not moved. This file can’t be read as a DXF drawing.')
    expect(say('MPC-E724').words).toBe('Not moved. It isn’t clear which items these are. Select them again.')
    expect(say('SOMETHING-NEW').words).toBe('Not moved. Couldn’t make this change. Try again, or report it with the file.')
    for (const id of [NO_ROUTE, NOT_SENT, NO_DIGEST, WRITER_OFF]) expect(id, id).toMatch(/^[a-z-]+$/)
  })
})

describe('the drawing model’s edit words', () => {
  it('the sampler’s words read as plain reasons', () => {
    const want: Record<string, string> = {
      'in-block': 'Part of a block’s definition. Edit the block in your CAD app.',
      hatch: 'Hatches can’t be changed here yet.',
      leader: 'Leaders can’t be changed here yet.',
      'own-frame': 'This is drawn in its own frame. Change it in your CAD app.',
      unknown: 'This kind of item can’t be changed here yet.',
      image: 'Images can’t be changed here yet.',
      dimension: 'Dimensions can’t be changed here yet.',
      solid3d: '3D solids can’t be changed here.',
    }
    for (const [w, words] of Object.entries(want)) expect(whyWords(w), w).toBe(words)
  })
  it('a row of a drawing that only opens to read (DWG) says so', () => {
    expect(whyWords('read-only')).toBe('This drawing is read only here.')
  })
  it('the pack’s other words have their own reasons, never the unknown one', () => {
    for (const w of ['version', 'no-handle', 'xref', 'dynamic', 'proxy', 'multiline-attribute', 'embedded', 'reactors', 'viewport', 'read-only'])
      expect(whyWords(w), w).not.toBe(WHY_WORDS.unknown)
    expect(whyWords('locked-layer', 'A-WALL')).toMatch(/A-WALL, which is locked/)
  })
  it('a refusal naming one reads the same', () => {
    expect(say('DXF-E021', '@h:4D isn’t changed by the edit verbs (own-frame)').words).toBe(`Not moved. ${WHY_WORDS['own-frame']}`)
    expect(say('DXF-E021', '@h:7A isn’t changed by the edit verbs (solid3d)').words).toBe(`Not moved. ${WHY_WORDS.solid3d}`)
    expect(say('DXF-E046').words).toBe(`Not moved. ${WHY_WORDS['in-block']}`)
  })
})

describe('viewOnlyWhy', () => {
  const header = { format: 'dxf', acadver: 'AC1032' }
  it('a DXF from 2000 on, with handles: editable', () => {
    expect(viewOnlyWhy(header, [{ h: '@h:41' }])).toBeNull()
  })
  it('DWG, binary, before 2000, or without handles: why not', () => {
    expect(viewOnlyWhy({ ...header, format: 'dwg' }, [])).toMatch(/DWG/)
    expect(viewOnlyWhy({ ...header, binary: true }, [])).toMatch(/binary/i)
    expect(viewOnlyWhy({ ...header, acadver: 'AC1014' }, [])).toMatch(/before DXF 2000/)
    expect(viewOnlyWhy(header, [{ h: '' }])).toMatch(/handles/)
    expect(viewOnlyWhy({ ...header, handles: { missing: 2, duplicates: 0 } }, [])).toMatch(/handles/)
  })
  it('the host’s writer: false is view only, in its words when it gives them', () => {
    expect(viewOnlyWhy({ ...header, writer: false, read_only_reason: 'Edits to drawings are off here.' }, [])).toBe('Edits to drawings are off here.')
    expect(viewOnlyWhy({ ...header, writer: false }, [])).toBe(WRITER_OFF_WORDS)
    expect(viewOnlyWhy({ ...header, writer: true }, [])).toBeNull()
    // DWG keeps its own words.
    expect(viewOnlyWhy({ ...header, format: 'dwg', writer: false }, [])).toMatch(/DWG/)
  })
})
