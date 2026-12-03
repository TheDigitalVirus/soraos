;; Conformance A1 — badpresent
;; Cria 2×2 e chama present com 15 bytes (deveriam ser 16). O host devolve
;; err(mensagem); o app repassa a mensagem do host como err de `run`.
(module
  (import "sora:app/surface@0.2.0" "create" (func $create (param i32 i32 i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "present" (func $present (param i32 i32 i32 i32 i32 i32)))

  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))
  (data (i32.const 16) "ruim")

  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
    (local $p i32)
    (local.set $p (i32.and (i32.add (global.get $heap) (i32.sub (local.get 2) (i32.const 1)))
                           (i32.xor (i32.sub (local.get 2) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get 3)))
    (local.get $p))

  (func (export "run") (result i32)
    (call $create (i32.const 16) (i32.const 4) (i32.const 2) (i32.const 2) (i32.const 256))
    (call $present (i32.load (i32.const 260)) (i32.const 1024) (i32.const 15) (i32.const 0) (i32.const 0) (i32.const 300))
    ;; repassa o result<_, string> do host como resultado de run
    (i32.store8 (i32.const 512) (i32.load8_u (i32.const 300)))
    (i32.store (i32.const 516) (i32.load (i32.const 304)))
    (i32.store (i32.const 520) (i32.load (i32.const 308)))
    (i32.const 512))
)
