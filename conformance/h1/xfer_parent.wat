;; Conformance H1c — pai (capabilities `log`, `fs`, `ipc`, `proc`), com o app "xferchild" instalado
;; (capabilities `ipc` e `fs`). A pasta pessoal não pode ter `h8.txt`. O pai cria o arquivo, passa
;; só a leitura ao filho pelo IPC, e o filho confere que lê e não grava. Esperado nas duas
;; edições: logs "filho leu e não gravou", "transfer 2p ok"; run() → ok.
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/fs@0.2.0" "remove" (func $remove (param i32 i32 i32)))
  (import "sora:app/handle@0.2.0" "open" (func $open (param i32 i32 i32 i32 i32)))
  (import "sora:app/handle@0.2.0" "write" (func $write (param i32 i64 i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "channel" (func $channel (param i32)))
  (import "sora:app/ipc@0.2.0" "recv" (func $recv (param i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "send-handle" (func $send_handle (param i32 i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "spawn" (func $spawn (param i32 i32 i32 i32 i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "wait" (func $wait (param i32 i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "h8.txt")                    ;; 6
  (data (i32.const 32) "xferchild")                 ;; 9
  (data (i32.const 48) "abcd")                      ;; 4
  (data (i32.const 64) "filho leu e não gravou")    ;; 23 bytes (ã e ú... ver abaixo)
  (data (i32.const 96) "transfer 2p ok")            ;; 14
  (data (i32.const 128) "falhou")                   ;; 6

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $fail (param $where i32) (result i32)
    (call $log (i32.const 4) (i32.const 128) (i32.const 6))
    (i32.store (i32.const 700) (local.get $where))
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 128))
    (i32.store (i32.const 520) (i32.const 6))
    (i32.const 512))

  (func (export "run") (result i32)
    (local $a i32) (local $b i32) (local $h i32) (local $pid i32)
    (call $channel (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 1)))))
    (local.set $a (i32.load (i32.const 260)))
    (local.set $b (i32.load (i32.const 264)))

    ;; h8.txt com todos os direitos (15), criando, com "abcd"
    (call $open (i32.const 16) (i32.const 6) (i32.const 15) (i32.const 1) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 2)))))
    (local.set $h (i32.load (i32.const 260)))
    (call $write (local.get $h) (i64.const 0) (i32.const 48) (i32.const 4) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 3)))))

    ;; passa só a leitura (1) pela ponta a
    (call $send_handle (local.get $a) (local.get $h) (i32.const 1) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 4)))))

    ;; inicia o filho com a ponta b
    (i32.store (i32.const 600) (local.get $b))
    (call $spawn (i32.const 32) (i32.const 9) (i32.const 0) (i32.const 0)
                 (i32.const 600) (i32.const 1) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 5)))))
    (local.set $pid (i32.load (i32.const 260)))

    ;; o filho responde "ok" (0x6B6F)
    (call $recv (local.get $a) (i32.const 5000) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 6)))))
    (if (i32.eqz (i32.load8_u (i32.const 260))) (then (return (call $fail (i32.const 7)))))
    (if (i32.ne (i32.load16_u (i32.load (i32.const 264))) (i32.const 0x6B6F))
      (then (return (call $fail (i32.const 8)))))
    (call $log (i32.const 2) (i32.const 64) (i32.const 23))

    ;; o filho termina bem
    (call $wait (local.get $pid) (i32.const 5000) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail (i32.const 9)))))
    (if (i32.load8_u (i32.const 260)) (then (return (call $fail (i32.const 10)))))

    (call $remove (i32.const 16) (i32.const 6) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 11)))))
    (call $log (i32.const 2) (i32.const 96) (i32.const 14))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
