;; Conformance A2a — fs (capabilities `log` e `fs`). A pasta pessoal não
;; precisa estar vazia, mas não pode ter `conf`.
;; Espera-se, nas duas edições:
;;   logs: "a.txt", "não existe: nao.txt", "caminho inválido: Grande?TXT",
;;         "pasta não está vazia: conf", "fs ok"; run() → ok.
;; result<_, string> e result<list<u8>, string>: disc @0, payload @4/@8.
;; dir-entry: name (ptr @0, len @4), is-dir @8, size (u64) @16.
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/fs@0.2.0" "read" (func $read (param i32 i32 i32)))
  (import "sora:app/fs@0.2.0" "write" (func $write (param i32 i32 i32 i32 i32)))
  (import "sora:app/fs@0.2.0" "list-dir" (func $list (param i32 i32 i32)))
  (import "sora:app/fs@0.2.0" "mkdir" (func $mkdir (param i32 i32 i32)))
  (import "sora:app/fs@0.2.0" "remove" (func $remove (param i32 i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "conf")          ;; 4
  (data (i32.const 32) "conf/a.txt")    ;; 10
  (data (i32.const 48) "xyz")           ;; 3
  (data (i32.const 64) "nao.txt")       ;; 7
  (data (i32.const 80) "Grande?TXT")    ;; 10
  (data (i32.const 96) "fs ok")         ;; 5
  (data (i32.const 112) "falhou")       ;; 6

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  ;; err("falhou")
  (func $fail (result i32)
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 112))
    (i32.store (i32.const 520) (i32.const 6))
    (i32.const 512))

  ;; disc do resultado em `ret` (0 = ok)
  (func $disc (param $ret i32) (result i32)
    (i32.load8_u (local.get $ret)))

  ;; loga a mensagem de erro de um result em `ret`
  (func $log_err (param $ret i32)
    (call $log (i32.const 2) (i32.load offset=4 (local.get $ret)) (i32.load offset=8 (local.get $ret))))

  (func (export "run") (result i32)
    (local $e i32)
    ;; mkdir conf; write conf/a.txt = "xyz"
    (call $mkdir (i32.const 16) (i32.const 4) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (call $write (i32.const 32) (i32.const 10) (i32.const 48) (i32.const 3) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))

    ;; read conf/a.txt → 3 bytes começando com 'x'
    (call $read (i32.const 32) (i32.const 10) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (if (i32.ne (i32.load (i32.const 264)) (i32.const 3)) (then (return (call $fail))))
    (if (i32.ne (i32.load8_u (i32.load (i32.const 260))) (i32.const 120)) (then (return (call $fail))))

    ;; list-dir conf → 1 entrada: arquivo "a.txt" de 3 bytes
    (call $list (i32.const 16) (i32.const 4) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (if (i32.ne (i32.load (i32.const 264)) (i32.const 1)) (then (return (call $fail))))
    (local.set $e (i32.load (i32.const 260)))
    (if (i32.load8_u offset=8 (local.get $e)) (then (return (call $fail))))
    (if (i64.ne (i64.load offset=16 (local.get $e)) (i64.const 3)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.load (local.get $e)) (i32.load offset=4 (local.get $e)))

    ;; erros esperados (mensagens iguais nas duas edições)
    (call $read (i32.const 64) (i32.const 7) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))
    (call $write (i32.const 80) (i32.const 10) (i32.const 48) (i32.const 3) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))
    (call $remove (i32.const 16) (i32.const 4) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))

    ;; limpeza: remove arquivo e pasta; listar "conf" passa a dar erro
    (call $remove (i32.const 32) (i32.const 10) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (call $remove (i32.const 16) (i32.const 4) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (call $list (i32.const 16) (i32.const 4) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))

    (call $log (i32.const 2) (i32.const 96) (i32.const 5))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
