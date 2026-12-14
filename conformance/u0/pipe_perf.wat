;; Conformance U0 — pipe_perf (capabilities `log`, `proc`, `ipc`)
;; Inicia o app "conf-flood" com a saída ligada a um canal e esvazia o canal até fechar.
;; Esperado nas duas edições: log "pipe=16777216" se chegaram 16 MiB, senão "pipe=errado".
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "channel" (func $channel (param i32)))
  (import "sora:app/ipc@0.2.0" "recv" (func $recv (param i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "spawn-io"
    (func $spawn (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "wait-code" (func $wait (param i32 i32 i32)))
  (memory (export "memory") 3)
  (data (i32.const 16) "conf-flood")      ;; 10
  (data (i32.const 32) "pipe=16777216")   ;; 13
  (data (i32.const 64) "pipe=errado")     ;; 11

  ;; Só o tamanho das mensagens interessa: todas caem no mesmo buffer de 64 KiB.
  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32) (i32.const 4096))

  (func (export "run") (result i32)
    (local $a i32) (local $b i32) (local $total i32) (local $pid i32)
    (call $channel (i32.const 256))
    (local.set $a (i32.load (i32.const 260)))
    (local.set $b (i32.load (i32.const 264)))
    (call $spawn (i32.const 16) (i32.const 10) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0)
                 (i32.const 0) (i32.const 0) (i32.const 1) (local.get $b) (i32.const 0) (i32.const 0)
                 (i32.const 256))
    (local.set $pid (i32.load (i32.const 260)))
    (loop $again
      (call $recv (local.get $a) (i32.const 10000) (i32.const 256))
      (if (i32.eqz (i32.load8_u (i32.const 256)))
        (then
          (if (i32.load8_u (i32.const 260))
            (then
              (local.set $total (i32.add (local.get $total) (i32.load (i32.const 268))))
              (br $again))))))
    (call $wait (local.get $pid) (i32.const 5000) (i32.const 256))
    (if (i32.eq (local.get $total) (i32.const 16777216))
      (then (call $log (i32.const 2) (i32.const 32) (i32.const 13)))
      (else (call $log (i32.const 4) (i32.const 64) (i32.const 11))))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
