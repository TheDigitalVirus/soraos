;; Conformance A1 — input
;; Espera exatamente um evento na fila: key-down com code 42. Registra
;; "tecla 42" e confere que a fila ficou vazia.
;;   option<event> @ret: disc u8 @0; event @4: kind u8 @4, surface u32 @8,
;;                       code u32 @12, x s32 @16, y s32 @20
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/input@0.2.0" "poll" (func $poll (param i32)))

  (memory (export "memory") 1)
  (data (i32.const 16) "tecla 42")       ;; 8 bytes
  (data (i32.const 32) "sem evento")     ;; 10 bytes
  (data (i32.const 48) "evento errado")  ;; 13 bytes
  (data (i32.const 64) "fila nao vazia") ;; 14 bytes

  (func $err (param $ptr i32) (param $len i32) (result i32)
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (local.get $ptr))
    (i32.store (i32.const 520) (local.get $len))
    (i32.const 512))

  (func (export "run") (result i32)
    (call $poll (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256)))
      (then (return (call $err (i32.const 32) (i32.const 10)))))
    (if (i32.or (i32.ne (i32.load8_u (i32.const 260)) (i32.const 0))
                (i32.ne (i32.load (i32.const 268)) (i32.const 42)))
      (then (return (call $err (i32.const 48) (i32.const 13)))))
    (call $log (i32.const 2) (i32.const 16) (i32.const 8))
    (call $poll (i32.const 256))
    (if (i32.load8_u (i32.const 256))
      (then (return (call $err (i32.const 64) (i32.const 14)))))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
