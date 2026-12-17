;; W1: módulo do teste AOT (compilado no xtask para .cwasm e carregado pelo wasmtime em ring 3).
(module
  (memory 1)
  (func $fib (export "fib") (param i32) (result i32)
    local.get 0 i32.const 2 i32.lt_s
    if (result i32)
      local.get 0
    else
      local.get 0 i32.const 1 i32.sub call $fib
      local.get 0 i32.const 2 i32.sub call $fib
      i32.add
    end)
  (func (export "div0") (param i32) (result i32)
    i32.const 1 local.get 0 i32.div_s)
  (func (export "unreachable") unreachable)
  (func (export "oob") (param i32) (result i32)
    local.get 0 i32.load))
