;; Conformance H1d — pai (capabilities `log`, `gfx`, `ipc`, `proc`, `wm`), com o app "surfchild"
;; instalado (capabilities `gfx` e `ipc`). Cria duas superfícies, passa A só com `present` e B com
;; `present`|`destroy`; o filho confere os direitos e destrói B. Só no Core. Esperado: logs
;; "direitos inválidos", "superfícies ok"; run() → ok.
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "create" (func $create (param i32 i32 i32 i32 i32)))
  (import "sora:app/wm@0.2.0" "windows" (func $windows (param i32)))
  (import "sora:app/ipc@0.2.0" "channel" (func $channel (param i32)))
  (import "sora:app/ipc@0.2.0" "recv" (func $recv (param i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "send-surface" (func $send_surface (param i32 i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "spawn" (func $spawn (param i32 i32 i32 i32 i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "wait" (func $wait (param i32 i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "h2a")            ;; 3
  (data (i32.const 32) "h2b")            ;; 3
  (data (i32.const 48) "surfchild")      ;; 9
  (data (i32.const 64) "superfícies ok") ;; 15 bytes
  (data (i32.const 96) "falhou")         ;; 6

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $fail (param $where i32) (result i32)
    (call $log (i32.const 4) (i32.const 96) (i32.const 6))
    (i32.store (i32.const 700) (local.get $where))
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 96))
    (i32.store (i32.const 520) (i32.const 6))
    (i32.const 512))

  (func $count (result i32)
    (call $windows (i32.const 256))
    (i32.load offset=4 (i32.const 256)))

  (func (export "run") (result i32)
    (local $a i32) (local $b i32) (local $sa i32) (local $sb i32) (local $pid i32) (local $n0 i32)
    (call $channel (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 1)))))
    (local.set $a (i32.load (i32.const 260)))
    (local.set $b (i32.load (i32.const 264)))
    (call $create (i32.const 16) (i32.const 3) (i32.const 16) (i32.const 16) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 2)))))
    (local.set $sa (i32.load (i32.const 260)))
    (call $create (i32.const 32) (i32.const 3) (i32.const 16) (i32.const 16) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 3)))))
    (local.set $sb (i32.load (i32.const 260)))
    (local.set $n0 (call $count))

    ;; direitos 0: recusado
    (call $send_surface (local.get $a) (local.get $sa) (i32.const 0) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail (i32.const 4)))))
    (call $log (i32.const 2) (i32.load (i32.const 260)) (i32.load (i32.const 264)))
    ;; A só com present (1); B com present|destroy (3)
    (call $send_surface (local.get $a) (local.get $sa) (i32.const 1) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 5)))))
    (call $send_surface (local.get $a) (local.get $sb) (i32.const 3) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 6)))))

    (i32.store (i32.const 600) (local.get $b))
    (call $spawn (i32.const 48) (i32.const 9) (i32.const 0) (i32.const 0)
                 (i32.const 600) (i32.const 1) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 7)))))
    (local.set $pid (i32.load (i32.const 260)))

    ;; o filho responde "ok" (0x6B6F) e termina bem
    (call $recv (local.get $a) (i32.const 5000) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 8)))))
    (if (i32.eqz (i32.load8_u (i32.const 260))) (then (return (call $fail (i32.const 9)))))
    (if (i32.ne (i32.load16_u (i32.load (i32.const 264))) (i32.const 0x6B6F))
      (then (return (call $fail (i32.const 10)))))
    (call $wait (local.get $pid) (i32.const 5000) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail (i32.const 11)))))
    (if (i32.load8_u (i32.const 260)) (then (return (call $fail (i32.const 12)))))

    ;; B foi destruída pelo filho (tinha `destroy`); A continua (só tinha `present`)
    (if (i32.ne (call $count) (i32.sub (local.get $n0) (i32.const 1)))
      (then (return (call $fail (i32.const 13)))))
    (call $log (i32.const 2) (i32.const 64) (i32.const 15))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
