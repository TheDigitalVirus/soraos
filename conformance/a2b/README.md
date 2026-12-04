# Conformance A2b — um app inicia outro (`sora:app/proc`)

Componentes em WAT, mundo `gui-app`. `child.wat` é instalado como o app
`child` (capability `term`); `parent.wat` roda com manifesto `name =
"conf-a2b"`, capabilities `log`, `term`, `proc`.

| Caso | Esperado (as duas edições) |
|---|---|
| `run("child", ["oi"])` | ok; o filho escreve `oi\n` no terminal do pai |
| `run("child", [])` | err `o app saiu com código 3` |
| `run("nada", [])` | err `app não encontrado: nada` |
| `list-apps()` | contém `child` |
| saída total | `oi\nfim\n`; logs: as duas mensagens + `achou child` |

Testes: `linux/sorad/tests/conformance_a2b.rs`, `core/appvm/tests/conformance_a2b.rs`
e o gate `CONF a2b` (Core, ring 3, app `child` em `/sys/apps/child`).
