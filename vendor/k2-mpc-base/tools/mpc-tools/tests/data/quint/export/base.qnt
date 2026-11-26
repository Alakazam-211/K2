// -*- mode: Bluespec; -*-
// The export check's base module, used through an instance (inst.qnt) with its constant bound.
module base {
  const N: int
  var x: int
  action init = x' = 0
  action up = all { x < N, x' = x + 1 }
  action down = all { x > 0, x' = x - 1 }
  val inv_range = x >= 0 and x <= N
  val inv_fold = x <= range(0, N).foldl(0, (a, b) => a + 1) and x >= 0
}
