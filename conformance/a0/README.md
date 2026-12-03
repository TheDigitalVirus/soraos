# Conformance A0 — `sora:app@0.2.0` (mundo `app`)

Apps de teste que **toda edição** do SORAOS precisa executar com o mesmo resultado.

| App | Manifesto | Resultado esperado |
|---|---|---|
| `hello.wat` | `capabilities = ["log"]` | logs `"hello from conformance"` e `"conf-hello"`; `run` → ok |
| `hello.wat` | `capabilities = []` | trap: capability `log` negada; o host continua vivo |
| `error.wat` | `capabilities = []` | `run` → `err("boom")` |
| `spin.wat` | `capabilities = []` | interrompido por esgotamento de fuel; o host continua vivo |

Os `.wat` são módulos core escritos na canonical ABI. O teste os transforma em
componentes embutindo `wit/sora-app` (via `wit-component`).

- Linux Edition: `cargo test -p sorad` (ver `linux/sorad/tests/conformance_a0.rs`).
- Core: gate `CONF a0` (quando o runtime wasmi existir, fase C4).
