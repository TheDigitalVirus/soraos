# Conformance A4b — `sora:app/wm`

`wm.wat` (capabilities `log`, `gfx`, `wm`): tamanho da tela, área de trabalho
(só uma), lista de janelas com uma superfície própria (título, app, foco),
`focus` válido e inválido, e a janela some depois de `surface.destroy`.

Esperado nas duas edições — logs: `a área de trabalho já existe`,
`1 janela: janela`, `foco ok`, `janela inexistente: 9999`, `0 janelas`.
Sem a capability `wm`: capability negada (`wm`).
