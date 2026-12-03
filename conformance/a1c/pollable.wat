;; Conformance A1c — pollable
;; monotonic-clock.subscribe-duration existe no WIT, mas a ABI do SORAOS não
;; tem pollables: o host deve recusar com um trap (mensagem com "pollables").
(module
  (import "wasi:clocks/monotonic-clock@0.2.12" "subscribe-duration" (func $sub (param i64) (result i32)))
  (memory (export "memory") 1)
  (func (export "run") (result i32)
    (drop (call $sub (i64.const 1000)))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
