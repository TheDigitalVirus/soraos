;; Conformance Y1 — sysinfo (capabilities `log` e `sysinfo`). Espera-se, nas duas edições:
;;   logs: "raiz ok", "volume ok", "só a pasta pessoal pode ser alterada", "stats ok", "sysinfo ok";
;;   run() → ok.
;; list → result<list<entry>, string>: disc @0, (ptr @4, len @8). volume → result<volume, string>:
;; disc @0, total @8, free @16, read-only @24 (erro: ptr @8, len @12). rename → disc @0, erro ptr @4, len @8.
;; stats → registro de 72 bytes (cpus @64). procs → (ptr @0, len @4).
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/sysinfo@0.2.0" "list" (func $list (param i32 i32 i32)))
  (import "sora:app/sysinfo@0.2.0" "volume-info" (func $volume (param i32 i32 i32)))
  (import "sora:app/sysinfo@0.2.0" "rename" (func $rename (param i32 i32 i32 i32 i32)))
  (import "sora:app/sysinfo@0.2.0" "snapshot" (func $snapshot (param i32)))
  (import "sora:app/sysinfo@0.2.0" "procs" (func $procs (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "/")                    ;; 1
  (data (i32.const 32) "/bin")                 ;; 4
  (data (i32.const 48) "/bin/x")               ;; 6
  (data (i32.const 64) "/bin/y")               ;; 6
  (data (i32.const 80) "/nao/existe")          ;; 11
  (data (i32.const 96) "raiz ok")              ;; 7
  (data (i32.const 112) "volume ok")           ;; 9
  (data (i32.const 128) "stats ok")            ;; 8
  (data (i32.const 144) "sysinfo ok")          ;; 10
  (data (i32.const 160) "falhou")              ;; 6

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $fail (result i32)
    (i32.store8 (i32.const 1024) (i32.const 1))
    (i32.store (i32.const 1028) (i32.const 160))
    (i32.store (i32.const 1032) (i32.const 6))
    (i32.const 1024))

  (func (export "run") (result i32)
    ;; list("/") ok com pelo menos 3 entradas (bin, data, etc)
    (call $list (i32.const 16) (i32.const 1) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (if (i32.lt_u (i32.load offset=8 (i32.const 256)) (i32.const 3)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 96) (i32.const 7))
    ;; list de pasta que não existe: erro
    (call $list (i32.const 80) (i32.const 11) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail))))
    ;; volume("/bin"): somente leitura, com tamanho; livre <= total
    (call $volume (i32.const 32) (i32.const 4) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (if (i32.eqz (i32.load8_u offset=24 (i32.const 256))) (then (return (call $fail))))
    (if (i64.gt_u (i64.load offset=16 (i32.const 256)) (i64.load offset=8 (i32.const 256))) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 112) (i32.const 9))
    ;; rename fora da pasta pessoal: erro com a mensagem padrão
    (call $rename (i32.const 48) (i32.const 6) (i32.const 64) (i32.const 6) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.load offset=4 (i32.const 256)) (i32.load offset=8 (i32.const 256)))
    ;; stats: pelo menos uma CPU
    (call $snapshot (i32.const 512))
    (if (i32.eqz (i32.load offset=64 (i32.const 512))) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 128) (i32.const 8))
    ;; procs: só confere que a chamada volta
    (call $procs (i32.const 640))
    (call $log (i32.const 2) (i32.const 144) (i32.const 10))
    (i32.store8 (i32.const 1024) (i32.const 0))
    (i32.const 1024))
)
