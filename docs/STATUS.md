# STATUS — onde o SORAOS está

*Atualize este arquivo ao fim de toda tarefa.* Última atualização: 2026-12-03.

## Fase atual
| Trilha | Fase | Situação |
|---|---|---|
| A — ABI/apps | A0 ✅ | próximo: **A1** (`sora:gfx`, `sora:input`, WASI mínimo) |
| L — Linux Edition | L0 ✅ | próximo: **L1** (compositor Smithay + Vulkan) |
| C — Core | C0–C4 ✅, **C5 implementada, aguardando gates** | próximo: verificar C5 → fortalecer a fundação (ver abaixo) |

## Verificado
| O quê | Onde | Resultado |
|---|---|---|
| `cargo test -p sora-host-common -p sorad` (11 testes, conformance A0) | nuvem + máquina do usuário | ✅ |
| `cargo xtask run-app hello` | máquina do usuário | ✅ |
| `cargo xtask gates all` — C0 + C1 + C2 (20) | máquina do usuário | ✅ |
| `cargo xtask test` — C0–C4 (33 gates, 26 testes do host) | máquina do usuário | ✅ |
| Kernel C5: clippy | nuvem (stable + `RUSTC_BOOTSTRAP`) | ✅ |
| `cargo xtask test` — C5 (+3 = 36 gates) | máquina do usuário | ⏳ pendente |

## Gates do Core (`core/gates.txt`)
| Gate | Fase | Status |
|---|---|---|
| `BOOT entry`, `SERIAL hello`, `BOOT phys-offset`, `BOOT memory-map` | C0 | ✅ |
| `FB console`, `GDT load`, `INT breakpoint`, `MM frames`, `MM heap` | C1 | ✅ |
| `ACPI madt`, `APIC init`, `APIC timer`, `KBD ps2` | C1 | ✅ |
| `APIC calibrated`, `SCHED init`, `SCHED sleep` | C2 | ✅ |
| `STACK guard`, `SCHED preempt`, `SCHED reap`, `WQ drain` | C2 | ✅ |
| `PCI enum`, `VIRTIO blk`, `NET virtio`, `INPUT virtio` | C3a | ✅ |
| `BLK rw`, `FS sysimg mount`, `FS sysimg verify` | C3a | ✅ |
| `VFS sys`, `FS data mount`, `FS data rw`, `FS data persist` | C3b | ✅ |
| `CONF a0`, `WASM hello` | C4 | ✅ |
| `NET up`, `NET dhcp`, `NET tcp echo` | C5 | ⏳ |

## Próximos passos
1. Usuário roda `cargo xtask test` (inclui `gates all`); corrigir o que falhar.
2. Decisão do usuário: **fortalecer a fundação do Core antes dos detalhes**.
   Candidatos (dívidas abaixo): IRQs para virtio (blk/net) em vez de polling;
   tarefas de app com pilha própria (apps fora da `kmain`); heap crescente;
   isolamento por processo / Ring 3 para o runtime (C10); SMP.
3. Depois: **A1** (`sora:gfx`, `sora:input`, WASI) e **L1** (compositor).

## Problemas conhecidos / dívidas
- virtio em polling (sem IRQ); bounce buffer em todo I/O (uma cópia extra).
- Rede: sem IPv6, `netd` acorda a cada 10 ms mesmo sem tráfego.
- `BLK` é um `Mutex<Vec<_>>`: um I/O longo segura o lock (ok com preempção, mas serializa).
- Escalonador: sem prioridades; quantum = 1 tick (10 ms); só 1 CPU.
- Heap fixo de 16 MiB, sem crescimento.
- Teclado: só fila de scancodes; virtio-input só inicializado (eventos com `sora:input`).
- PS/2 ausente em hardware real faz o gate `KBD ps2` falhar (ok no QEMU).
- Calibração depende do PIT; máquinas sem PIT precisarão de HPET/TSC.
- `sysimg` ainda sem assinatura (C9).
- FAT32: só nomes 8.3, sem cache, API de arquivo inteiro; `DATA` serializa todo acesso a `/data`.
- `appvm`: só mundos planos (ADR-008); apps rodam na `kmain`, um por vez, sem preempção entre apps (fuel limita).
