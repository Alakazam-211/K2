// The squircle's constants and path, under the names the style build and the
// tests use. The maths lives in src/shared/shape-calc.mjs: change it there.
// SQUIRCLE_MATCH is the matched corner's share of a squircle radius, for an
// engine without corner-shape: scripts/build-styles.mjs writes it as
// --corner-match, and src/renderer/corners-squircle-match.css reads it.
export {
  K as SQUIRCLE_K,
  N as SQUIRCLE_N,
  M as SQUIRCLE_M,
  A as SQUIRCLE_A,
  MATCH as SQUIRCLE_MATCH,
  PATH_SIZE as SQUIRCLE_SIZE,
  PATH_SPAN as SQUIRCLE_SLICE,
  squirclePath,
} from '../src/shared/shape-calc.mjs'
