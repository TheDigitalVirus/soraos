# STATUS — onde o SORAOS está

*Atualize este arquivo ao fim de toda tarefa.* Última atualização: 2026-12-03.

## Fase atual
| Trilha | Fase | Situação |
|---|---|---|
| A — ABI/apps | A0 ✅ | próximo: **A1** (`sora:gfx`, `sora:input`, WASI mínimo) |
| L — Linux Edition | L0 ✅ | próximo: **L1** (compositor Smithay + Vulkan) |
| C — Core | C0 ✅, **C1 implementada, aguardando gates** | próximo: verificar C1 → **C2** (tarefas/preempção) |

## Verificado
| O quê | Onde | Resultado |
|---|---|---|
| `cargo test -p sora-host-common -p sorad` (11 testes, conformance A0) | nuvem + máquina do usuário | ✅ |
| `cargo xtask run-app hello` | máquina do usuário | ✅ |
| `cargo xtask gates all` — gates C0 | máquina do usuário | ✅ |
| Kernel C1: clippy (tipos/APIs) | nuvem (stable + `RUSTC_BOOTSTRAP`) | ✅ |
| `cargo xtask gates all` — gates C1 | máquina do usuário | ⏳ pendente |

## Gates do Core (`core/gates.txt`)
| Gate | Fase | Status |
|---|---|---|
| `BOOT entry`, `SERIAL hello`, `BOOT phys-offset`, `BOOT memory-map` | C0 | ✅ |
| `FB console`, `GDT load`, `INT breakpoint` | C1 | ⏳ |
| `MM frames`, `MM heap` | C1 | ⏳ |
| `ACPI madt`, `APIC init`, `APIC timer` | C1 | ⏳ |
| `KBD ps2` | C1 | ⏳ |

## Próximos passos
1. Usuário roda `cargo xtask gates all`; corrigir o que falhar.
2. **C2:** calibrar timer do LAPIC (PIT), tarefas de kernel com pilhas + guard
   pages, troca de contexto preemptiva, work queue. Referência: planos de
   fase 10–11 do KPIO (`docs/references.md`).
3. **A1 + L1** em paralelo, quando o Core estiver em C2.

## Problemas conhecidos / dívidas
- Timer do LAPIC sem calibração (frequência depende da CPU) → C2.
- `map_mmio` assume que remapeamentos da mesma página pedem o mesmo tamanho.
- Heap fixo de 16 MiB, sem crescimento.
- Teclado: só fila de scancodes; sem decodificação/layout (vem com `sora:input`).
- PS/2 ausente em hardware real faz o gate `KBD ps2` falhar (ok no QEMU) —
  tornar condicional ao flag "8042" do FADT quando houver USB (C10).
