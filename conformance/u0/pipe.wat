;; Conformance U0 — pipe (capabilities `log`, `proc`, `ipc`)
;; Com o app "conf-stdio" instalado (stdio.wat, capability `term`), o pai liga a entrada,
;; a saída e o erro padrão dele a três canais (proc.spawn-io) e espera, nas duas edições:
;;   logs: "stdout=ola\nabc\nde\nfim\n", "stderr=falha\n", "codigo=0"
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "channel" (func $channel (param i32)))
  (import "sora:app/ipc@0.2.0" "send" (func $send (param i32 i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "recv" (func $recv (param i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "close" (func $close (param i32)))
  (import "sora:app/proc@0.2.0" "spawn-io"
    (func $spawn (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "wait-code" (func $wait (param i32 i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 16384))

  (data (i32.const 16) "conf-stdio")      ;; 10
  (data (i32.const 32) "abc\n")           ;; 4
  (data (i32.const 48) "de\n")            ;; 3
  (data (i32.const 64) "codigo=0")        ;; 8
  (data (i32.const 80) "erro")            ;; 4
  (data (i32.const 4096) "stdout=")       ;; 7
  (data (i32.const 6144) "stderr=")       ;; 7

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $fail (result i32)
    (call $log (i32.const 4) (i32.const 80) (i32.const 4))
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 80))
    (i32.store (i32.const 520) (i32.const 4))
    (i32.const 512))

  ;; Lê `end` até fechar, juntando as mensagens a partir de $base + 7; devolve o tamanho total
  ;; (com o prefixo de 7 bytes).
  (func $drain (param $end i32) (param $base i32) (result i32)
    (local $len i32) (local $n i32)
    (local.set $len (i32.const 7))
    (loop $again
      (call $recv (local.get $end) (i32.const 5000) (i32.const 256))
      (if (i32.eqz (i32.load8_u (i32.const 256)))            ;; ok
        (then
          (if (i32.load8_u (i32.const 260))                  ;; some(msg)
            (then
              (local.set $n (i32.load (i32.const 268)))
              (memory.copy (i32.add (local.get $base) (local.get $len))
                           (i32.load (i32.const 264)) (local.get $n))
              (local.set $len (i32.add (local.get $len) (local.get $n)))
              (br $again))))))
    (local.get $len))

  (func (export "run") (result i32)
    (local $a1 i32) (local $b1 i32) (local $a2 i32) (local $b2 i32) (local $a3 i32) (local $b3 i32)
    (local $pid i32)
    (call $channel (i32.const 256)) (local.set $a1 (i32.load (i32.const 260))) (local.set $b1 (i32.load (i32.const 264)))
    (call $channel (i32.const 256)) (local.set $a2 (i32.load (i32.const 260))) (local.set $b2 (i32.load (i32.const 264)))
    (call $channel (i32.const 256)) (local.set $a3 (i32.load (i32.const 260))) (local.set $b3 (i32.load (i32.const 264)))

    ;; Entrada do filho: "abc\n", "de\n" e fim (fecha a ponta do pai).
    (call $send (local.get $a1) (i32.const 32) (i32.const 4) (i32.const 256))
    (call $send (local.get $a1) (i32.const 48) (i32.const 3) (i32.const 256))
    (call $close (local.get $a1))

    ;; spawn-io("conf-stdio", [], [], {stdin: some(b1), stdout: some(b2), stderr: some(b3)})
    (call $spawn (i32.const 16) (i32.const 10) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)
                 (i32.const 1) (local.get $b1) (i32.const 1) (local.get $b2) (i32.const 1) (local.get $b3)
                 (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (local.set $pid (i32.load (i32.const 260)))

    (call $log (i32.const 2) (i32.const 4096) (call $drain (local.get $a2) (i32.const 4096)))
    (call $log (i32.const 2) (i32.const 6144) (call $drain (local.get $a3) (i32.const 6144)))

    ;; wait-code → some({code: 0, message: none})
    (call $wait (local.get $pid) (i32.const 5000) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail))))
    (if (i32.load8_u (i32.const 260)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 64) (i32.const 8))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
