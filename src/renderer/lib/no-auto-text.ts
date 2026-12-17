// A field where a person types a command line, its arguments, an env name or
// an ID: no spell check, no autocorrect, no auto-capitalising. With macOS's
// text substitutions on (the default), WebKit turns a typed `--` into an em
// dash and straight quotes into curly ones as you type, and the field saves
// what it shows: `aider --model x` became `aider —model x`. Prose fields keep
// the system's help. Spread it on the <input> or <Input>.

export const NO_AUTO_TEXT = { spellCheck: false, autoCorrect: 'off', autoCapitalize: 'off' } as const
