;; Conformance U4 — net (capabilities `log`, `net`): `sora:app/net` sobre loopback.
;; Esperado nas duas edições, logs: "ola", "pong!", "eof", "udp", "127.0.0.1", "recusada"
;; (TCP ida e volta, fim do fluxo ao fechar, UDP, resolve de `localhost`, conexão recusada).
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/net@0.2.0" "resolve" (func $resolve (param i32 i32 i32 i32)))
  (import "sora:app/net@0.2.0" "tcp-connect" (func $connect (param i32 i32 i32 i32 i32)))
  (import "sora:app/net@0.2.0" "tcp-listen" (func $listen (param i32 i32)))
  (import "sora:app/net@0.2.0" "tcp-accept" (func $accept (param i32 i32 i32)))
  (import "sora:app/net@0.2.0" "tcp-send" (func $send (param i32 i32 i32 i32)))
  (import "sora:app/net@0.2.0" "tcp-recv" (func $recv (param i32 i32 i32 i32)))
  (import "sora:app/net@0.2.0" "udp-bind" (func $ubind (param i32 i32)))
  (import "sora:app/net@0.2.0" "udp-send-to" (func $usend (param i32 i32 i32 i32 i32 i32 i32)))
  (import "sora:app/net@0.2.0" "udp-recv-from" (func $urecv (param i32 i32 i32 i32)))
  (import "sora:app/net@0.2.0" "close" (func $close (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 16384))

  (data (i32.const 16) "localhost")   ;; 9
  (data (i32.const 32) "ola")         ;; 3
  (data (i32.const 48) "pong!")       ;; 5
  (data (i32.const 64) "eof")         ;; 3
  (data (i32.const 80) "127.0.0.1")   ;; 9
  (data (i32.const 96) "udp")         ;; 3
  (data (i32.const 112) "recusada")   ;; 8

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  ;; o resultado em 256 precisa ser `ok`; senão, trap
  (func $chk
    (if (i32.load8_u (i32.const 256)) (then unreachable)))

  (func (export "run") (result i32)
    (local $l i32) (local $c i32) (local $s i32) (local $a i32) (local $b i32)
    (call $listen (i32.const 47411) (i32.const 256)) (call $chk)
    (local.set $l (i32.load (i32.const 260)))
    (call $connect (i32.const 16) (i32.const 9) (i32.const 47411) (i32.const 1000) (i32.const 256)) (call $chk)
    (local.set $c (i32.load (i32.const 260)))
    (call $accept (local.get $l) (i32.const 1000) (i32.const 256)) (call $chk)
    (local.set $s (i32.load (i32.const 260)))

    (call $send (local.get $c) (i32.const 32) (i32.const 3) (i32.const 256)) (call $chk)
    (if (i32.ne (i32.load (i32.const 260)) (i32.const 3)) (then unreachable))
    (call $recv (local.get $s) (i32.const 16) (i32.const 1000) (i32.const 256)) (call $chk)
    (if (i32.ne (i32.load (i32.const 264)) (i32.const 3)) (then unreachable))
    (call $log (i32.const 2) (i32.load (i32.const 260)) (i32.load (i32.const 264)))

    (call $send (local.get $s) (i32.const 48) (i32.const 5) (i32.const 256)) (call $chk)
    (call $recv (local.get $c) (i32.const 16) (i32.const 1000) (i32.const 256)) (call $chk)
    (if (i32.ne (i32.load (i32.const 264)) (i32.const 5)) (then unreachable))
    (call $log (i32.const 2) (i32.load (i32.const 260)) (i32.load (i32.const 264)))

    ;; fechar um lado → o outro lê lista vazia (fim do fluxo)
    (call $close (local.get $c))
    (call $recv (local.get $s) (i32.const 16) (i32.const 1000) (i32.const 256)) (call $chk)
    (if (i32.ne (i32.load (i32.const 264)) (i32.const 0)) (then unreachable))
    (call $log (i32.const 2) (i32.const 64) (i32.const 3))
    (call $close (local.get $s))
    (call $close (local.get $l))

    ;; UDP: a → b
    (call $ubind (i32.const 47412) (i32.const 256)) (call $chk)
    (local.set $a (i32.load (i32.const 260)))
    (call $ubind (i32.const 47413) (i32.const 256)) (call $chk)
    (local.set $b (i32.load (i32.const 260)))
    (call $usend (local.get $a) (i32.const 80) (i32.const 9) (i32.const 47413)
      (i32.const 96) (i32.const 3) (i32.const 256)) (call $chk)
    (call $urecv (local.get $b) (i32.const 16) (i32.const 1000) (i32.const 256)) (call $chk)
    (if (i32.ne (i32.load16_u (i32.const 268)) (i32.const 47412)) (then unreachable))
    (if (i32.ne (i32.load (i32.const 276)) (i32.const 3)) (then unreachable))
    (call $log (i32.const 2) (i32.load (i32.const 272)) (i32.load (i32.const 276)))
    (call $close (local.get $a))
    (call $close (local.get $b))

    ;; resolve
    (call $resolve (i32.const 16) (i32.const 9) (i32.const 1000) (i32.const 256)) (call $chk)
    (call $log (i32.const 2) (i32.load (i32.const 260)) (i32.load (i32.const 264)))

    ;; porta sem ninguém ouvindo: erro
    (call $connect (i32.const 80) (i32.const 9) (i32.const 47419) (i32.const 1000) (i32.const 256))
    (if (i32.ne (i32.load8_u (i32.const 256)) (i32.const 1)) (then unreachable))
    (call $log (i32.const 2) (i32.const 112) (i32.const 8))

    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
