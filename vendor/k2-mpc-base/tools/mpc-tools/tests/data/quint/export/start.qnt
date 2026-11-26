// -*- mode: Bluespec; -*-
// The export check with another init action (--init begin).
module start {
  var x: int
  var seen: Set[int]
  action begin = all { x' = 1, seen' = Set() }
  action grow = all { x' = x * 2, seen' = seen.union(Set(x)) }
  val inv_pos = x > 0
  val inv_seen = seen.fold(0, (a, b) => a + b) >= 0 and x > 0
}
