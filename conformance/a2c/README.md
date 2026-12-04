# Conformance A2c — teclas cruas e ANSI

`keys.wat` (capability `term`), mundo `gui-app`, manifesto `name = "conf-a2c"`.

| Roteiro de teclas | Saída esperada (as duas edições) |
|---|---|
| `aB<enter><up><ctrl-s><esc>` | `\x1b[2J\x1b[H` + `aBEu^sX` |
| (nenhum) | `\x1b[2J\x1b[H` |

Roteiros usam `host_common::keys::parse_script`. A interpretação do ANSI na
grade do Core é conferida pelo gate `TERM ansi`.

Testes: `linux/sorad/tests/conformance_a2c.rs`, `core/appvm/tests/conformance_a2c.rs`
e o gate `CONF a2c` (Core, ring 3).
