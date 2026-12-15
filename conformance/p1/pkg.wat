;; Conformance P1 — sora:app/pkg (capabilities `log`, `pkg`). Só caminhos de erro e leitura: sem
;; repositório assinado não há o que instalar, e o resultado tem que ser igual nas duas edições.
;; Esperado, nesta ordem: "index=erro" "install=erro" "installed=vazio" "remove=erro" "pkg ok"
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/pkg@0.2.0" "index" (func $index (param i32 i32 i32)))
  (import "sora:app/pkg@0.2.0" "install" (func $install (param i32 i32 i32 i32 i32)))
  (import "sora:app/pkg@0.2.0" "installed" (func $installed (param i32)))
  (import "sora:app/pkg@0.2.0" "remove" (func $remove (param i32 i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))
  (data (i32.const 16) "abcd")             ;; dados que não são índice nem pacote
  (data (i32.const 24) "x")                ;; nome
  (data (i32.const 32) "nao-existe")       ;; 10
  (data (i32.const 64) "index=erro")       ;; 10
  (data (i32.const 80) "install=erro")     ;; 12
  (data (i32.const 96) "installed=vazio")  ;; 15
  (data (i32.const 112) "remove=erro")     ;; 11
  (data (i32.const 128) "pkg ok")          ;; 6
  (data (i32.const 136) "erro")            ;; 4

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $fail (result i32)
    (call $log (i32.const 4) (i32.const 136) (i32.const 4))
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 136))
    (i32.store (i32.const 520) (i32.const 4))
    (i32.const 512))

  (func (export "run") (result i32)
    ;; index("abcd") → err
    (call $index (i32.const 16) (i32.const 4) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 64) (i32.const 10))
    ;; install("x", "abcd") → err (nem índice nem pacote)
    (call $install (i32.const 24) (i32.const 1) (i32.const 16) (i32.const 4) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 80) (i32.const 12))
    ;; installed() → "" (nada instalado)
    (call $installed (i32.const 256))
    (if (i32.ne (i32.load (i32.const 260)) (i32.const 0)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 96) (i32.const 15))
    ;; remove("nao-existe") → err
    (call $remove (i32.const 32) (i32.const 10) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 112) (i32.const 11))
    (call $log (i32.const 2) (i32.const 128) (i32.const 6))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
