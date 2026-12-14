;; Conformance U0 — filho "falha": run devolve err("x") (código 1).
(module
  (memory (export "memory") 1)
  (data (i32.const 100) "x")
  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) (i32.const 1024))
  (func (export "run") (result i32)
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 100))
    (i32.store (i32.const 520) (i32.const 1))
    (i32.const 512))
)
