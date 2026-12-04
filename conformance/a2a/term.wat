;; Conformance A2a — term (capability `term`)
;; Escreve "ola\n", confere o tamanho, devolve cada linha lida seguida de "\n"
;; até o fim da entrada e termina com "fim\n".
;; Entrada ["abc", "de"] → saída "ola\nabc\nde\nfim\n".
(module
  (import "sora:app/term@0.2.0" "write" (func $write (param i32 i32)))
  (import "sora:app/term@0.2.0" "size" (func $size (param i32)))
  (import "sora:app/term@0.2.0" "read-line" (func $read (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 4096))
  (data (i32.const 16) "ola\n")          ;; 4
  (data (i32.const 24) "\n")             ;; 1
  (data (i32.const 32) "fim\n")          ;; 4
  (data (i32.const 48) "tamanho zero")   ;; 12

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func (export "run") (result i32)
    (call $write (i32.const 16) (i32.const 4))
    (call $size (i32.const 256))
    (if (i32.or (i32.eqz (i32.load (i32.const 256))) (i32.eqz (i32.load (i32.const 260))))
      (then
        (i32.store8 (i32.const 512) (i32.const 1))
        (i32.store (i32.const 516) (i32.const 48))
        (i32.store (i32.const 520) (i32.const 12))
        (return (i32.const 512))))
    (block $fim
      (loop $linha
        (call $read (i32.const 272))
        (br_if $fim (i32.eqz (i32.load8_u (i32.const 272))))
        (call $write (i32.load (i32.const 276)) (i32.load (i32.const 280)))
        (call $write (i32.const 24) (i32.const 1))
        (br $linha)))
    (call $write (i32.const 32) (i32.const 4))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
