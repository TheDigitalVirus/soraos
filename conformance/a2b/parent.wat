;; Conformance A2b — parent (capabilities `log`, `term`, `proc`)
;; Espera-se, nas duas edições, com o app "child" instalado:
;;   saída do terminal: "oi\nfim\n" (o filho escreve no MESMO terminal)
;;   logs: "o app saiu com código 3", "app não encontrado: nada", "achou child"
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/term@0.2.0" "write" (func $write (param i32 i32)))
  (import "sora:app/proc@0.2.0" "run" (func $run (param i32 i32 i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "list-apps" (func $list (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))

  (data (i32.const 16) "child")        ;; 5
  (data (i32.const 32) "oi")           ;; 2
  (data (i32.const 48) "nada")         ;; 4
  (data (i32.const 64) "achou child")  ;; 11
  (data (i32.const 80) "fim\n")        ;; 4
  (data (i32.const 96) "falhou")       ;; 6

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
    (i32.store (i32.const 516) (i32.const 96))
    (i32.store (i32.const 520) (i32.const 6))
    (i32.const 512))

  (func $log_err (param $ret i32)
    (call $log (i32.const 2) (i32.load offset=4 (local.get $ret)) (i32.load offset=8 (local.get $ret))))

  ;; a string (ptr, len) é igual a "child"?
  (func $is_child (param $p i32) (param $l i32) (result i32)
    (local $i i32)
    (if (i32.ne (local.get $l) (i32.const 5)) (then (return (i32.const 0))))
    (block $diff
      (loop $cmp
        (br_if $diff (i32.ne
          (i32.load8_u (i32.add (local.get $p) (local.get $i)))
          (i32.load8_u (i32.add (i32.const 16) (local.get $i)))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br_if $cmp (i32.lt_u (local.get $i) (i32.const 5)))
        (return (i32.const 1))))
    (i32.const 0))

  (func (export "run") (result i32)
    (local $arr i32) (local $n i32) (local $i i32)
    ;; args = ["oi"] em 600
    (i32.store (i32.const 600) (i32.const 32))
    (i32.store (i32.const 604) (i32.const 2))

    ;; 1. child oi → ok (escreve "oi\n")
    (call $run (i32.const 16) (i32.const 5) (i32.const 600) (i32.const 1) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))

    ;; 2. child sem argumento → err "o app saiu com código 3"
    (call $run (i32.const 16) (i32.const 5) (i32.const 600) (i32.const 0) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))

    ;; 3. app inexistente → err "app não encontrado: nada"
    (call $run (i32.const 48) (i32.const 4) (i32.const 600) (i32.const 0) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail))))
    (call $log_err (i32.const 256))

    ;; 4. list-apps contém "child"
    (call $list (i32.const 272))
    (local.set $arr (i32.load (i32.const 272)))
    (local.set $n (i32.load (i32.const 276)))
    (block $fim
      (loop $proximo
        (br_if $fim (i32.ge_u (local.get $i) (local.get $n)))
        (if (call $is_child
              (i32.load (i32.add (local.get $arr) (i32.mul (local.get $i) (i32.const 8))))
              (i32.load offset=4 (i32.add (local.get $arr) (i32.mul (local.get $i) (i32.const 8)))))
          (then
            (call $log (i32.const 2) (i32.const 64) (i32.const 11))
            (br $fim)))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $proximo)))

    (call $write (i32.const 80) (i32.const 4))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
