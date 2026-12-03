;; Conformance A0 — spin
;; Loop infinito. O host deve interromper o app (fuel/tempo) sem travar.
(module
  (memory (export "memory") 1)
  (func (export "run") (result i32)
    (loop $forever (br $forever))
    (i32.const 0))
)
