;; Conformance A1 — swaploop (só Core; gate "COMPD fallback mapped")
;; Superfície 64×64 com swapchain de 2 buffers. Fase 1: 30 quadros alternando azul/vermelho; depois
;; espera um evento de entrada (o gate mata o compositor nesse intervalo). Fase 2: 30 quadros
;; alternando e o último verde. Prova que um swapchain mapeado continua funcionando (acquire,
;; commit, release) quando o kernel assume o desenho. Registra "swaploop" e retorna ok.
;; Layouts: como em swap.wat; evento: option<event> @ret, disc u8 @0.
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "create" (func $create (param i32 i32 i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "create-swapchain" (func $swapchain (param i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "acquire-next" (func $acquire (param i32 i32)))
  (import "sora:app/surface@0.2.0" "write-buffer" (func $write (param i32 i32 i32 i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "commit" (func $commit (param i32 i32 i32 i32 i32)))
  (import "sora:app/input@0.2.0" "poll" (func $poll (param i32)))

  (memory (export "memory") 1)
  (global $heap (mut i32) (i32.const 8192))
  (global $id (mut i32) (i32.const 0))

  (data (i32.const 16) "conf-a1")
  (data (i32.const 32) "swaploop")
  (data (i32.const 48) "falhou")
  ;; Quadros de 64×64 BGRA (16384 bytes) em 16384 (vermelho), 32768 (verde) e 49152 (azul),
  ;; preenchidos na partida. Dano: o retângulo inteiro.
  (data (i32.const 2048) "\00\00\00\00\00\00\00\00\40\00\00\00\40\00\00\00")

  (func (export "cabi_realloc") (param i32 i32 i32 i32) (result i32)
    (local $p i32)
    (local.set $p (i32.and (i32.add (global.get $heap) (i32.sub (local.get 2) (i32.const 1)))
                           (i32.xor (i32.sub (local.get 2) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get 3)))
    (local.get $p))

  (func $fail (result i32)
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 48))
    (i32.store (i32.const 520) (i32.const 6))
    (i32.const 512))

  ;; Um quadro com a cor em $col (endereço dos 16 bytes). 0 = ok, 1 = falhou.
  (func $frame (param $col i32) (result i32)
    (local $n i32) (local $b i32)
    (local.set $n (i32.const 300000))
    (loop $espera
      (call $acquire (global.get $id) (i32.const 320))
      (if (i32.load8_u (i32.const 320)) (then (return (i32.const 1))))
      (if (i32.eqz (i32.load8_u (i32.const 324)))
        (then
          (local.set $n (i32.sub (local.get $n) (i32.const 1)))
          (br_if $espera (i32.gt_s (local.get $n) (i32.const 0))))))
    (if (i32.eqz (i32.load8_u (i32.const 324))) (then (return (i32.const 1))))
    (local.set $b (i32.load (i32.const 328)))
    (call $write (global.get $id) (local.get $b) (i32.const 0) (local.get $col) (i32.const 16384) (i32.const 340))
    (if (i32.load8_u (i32.const 340)) (then (return (i32.const 1))))
    (call $commit (global.get $id) (local.get $b) (i32.const 2048) (i32.const 1) (i32.const 360))
    (i32.load8_u (i32.const 360)))

  (func $fill (param $at i32) (param $px i32)
    (local $o i32)
    (loop $l
      (i32.store (i32.add (local.get $at) (local.get $o)) (local.get $px))
      (local.set $o (i32.add (local.get $o) (i32.const 4)))
      (br_if $l (i32.lt_u (local.get $o) (i32.const 16384)))))

  (func (export "run") (result i32)
    (local $i i32) (local $n i32)
    (call $fill (i32.const 16384) (i32.const 0xffff0000)) ;; B=0 G=0 R=ff A=ff
    (call $fill (i32.const 32768) (i32.const 0xff00ff00))
    (call $fill (i32.const 49152) (i32.const 0xff0000ff)) ;; B=ff
    (call $create (i32.const 16) (i32.const 7) (i32.const 64) (i32.const 64) (i32.const 256))
    (if (i32.load8_u (i32.const 256)) (then (return (call $fail))))
    (global.set $id (i32.load (i32.const 260)))
    (call $swapchain (global.get $id) (i32.const 2) (i32.const 300))
    (if (i32.load8_u (i32.const 300)) (then (return (call $fail))))
    ;; fase 1
    (local.set $i (i32.const 0))
    (loop $f1
      (if (call $frame (select (i32.const 16384) (i32.const 49152) (i32.and (local.get $i) (i32.const 1))))
        (then (return (call $fail))))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br_if $f1 (i32.lt_s (local.get $i) (i32.const 30))))
    ;; espera um evento (o gate derruba o compositor e depois manda a tecla)
    (local.set $n (i32.const 50000000))
    (loop $espera
      (call $poll (i32.const 256))
      (if (i32.eqz (i32.load8_u (i32.const 256)))
        (then
          (local.set $n (i32.sub (local.get $n) (i32.const 1)))
          (br_if $espera (i32.gt_s (local.get $n) (i32.const 0))))))
    (if (i32.eqz (i32.load8_u (i32.const 256))) (then (return (call $fail))))
    ;; fase 2: 29 quadros alternando e o último verde
    (local.set $i (i32.const 0))
    (loop $f2
      (if (call $frame (select (i32.const 16384) (i32.const 49152) (i32.and (local.get $i) (i32.const 1))))
        (then (return (call $fail))))
      (local.set $i (i32.add (local.get $i) (i32.const 1)))
      (br_if $f2 (i32.lt_s (local.get $i) (i32.const 29))))
    (if (call $frame (i32.const 32768)) (then (return (call $fail))))
    (call $log (i32.const 2) (i32.const 32) (i32.const 8))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
