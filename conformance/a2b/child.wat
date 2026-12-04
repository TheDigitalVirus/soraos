;; Conformance A2b — child (app "child", capability `term`)
;; Escreve args[1] + "\n" no terminal; sem argumento, sai com código 3.
(module
  (import "sora:app/term@0.2.0" "write" (func $write (param i32 i32)))
  (import "wasi:cli/environment@0.2.12" "get-arguments" (func $args (param i32)))
  (import "wasi:cli/exit@0.2.12" "exit-with-code" (func $exit (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 4096))
  (data (i32.const 16) "\n")

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func (export "run") (result i32)
    (local $arr i32)
    (call $args (i32.const 256))
    (if (i32.lt_u (i32.load (i32.const 260)) (i32.const 2))
      (then (call $exit (i32.const 3))))
    (local.set $arr (i32.load (i32.const 256)))
    ;; args[1] = (ptr @8, len @12)
    (call $write (i32.load offset=8 (local.get $arr)) (i32.load offset=12 (local.get $arr)))
    (call $write (i32.const 16) (i32.const 1))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
