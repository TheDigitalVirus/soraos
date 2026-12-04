;; Conformance A2c — keys (capability `term`)
;; Escreve "ESC[2J ESC[H" (subconjunto ANSI, passa igual nas duas edições) e
;; depois, para cada tecla até o fim da entrada: `^` se Ctrl; o caractere (para
;; `character`, só ASCII aqui) ou uma letra por código (tabela abaixo).
;; Roteiro "aB<enter><up><ctrl-s><esc>" → "\1b[2J\1b[H" + "aBEu^sX".
;; option<key>: disc @0; code u8 @4, ch u32 @8, ctrl u8 @12.
(module
  (import "sora:app/term@0.2.0" "write" (func $write (param i32 i32)))
  (import "sora:app/term@0.2.0" "read-key" (func $key (param i32)))
  (memory (export "memory") 1)
  (data (i32.const 16) "\1b[2J\1b[H")   ;; 7
  (data (i32.const 32) "^")
  ;; character enter backspace delete tab escape up down left right home end page-up page-down
  (data (i32.const 64) "?EBDTXudlrhepn")

  (func (export "run") (result i32)
    (local $code i32)
    (call $write (i32.const 16) (i32.const 7))
    (block $fim
      (loop $tecla
        (call $key (i32.const 256))
        (br_if $fim (i32.eqz (i32.load8_u (i32.const 256))))
        (if (i32.load8_u (i32.const 268))
          (then (call $write (i32.const 32) (i32.const 1))))
        (local.set $code (i32.load8_u (i32.const 260)))
        (if (i32.eqz (local.get $code))
          (then
            (i32.store8 (i32.const 300) (i32.load (i32.const 264)))
            (call $write (i32.const 300) (i32.const 1)))
          (else
            (call $write (i32.add (i32.const 64) (local.get $code)) (i32.const 1))))
        (br $tecla)))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
