;; Conformance P1 — o app que os testes empacotam como `pkgdemo` (capability `term`).
;; Escreve "pkgdemo rodou\n" no terminal do pai.
(module
  (import "sora:app/term@0.2.0" "write" (func $write (param i32 i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))
  (data (i32.const 16) "pkgdemo rodou\n") ;; 14
  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))
  (func (export "run") (result i32)
    (call $write (i32.const 16) (i32.const 14))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
