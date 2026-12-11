;; Conformance A1 — swap (ADR-024)
;; Superfície 2×2 com swapchain de 2 buffers: adquire, escreve pixels conhecidos,
;; entrega; adquire o outro; sem buffer livre (`none`); entrega; o primeiro volta a
;; ficar livre (release; na Core o compositor devolve de forma assíncrona, então a espera é um
;; laço limitado). Registra "swap" e retorna ok. Quadro final: 2 presents.
;; Layouts (ABI canônica):
;;   result<_, string>          @ret: disc u8 @0, err ptr @4, len @8
;;   result<u32, string>        @ret: disc u8 @0, ok u32 @4
;;   result<option<u32>, string> @ret: disc u8 @0, option disc u8 @4, valor u32 @8
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "create" (func $create (param i32 i32 i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "create-swapchain" (func $swapchain (param i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "acquire-next" (func $acquire (param i32 i32)))
  (import "sora:app/surface@0.2.0" "write-buffer" (func $write (param i32 i32 i32 i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "commit" (func $commit (param i32 i32 i32 i32 i32)))

  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "conf-a1")
  (data (i32.const 32) "swap")
  (data (i32.const 48) "falhou")
  (data (i32.const 1024) "\00\00\ff\ff\00\ff\00\ff\ff\00\00\ff\ff\ff\ff\ff")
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
    (local $id i32) (local $a i32) (local $b i32) (local $n i32)
    (call $create (i32.const 16) (i32.const 7) (i32.const 2) (i32.const 2) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (local.set $id (i32.load (i32.const 260)))
    (call $swapchain (local.get $id) (i32.const 2) (i32.const 300))
    (if (i32.load8_u (i32.const 300)) (then (return (call $fail))))
    ;; buffer A
    (call $acquire (local.get $id) (i32.const 320))
    (if (i32.load8_u (i32.const 320)) (then (return (call $fail))))
    (if (i32.eqz (i32.load8_u (i32.const 324))) (then (return (call $fail))))
    (local.set $a (i32.load (i32.const 328)))
    (call $write (local.get $id) (local.get $a) (i32.const 0) (i32.const 1024) (i32.const 16) (i32.const 340))
    (if (i32.load8_u (i32.const 340)) (then (return (call $fail))))
    (call $commit (local.get $id) (local.get $a) (i32.const 2048) (i32.const 1) (i32.const 360))
    (if (i32.load8_u (i32.const 360)) (then (return (call $fail))))
    ;; buffer B
    (call $acquire (local.get $id) (i32.const 320))
    (if (i32.eqz (i32.load8_u (i32.const 324))) (then (return (call $fail))))
    (local.set $b (i32.load (i32.const 328)))
    (if (i32.eq (local.get $a) (local.get $b)) (then (return (call $fail))))
    ;; sem buffer livre: A em exibição, B com o app
    (call $acquire (local.get $id) (i32.const 320))
    (if (i32.load8_u (i32.const 320)) (then (return (call $fail))))
    (if (i32.load8_u (i32.const 324)) (then (return (call $fail))))
    (call $write (local.get $id) (local.get $b) (i32.const 0) (i32.const 1024) (i32.const 16) (i32.const 340))
    (if (i32.load8_u (i32.const 340)) (then (return (call $fail))))
    (call $commit (local.get $id) (local.get $b) (i32.const 2048) (i32.const 0) (i32.const 360))
    (if (i32.load8_u (i32.const 360)) (then (return (call $fail))))
    ;; A foi liberado (o release pode demorar: tenta de novo, no máximo 200000 vezes)
    (local.set $n (i32.const 200000))
    (loop $espera
      (call $acquire (local.get $id) (i32.const 320))
      (if (i32.load8_u (i32.const 320)) (then (return (call $fail))))
      (if (i32.eqz (i32.load8_u (i32.const 324)))
        (then
          (local.set $n (i32.sub (local.get $n) (i32.const 1)))
          (br_if $espera (i32.gt_s (local.get $n) (i32.const 0))))))
    (if (i32.eqz (i32.load8_u (i32.const 324))) (then (return (call $fail))))
    (if (i32.ne (i32.load (i32.const 328)) (local.get $a)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 32) (i32.const 4))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
