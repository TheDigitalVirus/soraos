# Conformance A1 — `sora:app@0.2.0` (mundo `gui-app`)

| App | Capabilities | Entrada | Resultado esperado |
|---|---|---|---|
| `draw.wat` | `log`, `gfx` | — | ok; log `"desenhado"`; superfície 1 `"conf-a1"` 2×2 com os pixels `00 00 ff ff  00 ff 00 ff  ff 00 00 ff  ff ff ff ff`, 1 present |
| `draw.wat` | `log` | — | trap: capability `gfx` negada |
| `badpresent.wat` | `gfx` | — | `err` contendo `"present com 15 bytes"` |
| `input.wat` | `log`, `input` | key-down, code 42 | ok; log `"tecla 42"` |
| `input.wat` | `log`, `input` | (nenhum) | `err("sem evento")` |

Regras de host verificadas: dimensões 1..=8192, até 16 superfícies, `present`
exige `width*height*4` bytes, dano dentro da superfície (ver `docs/gui.md`).

- Linux Edition: `linux/sorad/tests/conformance_a1.rs` ✅
- Core: pendente (A1b/C6 — `appvm` + compositor).
- `swaploop.wat` (só Core): gate `COMPD fallback mapped`.
