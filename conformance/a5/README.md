# Conformance A5 — `sora:app/webgpu`

`triangle.wat` (capabilities `log`, `gfx`, `gpu`): sem device → erro; WGSL
inválido → erro; shader + vertex buffer + textura 32x32 + pipeline; desenha um
triângulo, lê a textura e confere o canto (cor de limpeza) e o centro
(colorido, opaco); `present` numa superfície; `draw` sem `set-pipeline` → o
`submit` falha com "draw sem set-pipeline"; textura destruída → erro.

Roda igual nas duas edições (a GPU é a mesma, `sora-gpu`): testes
`conformance_a5` do `sora-appvm` e do `sorad`, e o gate `CONF a5` no Core.
