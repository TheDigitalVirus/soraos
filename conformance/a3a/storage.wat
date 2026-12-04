;; Conformance A3a — storage (capabilities `log`, `storage`)
;; Procura, entre os discos, o de conformance (setor 0 começa com "SORACONF",
;; 8192 setores; `sora_parts::conformance_image`) e confere leituras e erros.
;; Logs esperados, nas duas edições:
;;   "achou conf", "fora do disco: lba 8192", "disco não existe: 99",
;;   "quantidade inválida: 0", "gpt ok"
;; disk-info (32 bytes): id @0, name @4, sectors (u64) @16, read-only @24.
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/storage@0.2.0" "disks" (func $disks (param i32)))
  (import "sora:app/storage@0.2.0" "read" (func $read (param i32 i64 i32 i32)))
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "SORACONF")    ;; 8
  (data (i32.const 32) "EFI PART")    ;; 8
  (data (i32.const 48) "achou conf")  ;; 10
  (data (i32.const 64) "gpt ok")      ;; 6
  (data (i32.const 80) "falhou")      ;; 6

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

  ;; 8 bytes iguais?
  (func $eq8 (param $a i32) (param $b i32) (result i32)
    (i64.eq (i64.load (local.get $a)) (i64.load (local.get $b))))

  (func $log_err (param $ret i32)
    (call $log (i32.const 2) (i32.load offset=4 (local.get $ret)) (i32.load offset=8 (local.get $ret))))

  (func (export "run") (result i32)
    (local $arr i32) (local $n i32) (local $i i32) (local $e i32) (local $id i32)
    (local.set $id (i32.const -1))
    (call $disks (i32.const 256))
    (local.set $arr (i32.load (i32.const 256)))
    (local.set $n (i32.load (i32.const 260)))
    (block $achou
      (loop $disco
        (br_if $achou (i32.ge_u (local.get $i) (local.get $n)))
        (local.set $e (i32.add (local.get $arr) (i32.mul (local.get $i) (i32.const 32))))
        (call $read (i32.load (local.get $e)) (i64.const 0) (i32.const 1) (i32.const 272))
        (if (i32.eqz (i32.load8_u (i32.const 272)))
          (then
            (if (call $eq8 (i32.load (i32.const 276)) (i32.const 16))
              (then
                (local.set $id (i32.load (local.get $e)))
                (br $achou)))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $disco)))
    (if (i32.lt_s (local.get $id) (i32.const 0)) (then (return (call $fail))))
    (if (i64.ne (i64.load offset=16 (local.get $e)) (i64.const 8192)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 48) (i32.const 10))

    ;; erros
    (call $read (local.get $id) (i64.const 8192) (i32.const 1) (i32.const 272))
    (if (i32.eqz (i32.load8_u (i32.const 272))) (then (return (call $fail))))
    (call $log_err (i32.const 272))
    (call $read (i32.const 99) (i64.const 0) (i32.const 1) (i32.const 272))
    (if (i32.eqz (i32.load8_u (i32.const 272))) (then (return (call $fail))))
    (call $log_err (i32.const 272))
    (call $read (local.get $id) (i64.const 0) (i32.const 0) (i32.const 272))
    (if (i32.eqz (i32.load8_u (i32.const 272))) (then (return (call $fail))))
    (call $log_err (i32.const 272))

    ;; LBA 1 = cabeçalho GPT
    (call $read (local.get $id) (i64.const 1) (i32.const 1) (i32.const 272))
    (if (i32.load8_u (i32.const 272)) (then (return (call $fail))))
    (if (i32.ne (i32.load (i32.const 280)) (i32.const 512)) (then (return (call $fail))))
    (if (i32.eqz (call $eq8 (i32.load (i32.const 276)) (i32.const 32))) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 64) (i32.const 6))

    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
