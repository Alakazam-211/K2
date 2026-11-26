// -*- mode: Bluespec; -*-
// The export check's clean case: every definition reads back as written.
module clean {
  var x: int
  var log: List[int]
  pure val LIMIT: int = 3
  pure def total(l: List[int]): int = l.foldl(0, (a, b) => a + b)
  action init = all { x' = 0, log' = [] }
  action inc = all { x < LIMIT, x' = x + 1, log' = log.append(x) }
  action reset = all { x' = 0, log' = log }
  val inv_bound = x >= 0 and x <= LIMIT
  val inv_sum = total(log) >= 0
  val count = log.length()
}
