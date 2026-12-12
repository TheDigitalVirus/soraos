# Conformance A2a — terminal e arquivos

Componentes em WAT (ABI canônica à mão), mundo `gui-app`. Manifesto de teste:
`name = "conf-a2a"`. A pasta pessoal não pode ter `conf` (o caso cria e remove).

| Arquivo | Capabilities | Entrada | Esperado (as duas edições) |
|---|---|---|---|
| `term.wat` | `term` | `["abc", "de"]` | ok; saída `ola\nabc\nde\nfim\n` |
| `term.wat` | `term` | nenhuma | ok; saída `ola\nfim\n` |
| `fs.wat` | `log`, `fs` | — | ok; logs `a.txt`, `não existe: nao.txt`, `caminho inválido: Grande?TXT`, `pasta não está vazia: conf`, `fs ok` |
| `fs.wat` | `log` | — | trap: capability `fs` negada |

Testes: `linux/sorad/tests/conformance_a2a.rs`, `core/appvm/tests/conformance_a2a.rs`
e o gate `CONF a2a` do Core (ring 3, pasta `/data/home` real).
