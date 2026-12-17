;; Conformance A5 — `sora:app/webgpu` (capabilities `log`, `gfx`, `gpu`).
;; Gerado à mão (os bytes dos vértices vêm de f32 little-endian).
;; Esperado nas duas edições — logs, nesta ordem:
;;   "sem device: chame request-device"   (antes do request-device)
;;   "erro de WGSL"                       (shader inválido → err)
;;   "triângulo ok"                       (desenho 32x32 conferido pela leitura)
;;   "present ok"                         (textura mostrada numa superfície)
;;   "draw sem set-pipeline"              (erro de validação no submit)
;;   "textura destruída"                  (read-texture depois do destroy → err)
(module
  (import "sora:app/log@0.2.0" "log" (func $log (param i32 i32 i32)))
  (import "sora:app/surface@0.2.0" "create" (func $surface (param i32 i32 i32 i32 i32)))
  (import "sora:app/webgpu@0.2.0" "request-device" (func $device (param i32)))
  (import "sora:app/webgpu@0.2.0" "create-shader-module" (func $shader (param i32 i32 i32)))
  (import "sora:app/webgpu@0.2.0" "create-buffer" (func $buffer (param i64 i32 i32)))
  (import "sora:app/webgpu@0.2.0" "write-buffer" (func $write (param i32 i64 i32 i32 i32)))
  (import "sora:app/webgpu@0.2.0" "create-texture" (func $texture (param i32 i32 i32 i32)))
  (import "sora:app/webgpu@0.2.0" "create-render-pipeline"
    (func $pipeline (param i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32 i32)))
  (import "sora:app/webgpu@0.2.0" "create-command-encoder" (func $encoder (param i32)))
  (import "sora:app/webgpu@0.2.0" "begin-render-pass"
    (func $begin (param i32 i32 i32 f32 f32 f32 f32 i32 i32 i32 f32 i32)))
  (import "sora:app/webgpu@0.2.0" "set-pipeline" (func $set_pipeline (param i32 i32 i32)))
  (import "sora:app/webgpu@0.2.0" "set-vertex-buffer" (func $set_vb (param i32 i32 i32 i64 i32)))
  (import "sora:app/webgpu@0.2.0" "draw" (func $draw (param i32 i32 i32 i32 i32 i32)))
  (import "sora:app/webgpu@0.2.0" "end-render-pass" (func $end (param i32 i32)))
  (import "sora:app/webgpu@0.2.0" "submit" (func $submit (param i32 i32)))
  (import "sora:app/webgpu@0.2.0" "read-texture" (func $read (param i32 i32)))
  (import "sora:app/webgpu@0.2.0" "present" (func $present (param i32 i32 i32)))
  (import "sora:app/webgpu@0.2.0" "destroy" (func $destroy (param i32)))
  (memory (export "memory") 2)
  (global $heap (mut i32) (i32.const 16384))

  (data (i32.const 16) "conf-a5") ;; 7
  (data (i32.const 32) "vs") ;; 2
  (data (i32.const 40) "fs") ;; 2
  (data (i32.const 48) "erro de WGSL") ;; 12
  (data (i32.const 64) "tri\c3\a2ngulo ok") ;; 13
  (data (i32.const 96) "textura destru\c3\adda") ;; 18
  (data (i32.const 128) "present ok") ;; 10
  (data (i32.const 144) "falhou") ;; 6
  (data (i32.const 160) "fn quebrado( {") ;; 14
  (data (i32.const 192) "tela") ;; 4
  ;; WGSL do triângulo (296 bytes).
  (data (i32.const 1024) "struct O { @builtin(position) p: vec4<f32>, @location(0) c: vec3<f32> }\0a@vertex fn vs(@location(0) p: vec2<f32>, @location(1) c: vec3<f32>) -> O {\0a  var o: O;\0a  o.p = vec4<f32>(p, 0.5, 1.0);\0a  o.c = c;\0a  return o;\0a}\0a@fragment fn fs(i: O) -> @location(0) vec4<f32> { return vec4<f32>(i.c, 1.0); }\0a")
  ;; Vértices: posição (vec2) + cor (vec3), 20 bytes cada.
  (data (i32.const 3072) "\00\00\00\00\cd\cc\4c\3f\00\00\80\3f\00\00\00\00\00\00\00\00\cd\cc\4c\bf\cd\cc\4c\bf\00\00\00\00\00\00\80\3f\00\00\00\00\cd\cc\4c\3f\cd\cc\4c\bf\00\00\00\00\00\00\00\00\00\00\80\3f")
  ;; vertex-buffer-layout (16 bytes) e 2 vertex-attribute (12 bytes cada).
  (data (i32.const 3200) "\14\00\00\00\00\00\00\00\40\0c\00\00\02\00\00\00")
  (data (i32.const 3136) "\01\00\00\00\00\00\00\00\00\00\00\00\02\00\00\00\08\00\00\00\01\00\00\00")

  (func (export "cabi_realloc") (param i32 i32) (param $align i32) (param $size i32) (result i32)
    (local $p i32)
    (local.set $p
      (i32.and
        (i32.add (global.get $heap) (i32.sub (local.get $align) (i32.const 1)))
        (i32.xor (i32.sub (local.get $align) (i32.const 1)) (i32.const -1))))
    (global.set $heap (i32.add (local.get $p) (local.get $size)))
    (local.get $p))

  (func $fail (param $where i32) (result i32)
    (i32.store (i32.const 700) (local.get $where))
    (call $log (i32.const 4) (i32.const 144) (i32.const 6))
    (i32.store8 (i32.const 512) (i32.const 1))
    (i32.store (i32.const 516) (i32.const 144))
    (i32.store (i32.const 520) (i32.const 6))
    (i32.const 512))

  ;; Registra a mensagem de um `err` em `ret`.
  (func $log_err (param $ret i32)
    (call $log (i32.const 2) (i32.load offset=4 (local.get $ret)) (i32.load offset=8 (local.get $ret))))

  (func $ok (param $ret i32) (result i32)
    (i32.eqz (i32.load8_u (local.get $ret))))

  (func (export "run") (result i32)
    (local $sh i32) (local $vb i32) (local $tex i32) (local $p i32) (local $enc i32) (local $px i32)
    (local $surf i32)
    ;; 1. Sem device → err.
    (call $shader (i32.const 1024) (i32.const 296) (i32.const 256))
    (if (call $ok (i32.const 256)) (then (return (call $fail (i32.const 1)))))
    (call $log_err (i32.const 256))
    ;; 2. request-device → ok(nome).
    (call $device (i32.const 256))
    (if (i32.eqz (call $ok (i32.const 256))) (then (return (call $fail (i32.const 2)))))
    ;; 3. WGSL inválido → err.
    (call $shader (i32.const 160) (i32.const 14) (i32.const 256))
    (if (call $ok (i32.const 256)) (then (return (call $fail (i32.const 3)))))
    (call $log (i32.const 2) (i32.const 48) (i32.const 12))
    ;; 4. Shader, vertex buffer, textura, pipeline.
    (call $shader (i32.const 1024) (i32.const 296) (i32.const 256))
    (if (i32.eqz (call $ok (i32.const 256))) (then (call $log_err (i32.const 256)) (return (call $fail (i32.const 4)))))
    (local.set $sh (i32.load offset=4 (i32.const 256)))
    ;; usage = vertex (32) | copy-dst (8)
    (call $buffer (i64.const 60) (i32.const 40) (i32.const 256))
    (if (i32.eqz (call $ok (i32.const 256))) (then (return (call $fail (i32.const 5)))))
    (local.set $vb (i32.load offset=4 (i32.const 256)))
    (call $write (local.get $vb) (i64.const 0) (i32.const 3072) (i32.const 60) (i32.const 256))
    (if (i32.eqz (call $ok (i32.const 256))) (then (return (call $fail (i32.const 6)))))
    (call $texture (i32.const 32) (i32.const 32) (i32.const 0) (i32.const 256))
    (if (i32.eqz (call $ok (i32.const 256))) (then (return (call $fail (i32.const 7)))))
    (local.set $tex (i32.load offset=4 (i32.const 256)))
    ;; state: rgba8unorm, triangle-list, cull none, compare never, flags = front-face-ccw
    (call $pipeline (local.get $sh) (i32.const 32) (i32.const 2) (i32.const 40) (i32.const 2)
      (i32.const 3200) (i32.const 1)
      (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 0) (i32.const 1) (i32.const 256))
    (if (i32.eqz (call $ok (i32.const 256))) (then (call $log_err (i32.const 256)) (return (call $fail (i32.const 8)))))
    (local.set $p (i32.load offset=4 (i32.const 256)))
    ;; 5. Encoder: limpa de preto opaco e desenha.
    (call $encoder (i32.const 256))
    (local.set $enc (i32.load offset=4 (i32.const 256)))
    (call $begin (local.get $enc) (local.get $tex)
      (i32.const 1) (f32.const 0) (f32.const 0) (f32.const 0) (f32.const 1)
      (i32.const 0) (i32.const 0) (i32.const 0) (f32.const 0) (i32.const 256))
    (if (i32.eqz (call $ok (i32.const 256))) (then (return (call $fail (i32.const 9)))))
    (call $set_pipeline (local.get $enc) (local.get $p) (i32.const 256))
    (call $set_vb (local.get $enc) (i32.const 0) (local.get $vb) (i64.const 0) (i32.const 256))
    (call $draw (local.get $enc) (i32.const 3) (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 256))
    (call $end (local.get $enc) (i32.const 256))
    (call $submit (local.get $enc) (i32.const 256))
    (if (i32.eqz (call $ok (i32.const 256))) (then (call $log_err (i32.const 256)) (return (call $fail (i32.const 10)))))
    ;; 6. Leitura: canto = preto opaco; centro colorido e opaco.
    (call $read (local.get $tex) (i32.const 256))
    (if (i32.eqz (call $ok (i32.const 256))) (then (return (call $fail (i32.const 11)))))
    (if (i32.ne (i32.load offset=8 (i32.const 256)) (i32.const 4096)) (then (return (call $fail (i32.const 12)))))
    (local.set $px (i32.load offset=4 (i32.const 256)))
    (if (i32.ne (i32.load (local.get $px)) (i32.const 0xff000000)) (then (return (call $fail (i32.const 13)))))
    ;; pixel (16, 18): (18 * 32 + 16) * 4 = 2368
    (if (i32.or
          (i32.eq (i32.load offset=2368 (local.get $px)) (i32.const 0xff000000))
          (i32.ne (i32.load8_u offset=2371 (local.get $px)) (i32.const 255)))
      (then (return (call $fail (i32.const 14)))))
    (call $log (i32.const 2) (i32.const 64) (i32.const 13))
    ;; 7. present numa superfície 32x32.
    (call $surface (i32.const 192) (i32.const 4) (i32.const 32) (i32.const 32) (i32.const 256))
    (if (i32.eqz (call $ok (i32.const 256))) (then (return (call $fail (i32.const 15)))))
    (local.set $surf (i32.load offset=4 (i32.const 256)))
    (call $present (local.get $tex) (local.get $surf) (i32.const 256))
    (if (i32.eqz (call $ok (i32.const 256))) (then (call $log_err (i32.const 256)) (return (call $fail (i32.const 16)))))
    (call $log (i32.const 2) (i32.const 128) (i32.const 10))
    ;; 8. draw sem pipeline → o submit falha com a mensagem.
    (call $encoder (i32.const 256))
    (local.set $enc (i32.load offset=4 (i32.const 256)))
    (call $begin (local.get $enc) (local.get $tex)
      (i32.const 0) (f32.const 0) (f32.const 0) (f32.const 0) (f32.const 0)
      (i32.const 0) (i32.const 0) (i32.const 0) (f32.const 0) (i32.const 256))
    (call $draw (local.get $enc) (i32.const 3) (i32.const 1) (i32.const 0) (i32.const 0) (i32.const 256))
    (call $end (local.get $enc) (i32.const 256))
    (call $submit (local.get $enc) (i32.const 256))
    (if (call $ok (i32.const 256)) (then (return (call $fail (i32.const 17)))))
    (call $log_err (i32.const 256))
    ;; 9. destroy e leitura → err.
    (call $destroy (local.get $tex))
    (call $read (local.get $tex) (i32.const 256))
    (if (call $ok (i32.const 256)) (then (return (call $fail (i32.const 18)))))
    (call $log (i32.const 2) (i32.const 96) (i32.const 18))
    (i32.store8 (i32.const 512) (i32.const 0))
    (i32.const 512))
)
