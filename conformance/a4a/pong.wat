;; Conformance A4a — o app "pong" (capability `ipc`): recebe "ping" pela ponta
;; herdada e responde "pong". Ao sair, a ponta fecha.
(module
  (import "sora:app/ipc@0.2.0" "send" (func $send (param i32 i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "recv" (func $recv (param i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "inherited" (func $inherited (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "pong")
  (data (i32.const 32) "sem ponta")    ;; 9
  (data (i32.const 48) "sem ping")     ;; 8

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $err (param $p i32) (param $l i32) (result i32)
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (local.get $p))
    (i32.store (i32.const 520) (local.get $l))
    (i32.const 512))

  (func (export "run") (result i32)
    (local $h i32)
    ;; inherited() → [h]
    (call $inherited (i32.const 256))
    (if (i32.ne (i32.load (i32.const 260)) (i32.const 1))
      (then (return (call $err (i32.const 32) (i32.const 9)))))
    (local.set $h (i32.load (i32.load (i32.const 256))))
    ;; recv(h, 5000) → ok(some("ping"))
    (call $recv (local.get $h) (i32.const 5000) (i32.const 256))
    (if (i32.or (i32.load8_u (i32.const 256)) (i32.eqz (i32.load8_u (i32.const 260))))
      (then (return (call $err (i32.const 48) (i32.const 8)))))
    ;; send(h, "pong")
    (call $send (local.get $h) (i32.const 16) (i32.const 4) (i32.const 256))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
