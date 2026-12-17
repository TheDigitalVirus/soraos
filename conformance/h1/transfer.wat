;; Conformance H1b — passagem de handles pelo IPC (capabilities `log`, `fs` e `ipc`). A pasta pessoal
;; não pode ter `h7.txt` (o caso cria e remove). Espera-se, nas duas edições:
;;   logs: "sem o direito de transferir", "direitos inválidos",
;;         "a próxima mensagem é um handle: use recv-handle", "sem o direito de gravação",
;;         "a próxima mensagem não é um handle: use recv", "transfer ok"; run() → ok.
;; result<_, string>: disc @0, string (ptr @4, len @8).
;; result<tuple<u32,u32>, string>: disc @0, a @4, b @8.
;; result<option<list<u8>>, string>: disc @0, option @4, lista (ptr @8, len @12).
;; result<option<u32>, string>: disc @0, option @4, handle @8.
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/fs@0.2.0" "remove" (func $remove (param i32 i32 i32)))
  (import "sora:app/handle@0.2.0" "open" (func $open (param i32 i32 i32 i32 i32)))
  (import "sora:app/handle@0.2.0" "read" (func $read (param i32 i64 i32 i32)))
  (import "sora:app/handle@0.2.0" "write" (func $write (param i32 i64 i32 i32 i32)))
  (import "sora:app/handle@0.2.0" "close" (func $close (param i32 i32)))
  (import "sora:app/ipc@0.2.0" "channel" (func $channel (param i32)))
  (import "sora:app/ipc@0.2.0" "send" (func $send (param i32 i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "recv" (func $recv (param i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "send-handle" (func $send_handle (param i32 i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "recv-handle" (func $recv_handle (param i32 i32 i32)))
  (import "sora:app/ipc@0.2.0" "close" (func $ipc_close (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "h7.txt")        ;; 6
  (data (i32.const 48) "abcd")          ;; 4
  (data (i32.const 64) "transfer ok")   ;; 11
  (data (i32.const 80) "falhou")        ;; 6
  (data (i32.const 96) "oi")            ;; 2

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
    (local $a i32) (local $b i32) (local $all i32) (local $no i32) (local $h2 i32)
    ;; canal: a e b
    (call $channel (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (local.set $a (i32.load (i32.const 260)))
    (local.set $b (i32.load (i32.const 264)))

    ;; h7.txt com todos os direitos (15), criando, com "abcd"; e um handle sem transfer (7)
    (call $open (i32.const 16) (i32.const 6) (i32.const 15) (i32.const 1) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (local.set $all (i32.load (i32.const 260)))
    (call $write (local.get $all) (i64.const 0) (i32.const 48) (i32.const 4) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (call $open (i32.const 16) (i32.const 6) (i32.const 7) (i32.const 0) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (local.set $no (i32.load (i32.const 260)))

    ;; sem transfer: recusado; direitos 0: recusado
    (call $send_handle (local.get $a) (local.get $no) (i32.const 1) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))
    (call $send_handle (local.get $a) (local.get $all) (i32.const 0) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))

    ;; passa só a leitura (1), depois manda bytes "oi"
    (call $send_handle (local.get $a) (local.get $all) (i32.const 1) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (call $send (local.get $a) (i32.const 96) (i32.const 2) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))

    ;; recv com um handle na frente: erro, e a mensagem fica
    (call $recv (local.get $b) (i32.const 0) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))

    ;; recv-handle entrega o handle (só leitura): gravar é recusado, ler "ab" funciona
    (call $recv_handle (local.get $b) (i32.const 100) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (if (i32.eqz (i32.load8_u (i32.const 260))) (then (return (call $fail))))
    (local.set $h2 (i32.load (i32.const 264)))
    (call $write (local.get $h2) (i64.const 0) (i32.const 48) (i32.const 4) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))
    (call $read (local.get $h2) (i64.const 0) (i32.const 2) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (if (i32.ne (i32.load (i32.const 264)) (i32.const 2)) (then (return (call $fail))))
    (if (i32.ne (i32.load16_u (i32.load (i32.const 260))) (i32.const 0x6261)) (then (return (call $fail))))

    ;; agora os bytes estão na frente: recv-handle recusa, recv entrega "oi", depois nada
    (call $recv_handle (local.get $b) (i32.const 0) (i32.const 256))
    (if (i32.eqz (call $disc (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))
    (call $recv (local.get $b) (i32.const 0) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (if (i32.eqz (i32.load8_u (i32.const 260))) (then (return (call $fail))))
    (if (i32.ne (i32.load16_u (i32.load (i32.const 264))) (i32.const 0x696F)) (then (return (call $fail))))
    (call $recv_handle (local.get $b) (i32.const 0) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (if (i32.load8_u (i32.const 260)) (then (return (call $fail))))

    ;; limpeza
    (call $close (local.get $h2) (i32.const 256))
    (call $close (local.get $all) (i32.const 256))
    (call $close (local.get $no) (i32.const 256))
    (call $ipc_close (local.get $a))
    (call $ipc_close (local.get $b))
    (call $remove (i32.const 16) (i32.const 6) (i32.const 256))
    (if (call $disc (i32.const 256)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 64) (i32.const 11))
    (i32.const 0))
)
