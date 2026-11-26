// -*- mode: Bluespec; -*-
// The export check's planted case: an inline foldl as the right operand of `==` with a
// conjunct after it; the printer hoists its LET and the conjunct goes under it.
module swallow {
  var x: int
  var log: List[int]
  action init = all { x' = 0, log' = [] }
  action push = all { x' = x + 1, log' = log.append(x + 1) }
  val inv_swallow = x == log.foldl(0, (a, b) => if (b > a) b else a) and x >= 0
  val inv_ok = x >= 0 and x == log.length()
  val inv_select = log.length() == log.select(v => v > 0).length() and x >= 0
  val inv_uses = inv_swallow or inv_ok
}
