;; Conformance A4b — `sora:app/wm` (capabilities `log`, `gfx`, `wm`).
;; Esperado nas duas edições — logs:
;;   "a área de trabalho já existe", "1 janela: janela", "foco ok",
;;   "janela inexistente: 9999", "0 janelas"
;; Só as janelas deste app ("conf-a4b") são contadas (no Core pode haver outras).
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "create" (func $create (param i32 i32 i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "destroy" (func $destroy (param i32)))
  (import "sora:app/wm@0.2.0" "windows" (func $windows (param i32)))
  (import "sora:app/wm@0.2.0" "focus" (func $focus (param i32 i32)))
  (import "sora:app/wm@0.2.0" "screen-size" (func $screen (param i32)))
  (import "sora:app/wm@0.2.0" "desktop" (func $desktop (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))
  ;; Última janela deste app encontrada por $mine (ponteiro do registro).
  (global $found (mut i32) (i32.const 0))

  (data (i32.const 16) "conf-a4b")          ;; 8
  (data (i32.const 32) "janela")            ;; 6
  (data (i32.const 48) "1 janela: janela")  ;; 16
  (data (i32.const 64) "foco ok")           ;; 7
  (data (i32.const 80) "0 janelas")         ;; 9
  (data (i32.const 96) "falhou")            ;; 6

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $fail (param $where i32) (result i32)
    (i32.store (i32.const 700) (local.get $where))
    (call $log (i32.const 4) (i32.const 96) (i32.const 6))
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 96))
    (i32.store (i32.const 520) (i32.const 6))
    (i32.const 512))

  (func $log_err (param $ret i32)
    (call $log (i32.const 2) (i32.load offset=4 (local.get $ret)) (i32.load offset=8 (local.get $ret))))

  ;; Quantas janelas de "conf-a4b" há em wm.windows(); guarda a última em $found.
  (func $mine (result i32)
    (local $p i32) (local $n i32) (local $count i32)
    (call $windows (i32.const 300))
    (local.set $p (i32.load (i32.const 300)))
    (local.set $n (i32.load (i32.const 304)))
    (block $done
      (loop $next
        (br_if $done (i32.eqz (local.get $n)))
        (if (i32.and
              (i32.eq (i32.load offset=8 (local.get $p)) (i32.const 8))
              (i64.eq (i64.load (i32.load offset=4 (local.get $p))) (i64.load (i32.const 16))))
          (then
            (local.set $count (i32.add (local.get $count) (i32.const 1)))
            (global.set $found (local.get $p))))
        (local.set $p (i32.add (local.get $p) (i32.const 24)))
        (local.set $n (i32.sub (local.get $n) (i32.const 1)))
        (br $next)))
    (local.get $count))

  (func (export "run") (result i32)
    (local $s i32) (local $w i32)
    ;; 1. screen-size → (w, h) > 0
    (call $screen (i32.const 256))
    (if (i32.or (i32.eqz (i32.load (i32.const 256))) (i32.eqz (i32.load (i32.const 260))))
      (then (return (call $fail (i32.const 1)))))

    ;; 2. desktop() → ok; 3. de novo → err("a área de trabalho já existe")
    (call $desktop (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 2)))))
    (call $desktop (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail (i32.const 3)))))
    (call $log_err (i32.const 256))

    ;; 4. surface.create("janela", 64, 32) → ok(s)
    (call $create (i32.const 32) (i32.const 6) (i32.const 64) (i32.const 32) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 4)))))
    (local.set $s (i32.load (i32.const 260)))

    ;; 5. windows(): uma janela deste app, título "janela", com o foco
    (if (i32.ne (call $mine) (i32.const 1)) (then (return (call $fail (i32.const 5)))))
    (local.set $w (global.get $found))
    (if (i32.ne (i32.load offset=16 (local.get $w)) (i32.const 6))
      (then (return (call $fail (i32.const 6)))))
    (if (i32.ne (i32.load (i32.load offset=12 (local.get $w))) (i32.load (i32.const 32)))
      (then (return (call $fail (i32.const 7)))))
    (if (i32.eqz (i32.load8_u offset=20 (local.get $w))) (then (return (call $fail (i32.const 8)))))
    (call $log (i32.const 2) (i32.const 48) (i32.const 16))

    ;; 6. focus(id) → ok
    (call $focus (i32.load (local.get $w)) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 9)))))
    (call $log (i32.const 2) (i32.const 64) (i32.const 7))

    ;; 7. focus(9999) → err("janela inexistente: 9999")
    (call $focus (i32.const 9999) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail (i32.const 10)))))
    (call $log_err (i32.const 256))

    ;; 8. destroy(s) → nenhuma janela deste app
    (call $destroy (local.get $s))
    (if (i32.ne (call $mine) (i32.const 0)) (then (return (call $fail (i32.const 11)))))
    (call $log (i32.const 2) (i32.const 80) (i32.const 9))

    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
