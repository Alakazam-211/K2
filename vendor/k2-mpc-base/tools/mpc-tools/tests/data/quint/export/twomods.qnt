// -*- mode: Bluespec; -*-
// Two modules in one file, checked in one call.
module one {
  var a: int
  action init = a' = 0
  action tick = a' = a + 1
  val inv_a = a >= 0
}
module two {
  var b: List[int]
  action init = b' = []
  action add = b' = b.append(1)
  val inv_b = b.length() == b.foldl(0, (s, v) => s + v) and b.length() >= 0
}
