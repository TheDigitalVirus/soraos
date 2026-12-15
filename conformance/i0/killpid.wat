;; Conformance I0 — kill-pid (capabilities `log`, `proc`, `proc-admin`, `sysinfo`; o filho `conf-loop` instalado)
;; Procura o pid de "conf-loop" em sysinfo.procs e chama kill-pid. Esperado:
;;   Core:           log "kill-pid=ok" (o filho acaba com código 1 em wait-code)
;;   Linux Edition:  log "kill-pid=erro" (o pid é do host: "encerrar por pid só existe no SORAOS Core")
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "spawn" (func $spawn (param i32 i32 i32 i32 i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "kill" (func $kill (param i32 i32)))
  (import "sora:app/proc@0.2.0" "kill-pid" (func $killpid (param i32 i32)))
  (import "sora:app/proc@0.2.0" "wait-code" (func $wait (param i32 i32 i32)))
  (import "sora:app/sysinfo@0.2.0" "procs" (func $procs (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))
  (data (i32.const 16) "conf-loop")   ;; 9
  (data (i32.const 96) "kill-pid=ok")   ;; 11
  (data (i32.const 112) "kill-pid=erro") ;; 13
  (data (i32.const 128) "erro")

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $fail (result i32)
    (call $log (i32.const 4) (i32.const 128) (i32.const 4))
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 128))
    (i32.store (i32.const 520) (i32.const 4))
    (i32.const 512))

  (func $eq (param $a i32) (param $b i32) (param $n i32) (result i32)
    (local $i i32)
    (block $out
      (loop $l
        (br_if $out (i32.ge_u (local.get $i) (local.get $n)))
        (if (i32.ne (i32.load8_u (i32.add (local.get $a) (local.get $i)))
                    (i32.load8_u (i32.add (local.get $b) (local.get $i))))
          (then (return (i32.const 0))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $l)))
    (i32.const 1))

  (func (export "run") (result i32)
    (local $job i32) (local $i i32) (local $n i32) (local $base i32) (local $ent i32)
    (local $found i32) (local $pid i32) (local $ok i32)
    (call $spawn (i32.const 16) (i32.const 9) (i32.const 0) (i32.const 0)
                 (i32.const 0) (i32.const 0) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (local.set $job (i32.load (i32.const 260)))
    ;; procura "conf-loop" em sysinfo.procs (itens de 32 bytes: nome @0, pid @8)
    (call $procs (i32.const 256))
    (local.set $base (i32.load (i32.const 256)))
    (local.set $n (i32.load (i32.const 260)))
    (block $done
      (loop $l
        (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
        (local.set $ent (i32.add (local.get $base) (i32.mul (local.get $i) (i32.const 32))))
        (if (i32.eq (i32.load (i32.add (local.get $ent) (i32.const 4))) (i32.const 9))
          (then
            (if (call $eq (i32.load (local.get $ent)) (i32.const 16) (i32.const 9))
              (then
                (local.set $found (i32.const 1))
                (local.set $pid (i32.load (i32.add (local.get $ent) (i32.const 8))))
                (br $done)))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $l)))
    ;; sem o filho na lista (Linux Edition): tenta um pid qualquer do host
    (if (i32.eqz (local.get $found)) (then (local.set $pid (i32.const 1))))
    (call $killpid (local.get $pid) (i32.const 256))
    (local.set $ok (i32.and (i32.eqz (i32.load8_u (i32.const 256))) (local.get $found)))
    ;; reaproveita o `kill` de filho para limpar (no-op no Core, onde já morreu)
    (call $kill (local.get $job) (i32.const 256))
    (call $wait (local.get $job) (i32.const 5000) (i32.const 256))
    (if (local.get $ok)
      (then (local.set $ok (i32.eq (i32.load8_u (i32.const 260)) (i32.const 1)))))
    (if (local.get $ok)
      (then (call $log (i32.const 2) (i32.const 96) (i32.const 11)))
      (else (call $log (i32.const 2) (i32.const 112) (i32.const 13))))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
