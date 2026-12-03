;; Conformance A1c — exitcode
;; wasi:cli/exit.exit-with-code(3) → erro "o app saiu com código 3".
(module
  (import "wasi:cli/exit@0.2.12" "exit-with-code" (func $exit (param i32)))
  (memory (export "memory") 1)
  (func (export "run") (result i32)
    (call $exit (i32.const 3))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
