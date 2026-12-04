;; Conformance A4a — parent (capabilities `log`, `proc`, `ipc`)
;; Com o app "pong" instalado (capabilities `ipc`), espera-se nas duas edições:
;;   logs: "recebeu pong", "filho terminou", "canal fechado",
;;         "ponta inválida: 2", "app não encontrado: nada"
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "channel" (func $channel (param i32)))
  (import "sora:app/ipc@0.2.0" "send" (func $send (param i32 i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "recv" (func $recv (param i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "spawn" (func $spawn (param i32 i32 i32 i32 i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "wait" (func $wait (param i32 i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "pong")            ;; 4 — nome do app e a resposta
  (data (i32.const 32) "ping")            ;; 4
  (data (i32.const 48) "recebeu pong")    ;; 12
  (data (i32.const 64) "filho terminou")  ;; 14
  (data (i32.const 80) "nada")            ;; 4
  (data (i32.const 96) "falhou")          ;; 6

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  ;; err("falhou") do próprio app, com um código de onde parou em 523.
  (func $fail (param $where i32) (result i32)
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 96))
    (i32.store (i32.const 520) (i32.const 6))
    (call $log (i32.const 4) (i32.const 96) (i32.const 6))
    (i32.store (i32.const 700) (local.get $where))
    (i32.const 512))

  ;; Registra a string de erro de um result<_, string> em $ret (ptr @4, len @8).
  (func $log_err (param $ret i32)
    (call $log (i32.const 2) (i32.load offset=4 (local.get $ret)) (i32.load offset=8 (local.get $ret))))

  (func (export "run") (result i32)
    (local $a i32) (local $b i32) (local $pid i32)
    ;; 1. channel → ok((a, b))
    (call $channel (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 1)))))
    (local.set $a (i32.load (i32.const 260)))
    (local.set $b (i32.load (i32.const 264)))

    ;; 2. send(a, "ping") → ok
    (call $send (local.get $a) (i32.const 32) (i32.const 4) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 2)))))

    ;; 3. spawn("pong", [], [b]) → ok(pid)
    (i32.store (i32.const 600) (local.get $b))
    (call $spawn (i32.const 16) (i32.const 4) (i32.const 0) (i32.const 0)
                 (i32.const 600) (i32.const 1) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then
      (call $log_err (i32.const 256))
      (return (call $fail (i32.const 3)))))
    (local.set $pid (i32.load (i32.const 260)))

    ;; 4. recv(a, 5000) → ok(some("pong"))
    (call $recv (local.get $a) (i32.const 5000) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail (i32.const 4)))))
    (if (i32.eqz (i32.load8_u (i32.const 260))) (then (return (call $fail (i32.const 5)))))
    (if (i32.ne (i32.load (i32.const 268)) (i32.const 4)) (then (return (call $fail (i32.const 6)))))
    (if (i32.ne (i32.load (i32.load (i32.const 264))) (i32.load (i32.const 16)))
      (then (return (call $fail (i32.const 7)))))
    (call $log (i32.const 2) (i32.const 48) (i32.const 12))

    ;; 5. wait(pid, 5000) → some(ok)
    (call $wait (local.get $pid) (i32.const 5000) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail (i32.const 8)))))
    (if (i32.load8_u (i32.const 260)) (then
      (call $log (i32.const 4) (i32.load (i32.const 264)) (i32.load (i32.const 268)))
      (return (call $fail (i32.const 9)))))
    (call $log (i32.const 2) (i32.const 64) (i32.const 14))

    ;; 6. recv(a, 0) depois que o filho saiu → err("canal fechado")
    (call $recv (local.get $a) (i32.const 0) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail (i32.const 10)))))
    (call $log_err (i32.const 256))

    ;; 7. send(b, ...) — b foi para o filho → err("ponta inválida: 2")
    (call $send (local.get $b) (i32.const 32) (i32.const 4) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail (i32.const 11)))))
    (call $log_err (i32.const 256))

    ;; 8. spawn("nada", [], []) → err("app não encontrado: nada")
    (call $spawn (i32.const 80) (i32.const 4) (i32.const 0) (i32.const 0)
                 (i32.const 0) (i32.const 0) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail (i32.const 12)))))
    (call $log_err (i32.const 256))

    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
