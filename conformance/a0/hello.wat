;; Conformance A0 — hello
;;
;; Espera-se, em QUALQUER edição do SORAOS:
;;   1. log(info, "hello from conformance")
;;   2. log(info, <app-name devolvido por host.get-info>)   → "conf-hello"
;;   3. run() retorna ok
;;
;; Escrito em WAT (canonical ABI à mão) para não depender de toolchain wasm.
(module
  (import "sora:app/log@0.1.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/host@0.1.0" "get-info" (func $info (param i32)))

  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 4096))

  (data (i32.const 16) "hello from conformance")

  ;; Alocador bump: usado pelo host para escrever strings na memória do app.
  (func (export "cabi_realloc") (param $old i32) (param $old_size i32) (param $align i32) (param $new_size i32) (result i32)
    (local $p i32)
    ;; alinha o topo do heap
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $new_size)))
    (local.get $p))

  (func (export "run") (result i32)
    ;; 1. mensagem fixa (level 2 = info)
    (call $log (i32.const 2) (i32.const 16) (i32.const 22))

    ;; 2. host.get-info → record em 256:
    ;;    +0 edition(u8) +4 abi.ptr +8 abi.len +12 name.ptr +16 name.len
    (call $info (i32.const 256))
    (call $log (i32.const 2)
      (i32.load (i32.const 268))
      (i32.load (i32.const 272)))

    ;; 3. result<_, string> em 512: discriminante 0 = ok
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
