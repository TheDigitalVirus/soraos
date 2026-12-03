;; Conformance A1c — wasi (subconjunto WASI 0.2 da ABI, ADR-010)
;;
;; Espera-se, em QUALQUER edição (capability só `log`):
;;   1. log(info, args[0])         → nome do app ("conf-a1c")
;;   2. log(info, env[0].chave)    → "SORA_EDITION"
;;   3. relógio monotônico não volta; relógio de parede depois de 2023;
;;      dois u64 aleatórios diferentes; get-random-bytes(16) devolve 16 bytes
;;   4. log(info, "wasi ok") e run() retorna ok
;;
;; Retornos indiretos: list = (ptr @0, len @4); datetime = (u64 @0, u32 @8).
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "wasi:cli/environment@0.2.12" "get-arguments" (func $args (param i32)))
  (import "wasi:cli/environment@0.2.12" "get-environment" (func $env (param i32)))
  (import "wasi:clocks/monotonic-clock@0.2.12" "now" (func $mono (result i64)))
  (import "wasi:clocks/wall-clock@0.2.12" "now" (func $wall (param i32)))
  (import "wasi:random/random@0.2.12" "get-random-u64" (func $ru64 (result i64)))
  (import "wasi:random/random@0.2.12" "get-random-bytes" (func $rbytes (param i64 i32)))

  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 4096))

  (data (i32.const 16) "sem argumentos")      ;; 14
  (data (i32.const 32) "sem ambiente")        ;; 12
  (data (i32.const 48) "relogio voltou")      ;; 14
  (data (i32.const 64) "data invalida")       ;; 13
  (data (i32.const 80) "aleatorio repetido")  ;; 18
  (data (i32.const 112) "tamanho errado")     ;; 14
  (data (i32.const 128) "wasi ok")            ;; 7

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $err (param $ptr i32) (param $len i32) (result i32)
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (local.get $ptr))
    (i32.store (i32.const 520) (local.get $len))
    (i32.const 512))

  (func (export "run") (result i32)
    (local $arr i32) (local $t1 i64)

    ;; 1. argumentos: args[0] = nome do app
    (call $args (i32.const 256))
    (if (i32.eqz (i32.load (i32.const 260)))
      (then (return (call $err (i32.const 16) (i32.const 14)))))
    (local.set $arr (i32.load (i32.const 256)))
    (call $log (i32.const 2) (i32.load (local.get $arr)) (i32.load offset=4 (local.get $arr)))

    ;; 2. ambiente: chave da primeira variável
    (call $env (i32.const 264))
    (if (i32.eqz (i32.load (i32.const 268)))
      (then (return (call $err (i32.const 32) (i32.const 12)))))
    (local.set $arr (i32.load (i32.const 264)))
    (call $log (i32.const 2) (i32.load (local.get $arr)) (i32.load offset=4 (local.get $arr)))

    ;; 3. relógios e aleatório
    (local.set $t1 (call $mono))
    (if (i64.lt_u (call $mono) (local.get $t1))
      (then (return (call $err (i32.const 48) (i32.const 14)))))
    (call $wall (i32.const 272))
    (if (i64.lt_u (i64.load (i32.const 272)) (i64.const 1700000000))
      (then (return (call $err (i32.const 64) (i32.const 13)))))
    (if (i64.eq (call $ru64) (call $ru64))
      (then (return (call $err (i32.const 80) (i32.const 18)))))
    (call $rbytes (i64.const 16) (i32.const 288))
    (if (i32.ne (i32.load (i32.const 292)) (i32.const 16))
      (then (return (call $err (i32.const 112) (i32.const 14)))))

    ;; 4. fim
    (call $log (i32.const 2) (i32.const 128) (i32.const 7))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
