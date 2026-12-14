;; Conformance U0 — filho "ok0": termina com ok (código 0).
(module
  (memory (export "memory") 1)
  (func (export "run") (result i32)
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
