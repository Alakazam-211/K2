// -*- mode: Bluespec; -*-
// An instance of base with every constant bound: what the export check is run on.
module inst {
  import base(N = 2).* from "./base"
}
