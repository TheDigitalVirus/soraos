;; Conformance A1c — exit
;; log "antes" → wasi:cli/exit.exit(ok) → o app termina com sucesso.
;; "depois" nunca deve aparecer (exit não retorna).
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "wasi:cli/exit@0.2.12" "exit" (func $exit (param i32)))
  (memory (export "memory") 1)
  (data (i32.const 16) "antes")    ;; 5
  (data (i32.const 32) "depois")   ;; 6
  (data (i32.const 48) "nao saiu") ;; 8
  (func (export "run") (result i32)
    (call $log (i32.const 2) (i32.const 16) (i32.const 5))
    (call $exit (i32.const 0))
    (call $log (i32.const 2) (i32.const 32) (i32.const 6))
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 48))
    (i32.store (i32.const 520) (i32.const 8))
    (i32.const 512))
)
