# Conformance U0 — fluxos padrão (ADR-028)

Componentes em WAT (ABI canônica à mão), mundo `gui-app`. Manifesto de teste: `name = "conf-u0"`.

| Arquivo | Capabilities | Entrada | Esperado (as duas edições) |
|---|---|---|---|
| `stdio.wat` | `term` | `["abc", "de"]` | ok; terminal `ola\nfalha\nabc\nde\nfim\n` |
| `stdio.wat` | `term` | nenhuma | ok; terminal `ola\nfalha\nfim\n` |
| `stdio.wat` | `log` | — | trap: capability `term` negada |

Testes: `libs/appvm/tests/conformance_u0.rs`, `linux/sorad/tests/conformance_u0.rs` e o gate `CONF u0` do Core.

## exitcode (`proc.wait-code`)

O pai (`exitcode.wat`, capabilities `log` e `proc`) inicia os apps `conf-ok0` (termina ok),
`conf-exit3` (`wasi:cli/exit.exit-with-code(3)`) e `conf-falha` (`run` devolve `err`) e confere o
código de `wait-code`. Esperado nas duas edições: logs `ok0=0`, `exit3=3`, `falha=1`.
