;; Conformance I0 — kill (capabilities `log`, `proc`; o filho `conf-loop` instalado)
;; Nas duas edições, via proc.spawn + proc.kill + proc.wait-code, espera-se os logs:
;;   "kill=ok"    — kill(filho) → ok; wait-code → código 1 e "o app foi encerrado"
;;   "unknown=ok" — kill(999) → err("processo inexistente: 999")
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "spawn" (func $spawn (param i32 i32 i32 i32 i32 i32 i32)))
  (import "sora:app/proc@0.2.0" "kill" (func $kill (param i32 i32)))
  (import "sora:app/proc@0.2.0" "wait-code" (func $wait (param i32 i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))
  (data (i32.const 16) "conf-loop")                  ;; 9
  (data (i32.const 32) "o app foi encerrado")        ;; 19
  (data (i32.const 64) "processo inexistente: 999")  ;; 25
  (data (i32.const 96) "kill=ok")                    ;; 7
  (data (i32.const 112) "unknown=ok")                ;; 10
  (data (i32.const 128) "erro")                      ;; 4

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $fail (result i32)
    (call $log (i32.const 4) (i32.const 128) (i32.const 4))
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 128))
    (i32.store (i32.const 520) (i32.const 4))
    (i32.const 512))

  ;; Os `n` bytes em `a` e `b` são iguais?
  (func $eq (param $a i32) (param $b i32) (param $n i32) (result i32)
    (local $i i32)
    (block $out
      (loop $l
        (br_if $out (i32.ge_u (local.get $i) (local.get $n)))
        (if (i32.ne (i32.load8_u (i32.add (local.get $a) (local.get $i)))
                    (i32.load8_u (i32.add (local.get $b) (local.get $i))))
          (then (return (i32.const 0))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $l)))
    (i32.const 1))

  (func (export "run") (result i32)
    (local $job i32)
    (call $spawn (i32.const 16) (i32.const 9) (i32.const 0) (i32.const 0)
                 (i32.const 0) (i32.const 0) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (local.set $job (i32.load (i32.const 260)))
    ;; kill(filho) -> ok
    (call $kill (local.get $job) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    ;; wait-code: código 1 e mensagem "o app foi encerrado"
    (call $wait (local.get $job) (i32.const 5000) (i32.const 256))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail))))
    (if (i32.ne (i32.load8_u (i32.const 260)) (i32.const 1)) (then (return (call $fail))))
    (if (i32.eqz (i32.load8_u (i32.const 264))) (then (return (call $fail))))
    (if (i32.ne (i32.load (i32.const 272)) (i32.const 19)) (then (return (call $fail))))
    (if (i32.eqz (call $eq (i32.load (i32.const 268)) (i32.const 32) (i32.const 19)))
      (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 96) (i32.const 7))
    ;; kill de quem não é filho -> err("processo inexistente: 999")
    (call $kill (i32.const 999) (i32.const 256))
    (if (i32.ne (i32.load8_u (i32.const 256)) (i32.const 1)) (then (return (call $fail))))
    (if (i32.ne (i32.load (i32.const 264)) (i32.const 25)) (then (return (call $fail))))
    (if (i32.eqz (call $eq (i32.load (i32.const 260)) (i32.const 64) (i32.const 25)))
      (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 112) (i32.const 10))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
