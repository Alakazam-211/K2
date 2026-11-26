// -*- mode: Bluespec; -*-
// The export check's LET case: a local val whose body has the swallow shape.
module lets {
  var x: int
  action init = x' = 0
  action step1 = x' = x + 1
  def bump(v: int): bool = {
    val s = Set(1, 2, 3)
    val t = v + s.fold(0, (a, b) => a + b) > 2 and v >= 0
    t and v < 10
  }
  val inv_let = bump(x)
  val inv_plain = {
    val y = x + 1
    y > 0
  }
}
