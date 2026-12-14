;; Conformance U0 — exitcode (capabilities `log`, `proc`)
;; Com os apps "conf-ok0", "conf-exit3" e "conf-falha" instalados (ver os .wat de apoio), espera-se
;; nas duas edições, via proc.spawn + proc.wait-code:
;;   logs: "ok0=0", "exit3=3", "falha=1"
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "spawn" (func $spawn (param i32 i32 i32 i32 i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "wait-code" (func $wait (param i32 i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))
  (data (i32.const 16) "conf-ok0")      ;; 8
  (data (i32.const 32) "conf-exit3")    ;; 10
  (data (i32.const 48) "conf-falha")    ;; 10
  (data (i32.const 64) "ok0=0")
  (data (i32.const 80) "exit3=3")
  (data (i32.const 96) "falha=1")
  (data (i32.const 112) "erro")

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $fail (result i32)
    (call $log (i32.const 4) (i32.const 112) (i32.const 4))
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 112))
    (i32.store (i32.const 520) (i32.const 4))
    (i32.const 512))

  ;; Inicia o app (ptr, len), espera e confere o código; registra `msg` se bater.
  (func $check (param $name i32) (param $nlen i32) (param $want i32) (param $msg i32) (param $mlen i32) (result i32)
    (local $pid i32)
    (call $spawn (local.get $name) (local.get $nlen) (i32.const 0) (i32.const 0)
                 (i32.const 0) (i32.const 0) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (i32.const 0))))
    (local.set $pid (i32.load (i32.const 260)))
    (call $wait (local.get $pid) (i32.const 5000) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (i32.const 0))))
    (if (i32.ne (i32.load8_u (i32.const 260)) (local.get $want)) (then (return (i32.const 0))))
    (call $log (i32.const 2) (local.get $msg) (local.get $mlen))
    (i32.const 1))

  (func (export "run") (result i32)
    (if (i32.eqz (call $check (i32.const 16) (i32.const 8) (i32.const 0) (i32.const 64) (i32.const 5)))
      (then (return (call $fail))))
    (if (i32.eqz (call $check (i32.const 32) (i32.const 10) (i32.const 3) (i32.const 80) (i32.const 7)))
      (then (return (call $fail))))
    (if (i32.eqz (call $check (i32.const 48) (i32.const 10) (i32.const 1) (i32.const 96) (i32.const 7)))
      (then (return (call $fail))))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
