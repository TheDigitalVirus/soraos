;; Conformance U0 — stdio (capability `term`; ADR-028)
;; Escreve "ola\n" na saída e "falha\n" no erro (blocking-write-and-flush), confere que check-write
;; autoriza 4096 bytes, devolve cada pedaço lido da entrada (blocking-read) até `closed` e termina com "fim\n".
;; Entrada ["abc", "de"] → terminal "ola\nfalha\nabc\nde\nfim\n" (sem ligação, erro e saída vão ao terminal).
(module
  (import "wasi:cli/stdin@0.2.12" "get-stdin" (func $get_stdin (result i32)))
  (import "wasi:cli/stdout@0.2.12" "get-stdout" (func $get_stdout (result i32)))
  (import "wasi:cli/stderr@0.2.12" "get-stderr" (func $get_stderr (result i32)))
  (import "wasi:io/streams@0.2.12" "[method]output-stream.blocking-write-and-flush"
    (func $bwf (param i32 i32 i32 i32)))
  (import "wasi:io/streams@0.2.12" "[method]output-stream.check-write" (func $check (param i32 i32)))
  (import "wasi:io/streams@0.2.12" "[method]input-stream.blocking-read" (func $bread (param i32 i64 i32)))
  (import "wasi:io/streams@0.2.12" "[resource-drop]output-stream" (func $drop_out (param i32)))
  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 4096))
  (data (i32.const 16) "ola\n")     ;; 4
  (data (i32.const 32) "falha\n")   ;; 6
  (data (i32.const 48) "fim\n")     ;; 4
  (data (i32.const 64) "falhou")    ;; 6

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
    (i32.store (i32.const 516) (i32.const 64))
    (i32.store (i32.const 520) (i32.const 6))
    (i32.const 512))

  (func (export "run") (result i32)
    (local $out i32) (local $err i32) (local $in i32)
    (local.set $out (call $get_stdout))
    (local.set $err (call $get_stderr))
    (local.set $in (call $get_stdin))

    ;; saída e erro
    (call $bwf (local.get $out) (i32.const 16) (i32.const 4) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (call $bwf (local.get $err) (i32.const 32) (i32.const 6) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))

    ;; check-write: ok(4096)
    (call $check (local.get $out) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (if (i64.ne (i64.load (i32.const 264)) (i64.const 4096)) (then (return (call $fail))))

    ;; entrada até `closed` (result tag 1, stream-error tag 1)
    (block $fim
      (loop $le
        (call $bread (local.get $in) (i64.const 64) (i32.const 272))
        (if (i32.load8_u (i32.const 272))
          (then
            (if (i32.ne (i32.load8_u (i32.const 276)) (i32.const 1)) (then (return (call $fail))))
            (br $fim)))
        (call $bwf (local.get $out) (i32.load (i32.const 276)) (i32.load (i32.const 280)) (i32.const 256))
        (br $le)))

    (call $bwf (local.get $out) (i32.const 48) (i32.const 4) (i32.const 256))
    (call $drop_out (local.get $out))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
