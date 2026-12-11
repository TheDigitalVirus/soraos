;; Conformance A1 — fence (ADR-024, degrau 2)
;; Superfície 2×2, swapchain de 3 buffers. Entrega A (sem fence) → em exibição.
;; Entrega B com fence não sinalizado: A NÃO é liberado (poll-release = none) e o
;; fence reporta "não sinalizado". Sinaliza o fence: B vira o quadro e A é liberado
;; (poll-release = A; na Core o release é assíncrono, então a espera é um laço limitado). Registra "fence" e retorna ok. Quadro final: 2 presents.
;; Layouts:
;;   result<option<u32>, string> @ret: disc @0, option disc u8 @4, valor u32 @8
;;   result<bool, string>        @ret: disc @0, bool u8 @4
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "create" (func $create (param i32 i32 i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "create-swapchain" (func $swapchain (param i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "acquire-next" (func $acquire (param i32 i32)))
  (import "sora:app/surface@0.2.0" "write-buffer" (func $write (param i32 i32 i32 i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "commit" (func $commit (param i32 i32 i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "commit-fenced" (func $commit_fenced (param i32 i32 i32 i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "poll-release" (func $poll_release (param i32 i32)))
  (import "sora:app/surface@0.2.0" "create-fence" (func $create_fence (param i32)))
  (import "sora:app/surface@0.2.0" "signal-fence" (func $signal (param i32 i32)))
  (import "sora:app/surface@0.2.0" "fence-signaled" (func $signaled (param i32 i32)))

  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "conf-a1")
  (data (i32.const 32) "fence")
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
    (local $id i32) (local $a i32) (local $b i32) (local $f i32) (local $n i32)
    (call $create (i32.const 16) (i32.const 7) (i32.const 2) (i32.const 2) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (local.set $id (i32.load (i32.const 260)))
    (call $swapchain (local.get $id) (i32.const 3) (i32.const 300))
    (if (i32.load8_u (i32.const 300)) (then (return (call $fail))))
    (call $create_fence (i32.const 304))
    (if (i32.load8_u (i32.const 304)) (then (return (call $fail))))
    (local.set $f (i32.load (i32.const 308)))
    ;; A: sem fence, vai para a tela
    (call $acquire (local.get $id) (i32.const 320))
    (local.set $a (i32.load (i32.const 328)))
    (call $write (local.get $id) (local.get $a) (i32.const 0) (i32.const 1024) (i32.const 16) (i32.const 340))
    (if (i32.load8_u (i32.const 340)) (then (return (call $fail))))
    (call $commit (local.get $id) (local.get $a) (i32.const 2048) (i32.const 1) (i32.const 360))
    (if (i32.load8_u (i32.const 360)) (then (return (call $fail))))
    ;; B: fence ainda não sinalizado
    (call $acquire (local.get $id) (i32.const 320))
    (local.set $b (i32.load (i32.const 328)))
    (call $write (local.get $id) (local.get $b) (i32.const 0) (i32.const 1024) (i32.const 16) (i32.const 340))
    (call $commit_fenced (local.get $id) (local.get $b) (i32.const 2048) (i32.const 1) (local.get $f) (i32.const 360))
    (if (i32.load8_u (i32.const 360)) (then (return (call $fail))))
    ;; A ainda em exibição: nada liberado, fence não sinalizado
    (call $poll_release (local.get $id) (i32.const 320))
    (if (i32.load8_u (i32.const 320)) (then (return (call $fail))))
    (if (i32.load8_u (i32.const 324)) (then (return (call $fail))))
    (call $signaled (local.get $f) (i32.const 380))
    (if (i32.load8_u (i32.const 380)) (then (return (call $fail))))
    (if (i32.load8_u (i32.const 384)) (then (return (call $fail))))
    ;; sinaliza: B vira o quadro e A é liberado
    (call $signal (local.get $f) (i32.const 400))
    (if (i32.load8_u (i32.const 400)) (then (return (call $fail))))
    (call $signaled (local.get $f) (i32.const 380))
    (if (i32.eqz (i32.load8_u (i32.const 384))) (then (return (call $fail))))
    (local.set $n (i32.const 200000))
    (loop $espera
      (call $poll_release (local.get $id) (i32.const 320))
      (if (i32.load8_u (i32.const 320)) (then (return (call $fail))))
      (if (i32.eqz (i32.load8_u (i32.const 324)))
        (then
          (local.set $n (i32.sub (local.get $n) (i32.const 1)))
          (br_if $espera (i32.gt_s (local.get $n) (i32.const 0))))))
    (if (i32.eqz (i32.load8_u (i32.const 324))) (then (return (call $fail))))
    (if (i32.ne (i32.load (i32.const 328)) (local.get $a)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 32) (i32.const 5))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
