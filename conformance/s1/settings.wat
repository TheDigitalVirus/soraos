;; Conformance S1 — settings (capabilities `log` e `settings`). Começa e termina com o tema `dark`.
;; Espera-se, nas duas edições:
;;   logs: "theme=dark", "theme=light", "layout=us", "tema inválido: azul (use dark ou light)",
;;         "preferência desconhecida: zoom", "vazio", "settings ok"; run() → ok.
;; get(key) -> string: (ptr @0, len @4). set(...) -> result<_, string>: disc @0, erro: ptr @4, len @8.
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/settings@0.2.0" "get" (func $get (param i32 i32 i32)))
  (import "sora:app/settings@0.2.0" "set" (func $set (param i32 i32 i32 i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "theme")          ;; 5
  (data (i32.const 32) "dark")           ;; 4
  (data (i32.const 48) "light")          ;; 5
  (data (i32.const 64) "azul")           ;; 4
  (data (i32.const 80) "zoom")           ;; 4
  (data (i32.const 96) "layout")         ;; 6
  (data (i32.const 112) "settings ok")   ;; 11
  (data (i32.const 128) "vazio")         ;; 5
  (data (i32.const 144) "falhou")        ;; 6
  (data (i32.const 160) "theme=dark")    ;; 10
  (data (i32.const 176) "theme=light")   ;; 11
  (data (i32.const 192) "layout=us")     ;; 9
  (data (i32.const 208) "2")             ;; 1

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
    (i32.store (i32.const 516) (i32.const 144))
    (i32.store (i32.const 520) (i32.const 6))
    (i32.const 512))

  ;; Compara a string de `get` em `ret` (ptr @0, len @4) com `n` bytes em `expect`; devolve 1 se igual.
  (func $eq (param $ret i32) (param $expect i32) (param $n i32) (result i32)
    (local $i i32)
    (if (i32.ne (i32.load offset=4 (local.get $ret)) (local.get $n)) (then (return (i32.const 0))))
    (block $done
      (loop $next
        (br_if $done (i32.ge_u (local.get $i) (local.get $n)))
        (if (i32.ne
              (i32.load8_u (i32.add (i32.load (local.get $ret)) (local.get $i)))
              (i32.load8_u (i32.add (local.get $expect) (local.get $i))))
          (then (return (i32.const 0))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $next)))
    (i32.const 1))

  (func $log_err (param $ret i32)
    (call $log (i32.const 2) (i32.load offset=4 (local.get $ret)) (i32.load offset=8 (local.get $ret))))

  (func (export "run") (result i32)
    ;; get("theme") == "dark"
    (call $get (i32.const 16) (i32.const 5) (i32.const 256))
    (if (i32.eqz (call $eq (i32.const 256) (i32.const 32) (i32.const 4))) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 160) (i32.const 10))
    ;; set("theme", "light"); get == "light"
    (call $set (i32.const 16) (i32.const 5) (i32.const 48) (i32.const 5) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (call $get (i32.const 16) (i32.const 5) (i32.const 256))
    (if (i32.eqz (call $eq (i32.const 256) (i32.const 48) (i32.const 5))) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 176) (i32.const 11))
    ;; layout padrão: "us"
    (call $get (i32.const 96) (i32.const 6) (i32.const 256))
    (call $log (i32.const 2) (i32.const 192) (i32.const 9))
    ;; valor inválido e chave desconhecida dão erro, sem mudar nada
    (call $set (i32.const 16) (i32.const 5) (i32.const 64) (i32.const 4) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))
    (call $set (i32.const 80) (i32.const 4) (i32.const 208) (i32.const 1) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))
    ;; chave desconhecida em get → string vazia
    (call $get (i32.const 80) (i32.const 4) (i32.const 256))
    (if (i32.ne (i32.load offset=4 (i32.const 256)) (i32.const 0)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 128) (i32.const 5))
    ;; volta ao tema dark (deixa o estado como estava)
    (call $set (i32.const 16) (i32.const 5) (i32.const 32) (i32.const 4) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 112) (i32.const 11))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
