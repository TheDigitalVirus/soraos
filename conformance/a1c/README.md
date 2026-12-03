# Conformance A1c — subconjunto WASI 0.2 (ADR-010)

Componentes escritos em WAT (ABI canônica à mão), mundo `gui-app`. Manifesto
de teste: `name = "conf-a1c"`.

| Arquivo | Capabilities | Esperado (as duas edições) |
|---|---|---|
| `wasi.wat` | `log` | ok; logs `conf-a1c`, `SORA_EDITION`, `wasi ok` |
| `exit.wat` | `log` | ok (por `exit(ok)`); logs só `antes` |
| `exitcode.wat` | — | erro `o app saiu com código 3` |
| `pollable.wat` | — | trap com "pollables" na mensagem |

Testes: `linux/sorad/tests/conformance_a1c.rs`, `core/appvm/tests/conformance_a1c.rs`
e o gate `CONF a1c` do Core (ring 3).
