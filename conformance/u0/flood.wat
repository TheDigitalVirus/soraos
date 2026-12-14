;; Conformance U0 — flood (capability `term`): escreve 16 MiB (256 × 64 KiB) na saída padrão e sai.
;; Filho de `pipe_perf.wat`; serve para medir a vazão do pipe entre dois processos (PERF pipe).
(module
  (import "wasi:cli/stdout@0.2.12" "get-stdout" (func $get_stdout (result i32)))
  (import "wasi:io/streams@0.2.12" "[method]output-stream.blocking-write-and-flush"
    (func $write (param i32 i32 i32 i32)))
  (memory (export "memory") 2)   ;; 128 KiB; o bloco de 64 KiB fica em 0..65536
  (func (export "run") (result i32)
    (local $out i32) (local $i i32)
    (local.set $out (call $get_stdout))
    (loop $more
      (call $write (local.get $out) (i32.const 0) (i32.const 65536) (i32.const 70000))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br_if $more (i32.lt_u (local.get $i) (i32.const 256))))
    (i32.store8 (i32.const 80000) (i32.const 0))
    (i32.const 80000))
)
