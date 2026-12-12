// Style choices: the build's checks on a manifest's `choices`.
//
// A choice is a small set of named options the user picks between in
// Settings → Themes (Glass's Corner shape: Round or Squircle). Each option may
// name CSS custom properties it stamps inline on <html> when chosen; the
// default option stamps nothing, so the token file shows through. The user's
// pick lives in localStorage (`k2.choice.<styleId>.<choiceId>`), so the build
// only checks the metadata, loudly, like every other contract slot.
//
// JSON Schema (styles/style.schema.json) checks the shape. These are the rules
// it can't express: unique ids, a default that names one of the options, and
// no token a dial of the same style also writes (the two would fight over it).
// scripts/build-styles.mjs fails on any message this returns.

const KEBAB = /^[a-z][a-z0-9-]*$/

/** Every problem with `manifest.choices`, as messages naming `file`. */
export function choiceErrors(file, manifest) {
  const errors = []
  const choices = manifest.choices ?? []
  if (!Array.isArray(choices)) return [`${file}: "choices" must be an array`]
  const dialTokens = new Set((Array.isArray(manifest.dials) ? manifest.dials : []).map((d) => d?.token))
  const seen = new Set()
  for (const choice of choices) {
    if (typeof choice !== 'object' || choice === null || Array.isArray(choice)) {
      errors.push(`${file}: each choice must be an object`)
      continue
    }
    for (const key of ['id', 'label', 'default', 'options']) {
      if (choice[key] === undefined) errors.push(`${file}: choice is missing required field "${key}"`)
    }
    const id = choice.id
    if (typeof id !== 'string' || !KEBAB.test(id)) errors.push(`${file}: choice id "${id}" must be kebab-case`)
    else if (seen.has(id)) errors.push(`${file}: duplicate choice id "${id}"`)
    seen.add(id)
    if (choice.label !== undefined && (typeof choice.label !== 'string' || choice.label.trim() === ''))
      errors.push(`${file}: choice "${id}" label must be a non-empty string`)
    if (choice.requires !== undefined && (typeof choice.requires !== 'string' || choice.requires.trim() === ''))
      errors.push(`${file}: choice "${id}" requires must be a non-empty CSS @supports condition`)
    if (choice.options === undefined) continue
    if (!Array.isArray(choice.options) || choice.options.length < 2) {
      errors.push(`${file}: choice "${id}" needs at least two options`)
      continue
    }
    const optionIds = new Set()
    for (const option of choice.options) {
      if (typeof option !== 'object' || option === null || Array.isArray(option)) {
        errors.push(`${file}: choice "${id}": each option must be an object`)
        continue
      }
      if (typeof option.id !== 'string' || !KEBAB.test(option.id))
        errors.push(`${file}: choice "${id}" option id "${option.id}" must be kebab-case`)
      else if (optionIds.has(option.id)) errors.push(`${file}: choice "${id}" has a duplicate option id "${option.id}"`)
      optionIds.add(option.id)
      if (typeof option.label !== 'string' || option.label.trim() === '')
        errors.push(`${file}: choice "${id}" option "${option.id}" needs a label`)
      if (option.tokens === undefined) continue
      if (typeof option.tokens !== 'object' || option.tokens === null || Array.isArray(option.tokens)) {
        errors.push(`${file}: choice "${id}" option "${option.id}" tokens must be an object`)
        continue
      }
      for (const [name, value] of Object.entries(option.tokens)) {
        if (!name.startsWith('--'))
          errors.push(`${file}: choice "${id}" option "${option.id}" token "${name}" must be a CSS custom property (start with --)`)
        else if (dialTokens.has(name))
          errors.push(`${file}: choice "${id}" option "${option.id}" token "${name}" is written by a dial; a choice may not write it too`)
        if (typeof value !== 'string' || value.trim() === '')
          errors.push(`${file}: choice "${id}" option "${option.id}" token "${name}" needs a non-empty string value`)
      }
    }
    if (choice.default !== undefined && !optionIds.has(choice.default))
      errors.push(`${file}: choice "${id}" default "${choice.default}" names no option (options: ${[...optionIds].join(', ')})`)
  }
  return errors
}
