// -*- mode: Bluespec; -*-
// A module that imports the planted cases: linting it lints the imported file too.
module importer {
  import lint_cases.* from "./lint_cases"
  pure val bad_again: bool = 1 == xs.foldl(0, (a, b) => a + b) and true
  pure val ok_again: bool = true or 1 == xs.foldl(0, (a, b) => a + b)
}
