;; Conformance H1c — filho (app "xferchild", capabilities `ipc` e `fs`): recebe um handle de
;; arquivo pela ponta herdada, confere que só pode ler e responde "ok" (ou "no").
(module
  (import "sora:app/handle@0.2.0" "read" (func $read (param i32 i64 i32 i32)))
  (import "sora:app/handle@0.2.0" "write" (func $write (param i32 i64 i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "send" (func $send (param i32 i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "recv-handle" (func $recv_handle (param i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "inherited" (func $inherited (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "ok")
  (data (i32.const 32) "no")
  (data (i32.const 48) "zzzz")

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  ;; responde com os 2 bytes em $msg e sai ok
  (func $reply (param $end i32) (param $msg i32) (result i32)
    (call $send (local.get $end) (local.get $msg) (i32.const 2) (i32.const 256))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))

  (func (export "run") (result i32)
    (local $e i32) (local $g i32)
    (call $inherited (i32.const 256))
    (if (i32.ne (i32.load (i32.const 260)) (i32.const 1)) (then (return (i32.const 512))))
    (local.set $e (i32.load (i32.load (i32.const 256))))
    (call $recv_handle (local.get $e) (i32.const 5000) (i32.const 256))
    (if (i32.or (i32.load8_u (i32.const 256)) (i32.eqz (i32.load8_u (i32.const 260))))
      (then (return (call $reply (local.get $e) (i32.const 32)))))
    (local.set $g (i32.load (i32.const 264)))
    ;; gravar é recusado (só leitura)
    (call $write (local.get $g) (i64.const 0) (i32.const 48) (i32.const 4) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $reply (local.get $e) (i32.const 32)))))
    ;; ler "ab" funciona
    (call $read (local.get $g) (i64.const 0) (i32.const 2) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $reply (local.get $e) (i32.const 32)))))
    (if (i32.ne (i32.load16_u (i32.load (i32.const 260))) (i32.const 0x6261))
      (then (return (call $reply (local.get $e) (i32.const 32)))))
    (call $reply (local.get $e) (i32.const 16)))
)
