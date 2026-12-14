# Conformance S1 — preferências (`sora:app/settings`)

Componente em WAT (ABI canônica à mão), mundo `gui-app`. Manifesto de teste: `name = "conf-s1"`.
O caso começa e termina com o tema `dark` (o padrão) e não muda mais nada.

| Arquivo | Capabilities | Esperado (as duas edições) |
|---|---|---|
| `settings.wat` | `log`, `settings` | ok; logs `theme=dark`, `theme=light`, `layout=us`, `tema inválido: azul (use dark ou light)`, `preferência desconhecida: zoom`, `vazio`, `settings ok` |
| `settings.wat` | `log` | trap: capability `settings` negada |

Testes: `linux/sorad/tests/conformance_s1.rs`, `libs/appvm/tests/conformance_s1.rs` e o gate
`CONF s1` do Core (ring 3, preferências reais do kernel).
