;; Conformance H1 — sora:app/handle (capabilities `log` e `fs`). A pasta pessoal não pode ter `h6.txt`
;; (o caso cria e remove). Espera-se, nas duas edições:
;;   logs: "sem o direito de gravação", "handle inválido", "caminho inválido: Grande?TXT",
;;         "direitos inválidos", "handle ok"; run() → ok.
;; result<u32, string>: disc @0, payload @4 (u32) ou string (ptr @4, len @8).
;; result<list<u8>, string>: lista (ptr @4, len @8).
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/fs@0.2.0" "remove" (func $remove (param i32 i32 i32)))
  (import "sora:app/handle@0.2.0" "open" (func $open (param i32 i32 i32 i32 i32)))
  (import "sora:app/handle@0.2.0" "read" (func $read (param i32 i64 i32 i32)))
  (import "sora:app/handle@0.2.0" "write" (func $write (param i32 i64 i32 i32 i32)))
  (import "sora:app/handle@0.2.0" "size" (func $size (param i32 i32)))
  (import "sora:app/handle@0.2.0" "dup" (func $dup (param i32 i32 i32)))
  (import "sora:app/handle@0.2.0" "close" (func $close (param i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "h6.txt")        ;; 6
  (data (i32.const 32) "Grande?TXT")    ;; 10
  (data (i32.const 48) "abcd")          ;; 4
  (data (i32.const 64) "handle ok")     ;; 9
  (data (i32.const 80) "falhou")        ;; 6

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
    (i32.store (i32.const 516) (i32.const 80))
    (i32.store (i32.const 520) (i32.const 6))
    (i32.const 512))

  (func $disc (param $ret i32) (result i32)
    (i32.load8_u (local.get $ret)))

  (func $log_err (param $ret i32)
    (call $log (i32.const 2) (i32.load offset=4 (local.get $ret)) (i32.load offset=8 (local.get $ret))))

  (func (export "run") (result i32)
    (local $h i32) (local $ro i32)
    ;; abre h6.txt com leitura|escrita|dup (7), criando
    (call $open (i32.const 16) (i32.const 6) (i32.const 7) (i32.const 1) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (local.set $h (i32.load (i32.const 260)))

    ;; write "abcd" @0 → 4 bytes; size → 4
    (call $write (local.get $h) (i64.const 0) (i32.const 48) (i32.const 4) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (if (i32.ne (i32.load (i32.const 260)) (i32.const 4)) (then (return (call $fail))))
    (call $size (local.get $h) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (if (i32.ne (i32.load (i32.const 260)) (i32.const 4)) (then (return (call $fail))))

    ;; dup só com leitura|dup (5): gravar é recusado, ler "bc" funciona
    (call $dup (local.get $h) (i32.const 5) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (local.set $ro (i32.load (i32.const 260)))
    (call $write (local.get $ro) (i64.const 0) (i32.const 48) (i32.const 4) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))
    (call $read (local.get $ro) (i64.const 1) (i32.const 2) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (if (i32.ne (i32.load (i32.const 264)) (i32.const 2)) (then (return (call $fail))))
    (if (i32.ne (i32.load16_u (i32.load (i32.const 260))) (i32.const 0x6362)) (then (return (call $fail))))

    ;; fecha o dup: o número morre
    (call $close (local.get $ro) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (call $read (local.get $ro) (i64.const 0) (i32.const 1) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))

    ;; erros de abertura
    (call $open (i32.const 32) (i32.const 10) (i32.const 1) (i32.const 1) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))
    (call $open (i32.const 16) (i32.const 6) (i32.const 0) (i32.const 0) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))

    ;; limpeza
    (call $close (local.get $h) (i32.const 256))
    (call $remove (i32.const 16) (i32.const 6) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 64) (i32.const 9))
    (i32.const 0))
)
