;; Conformance I5c — storage.write (capabilities `log`, `storage`, `disk-write`)
;; Procura o disco `scratch` (setor 0 = "SORASCRT", 2048 setores) e o de conformance
;; (setor 0 = "SORACONF"), grava 2 setores no primeiro, lê de volta e confere os erros.
;; Logs esperados, nas duas edições:
;;   "gravou e leu igual", "tamanho inválido: 100", "fora do disco: lba 2048",
;;   "disco protegido contra escrita"
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/storage@0.2.0" "disks" (func $disks (param i32)))
  (import "sora:app/storage@0.2.0" "read" (func $read (param i32 i64 i32 i32)))
  (import "sora:app/storage@0.2.0" "write" (func $write (param i32 i64 i32 i32 i32)))
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 16384))

  (data (i32.const 16) "SORASCRT")             ;; 8
  (data (i32.const 32) "SORACONF")             ;; 8
  (data (i32.const 48) "gravou e leu igual")   ;; 18
  (data (i32.const 80) "falhou")               ;; 6

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $fail (result i32)
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 80))
    (i32.store (i32.const 520) (i32.const 6))
    (i32.const 512))

  (func $log_err (param $ret i32)
    (call $log (i32.const 2) (i32.load offset=4 (local.get $ret)) (i32.load offset=8 (local.get $ret))))

  ;; id do primeiro disco cujo setor 0 começa com os 8 bytes em $marker; -1 se não houver.
  (func $find (param $marker i32) (result i32)
    (local $arr i32) (local $n i32) (local $i i32) (local $e i32)
    (call $disks (i32.const 256))
    (local.set $arr (i32.load (i32.const 256)))
    (local.set $n (i32.load (i32.const 260)))
    (block $fim
      (loop $disco
        (br_if $fim (i32.ge_u (local.get $i) (local.get $n)))
        (local.set $e (i32.add (local.get $arr) (i32.mul (local.get $i) (i32.const 32))))
        (call $read (i32.load (local.get $e)) (i64.const 0) (i32.const 1) (i32.const 272))
        (if (i32.eqz (i32.load8_u (i32.const 272)))
          (then
            (if (i64.eq (i64.load (i32.load (i32.const 276))) (i64.load (local.get $marker)))
              (then (return (i32.load (local.get $e)))))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $disco)))
    (i32.const -1))

  (func (export "run") (result i32)
    (local $s i32) (local $c i32) (local $i i32) (local $p i32)
    (local.set $s (call $find (i32.const 16)))
    (local.set $c (call $find (i32.const 32)))
    (if (i32.lt_s (local.get $s) (i32.const 0)) (then (return (call $fail))))
    (if (i32.lt_s (local.get $c) (i32.const 0)) (then (return (call $fail))))

    ;; 1024 bytes 0xA5 em 4096
    (loop $enche
      (i64.store (i32.add (i32.const 4096) (i32.mul (local.get $i) (i32.const 8)))
                 (i64.const -6510615555426900571))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br_if $enche (i32.lt_u (local.get $i) (i32.const 128))))

    ;; grava 2 setores no LBA 8 e lê de volta
    (call $write (local.get $s) (i64.const 8) (i32.const 4096) (i32.const 1024) (i32.const 272))
    (if (i32.load8_u (i32.const 272)) (then (return (call $fail))))
    (call $read (local.get $s) (i64.const 8) (i32.const 2) (i32.const 288))
    (if (i32.load8_u (i32.const 288)) (then (return (call $fail))))
    (if (i32.ne (i32.load (i32.const 296)) (i32.const 1024)) (then (return (call $fail))))
    (local.set $p (i32.load (i32.const 292)))
    (if (i64.ne (i64.load (local.get $p)) (i64.const -6510615555426900571)) (then (return (call $fail))))
    (if (i64.ne (i64.load offset=1016 (local.get $p)) (i64.const -6510615555426900571)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 48) (i32.const 18))

    ;; erros
    (call $write (local.get $s) (i64.const 8) (i32.const 4096) (i32.const 100) (i32.const 272))
    (if (i32.eqz (i32.load8_u (i32.const 272))) (then (return (call $fail))))
    (call $log_err (i32.const 272))
    (call $write (local.get $s) (i64.const 2048) (i32.const 4096) (i32.const 512) (i32.const 272))
    (if (i32.eqz (i32.load8_u (i32.const 272))) (then (return (call $fail))))
    (call $log_err (i32.const 272))
    (call $write (local.get $c) (i64.const 8) (i32.const 4096) (i32.const 512) (i32.const 272))
    (if (i32.eqz (i32.load8_u (i32.const 272))) (then (return (call $fail))))
    (call $log_err (i32.const 272))

    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
