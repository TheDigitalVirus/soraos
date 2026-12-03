;; Conformance A1 — draw
;; Cria uma superfície 2×2 ("conf-a1"), apresenta 4 pixels BGRA8 conhecidos
;; com dano na superfície inteira, registra "desenhado" e retorna ok.
;; Layouts (ABI canônica):
;;   result<u32, string>  @ret: disc u8 @0, ok u32 @4 | err ptr @4, len @8
;;   result<_, string>    @ret: disc u8 @0, err ptr @4, len @8
;;   rect                 16 bytes: x, y, width, height (u32)
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "create" (func $create (param i32 i32 i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "present" (func $present (param i32 i32 i32 i32 i32 i32)))

  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "conf-a1")      ;; título, 7 bytes
  (data (i32.const 32) "desenhado")    ;; log, 9 bytes
  (data (i32.const 48) "falhou")       ;; erro, 6 bytes
  ;; pixels BGRA8: vermelho, verde, azul, branco
  (data (i32.const 1024) "\00\00\ff\ff\00\ff\00\ff\ff\00\00\ff\ff\ff\ff\ff")
  ;; rect { 0, 0, 2, 2 }
  (data (i32.const 2048) "\00\00\00\00\00\00\00\00\02\00\00\00\02\00\00\00")

  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
    (local $p i32)
    (local.set $p (i32.and (i32.add (global.get $heap) (i32.sub (local.get 2) (i32.const 1)))
                           (i32.xor (i32.sub (local.get 2) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get 3)))
    (local.get $p))

  (func $fail (result i32)
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 48))
    (i32.store (i32.const 520) (i32.const 6))
    (i32.const 512))

  (func (export "run") (result i32)
    (local $id i32)
    (call $create (i32.const 16) (i32.const 7) (i32.const 2) (i32.const 2) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (local.set $id (i32.load (i32.const 260)))
    (call $present (local.get $id) (i32.const 1024) (i32.const 16) (i32.const 2048) (i32.const 1) (i32.const 300))
    (if (i32.load8_u (i32.const 300)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 32) (i32.const 9))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
