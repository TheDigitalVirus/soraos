;; Conformance A0 — error
;; run() retorna err("boom"). O host deve reportar falha do app, sem trap.
(module
  (memory (export "memory") 1)
  (data (i32.const 16) "boom")

  (func (export "run") (result i32)
    ;; result em 512: +0 disc(1 = err) +4 ptr +8 len
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 16))
    (i32.store (i32.const 520) (i32.const 4))
    (i32.const 512))
)
