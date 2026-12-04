;; Conformance A1/C6b — pointer (capabilities `log`, `input`)
;; Espera um clique: input.wait(100) → pointer-down, botão 1, em (10, 20) da
;; superfície → log "clique ok"; depois wait(0) sem evento → log "fim".
;; option<event>: disc @0, kind @4, surface @8, code @12, x @16, y @20.
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/input@0.2.0" "wait" (func $wait (param i32 i32)))
  (memory (export "memory") 1)
  (data (i32.const 16) "clique ok")  ;; 9
  (data (i32.const 32) "fim")        ;; 3
  (data (i32.const 48) "evento errado")  ;; 13
  (func $err (result i32)
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 48))
    (i32.store (i32.const 520) (i32.const 13))
    (i32.const 512))
  (func (export "run") (result i32)
    (call $wait (i32.const 100) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $err))))
    ;; pointer-down = 3 (key-down, key-up, pointer-move, pointer-down, ...)
    (if (i32.ne (i32.load8_u (i32.const 260)) (i32.const 3)) (then (return (call $err))))
    (if (i32.ne (i32.load (i32.const 268)) (i32.const 1)) (then (return (call $err))))
    (if (i32.ne (i32.load (i32.const 272)) (i32.const 10)) (then (return (call $err))))
    (if (i32.ne (i32.load (i32.const 276)) (i32.const 20)) (then (return (call $err))))
    (call $log (i32.const 2) (i32.const 16) (i32.const 9))
    (call $wait (i32.const 0) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $err))))
    (call $log (i32.const 2) (i32.const 32) (i32.const 3))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
