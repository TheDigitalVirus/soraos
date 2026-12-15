;; Conformance I0 — filho "conf-loop": laço infinito (só termina por `proc.kill`/`kill-pid` ou combustível).
(module
  (memory (export "memory") 1)
  (func (export "run") (result i32)
    (loop $l (br $l))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
