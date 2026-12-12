# Conformance Y1 — árvore do sistema e estatísticas (`sora:app/sysinfo`)

Componente em WAT (ABI canônica à mão), mundo `gui-app`. Manifesto de teste: `name = "conf-y1"`.

| Arquivo | Capabilities | Esperado (as duas edições) |
|---|---|---|
| `sysinfo.wat` | `log`, `sysinfo` | ok; logs `raiz ok`, `volume ok`, `só a pasta pessoal pode ser alterada`, `stats ok`, `sysinfo ok` |
| `sysinfo.wat` | `log` | trap: capability `sysinfo` negada |

Invariantes entre edições: `list("/")` tem ≥ 3 entradas; `/bin` é somente leitura; `rename` fora de
`/data/home` falha com a mesma mensagem; há ≥ 1 CPU.
