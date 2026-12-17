;; Conformance H1d — filho (app "surfchild", capabilities `gfx` e `ipc`): recebe duas superfícies
;; emprestadas (A só com `present`, B com `present` e `destroy`), confere os direitos e responde
;; "ok" (ou "no").
(module
  (import "sora:app/surface@0.2.0" "present" (func $present (param i32 i32 i32 i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "destroy" (func $destroy (param i32)))
  (import "sora:app/ipc@0.2.0" "send" (func $send (param i32 i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "send-surface" (func $send_surface (param i32 i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "recv-surface" (func $recv_surface (param i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "inherited" (func $inherited (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "ok")
  (data (i32.const 32) "no")

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $reply (param $end i32) (param $msg i32) (result i32)
    (call $send (local.get $end) (local.get $msg) (i32.const 2) (i32.const 256))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))

  (func (export "run") (result i32)
    (local $e i32) (local $a i32) (local $b i32) (local $good i32)
    (call $inherited (i32.const 256))
    (if (i32.ne (i32.load (i32.const 260)) (i32.const 1)) (then (return (i32.const 512))))
    (local.set $e (i32.load (i32.load (i32.const 256))))
    (block $bad
      ;; A e B chegam como ids emprestados
      (call $recv_surface (local.get $e) (i32.const 5000) (i32.const 256))
      (br_if $bad (i32.load8_u (i32.const 256)))
      (br_if $bad (i32.eqz (i32.load8_u (i32.const 260))))
      (local.set $a (i32.load (i32.const 264)))
      (call $recv_surface (local.get $e) (i32.const 5000) (i32.const 256))
      (br_if $bad (i32.load8_u (i32.const 256)))
      (br_if $bad (i32.eqz (i32.load8_u (i32.const 260))))
      (local.set $b (i32.load (i32.const 264)))
      ;; apresentar nas duas funciona (16x16 BGRA = 1024 bytes de zeros em 2048)
      (call $present (local.get $a) (i32.const 2048) (i32.const 1024) (i32.const 0) (i32.const 0) (i32.const 256))
      (br_if $bad (i32.load8_u (i32.const 256)))
      (call $present (local.get $b) (i32.const 2048) (i32.const 1024) (i32.const 0) (i32.const 0) (i32.const 256))
      (br_if $bad (i32.load8_u (i32.const 256)))
      ;; tamanho errado: erro
      (call $present (local.get $a) (i32.const 2048) (i32.const 1000) (i32.const 0) (i32.const 0) (i32.const 256))
      (br_if $bad (i32.eqz (i32.load8_u (i32.const 256))))
      ;; sem `transfer`: não passa adiante nenhuma das duas
      (call $send_surface (local.get $e) (local.get $a) (i32.const 1) (i32.const 256))
      (br_if $bad (i32.eqz (i32.load8_u (i32.const 256))))
      (call $send_surface (local.get $e) (local.get $b) (i32.const 1) (i32.const 256))
      (br_if $bad (i32.eqz (i32.load8_u (i32.const 256))))
      ;; destroy de A (sem o direito) só solta o id: apresentar de novo é erro
      (call $destroy (local.get $a))
      (call $present (local.get $a) (i32.const 2048) (i32.const 1024) (i32.const 0) (i32.const 0) (i32.const 256))
      (br_if $bad (i32.eqz (i32.load8_u (i32.const 256))))
      ;; destroy de B (com o direito) destrói a janela do dono
      (call $destroy (local.get $b))
      (local.set $good (i32.const 1)))
    (call $reply (local.get $e)
      (select (i32.const 16) (i32.const 32) (local.get $good))))
)
