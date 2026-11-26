// -*- mode: Bluespec; -*-
// The Quint lint's planted cases: each `bad_*` has an expression the TLA+ printer emits as a
// hoisted `LET ... IN` as the right operand of an infix operator with more formula after it;
// each `ok_*` doesn't (it is last, wrapped, or in one associative junction all the way).
module lint_cases {
  pure val xs: List[int] = [1, 2, 3]
  pure val s: Set[int] = Set(1, 2, 3)
  pure def apply(f: int => int, x: int): int = f(x)
  pure val bad_eq_and: bool = 6 == xs.foldl(0, (a, b) => a + b) and true
  pure val bad_plus_cmp: bool = 1 + s.fold(0, (a, b) => a + b) > 2
  pure val bad_select_nth: bool = 3 == xs.select(x => x > 1)[0] and false
  pure val bad_user_lambda: bool = 2 == apply(x => x + 1, 1) or true
  pure val bad_contains: bool = xs.foldl(Set(), (acc, x) => acc.union(Set(x))).contains(1) implies true
  pure val bad_range: bool = 0 == range(0, 3)[0] and true
  pure val bad_paren_or: bool = (1 == xs.foldl(0, (a, b) => a + b)) or false
  pure val bad_nested: bool = if (true) 6 == xs.foldl(0, (a, b) => a + b) and true else false
  pure val ok_last_conjunct: bool = true and 6 == xs.foldl(0, (a, b) => a + b)
  pure val ok_all_and: bool = all { true, xs.foldl(0, (a, b) => a + b) == 6, false }
  pure val ok_wrapped: bool = 3 == xs.select(x => x > 1).length() and true
  pure val ok_left: bool = xs.foldl(0, (a, b) => a + b) == 6 and true
}
