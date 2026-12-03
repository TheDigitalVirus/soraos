# Kernel do SORAOS Core

`core/kernel/` — Rust `no_std`, alvo `x86_64-unknown-none`, boot por
`bootloader 0.11.17` (UEFI e BIOS). Feature nightly usada: `abi_x86_interrupt`.

## Ordem de inicialização (`main.rs`)
1. Serial COM1 → gates `BOOT entry`, `SERIAL hello`
2. Console no framebuffer → `FB console`
3. GDT + TSS (IST p/ #DF) → `GDT load`
4. IDT + `int3` → `INT breakpoint`
5. `mm::init`: frames (bitmap) → paginação → heap → `BOOT phys-offset`,
   `BOOT memory-map`, `MM frames`, `MM heap`
6. ACPI MADT → `ACPI madt`
7. APIC (8259 off, LAPIC on, timer) → `APIC init`
7a. (dentro de `apic::init`) timer calibrado com o PIT, periódico a `HZ`=100
8. PS/2 + rota IRQ 1 no IOAPIC → `KBD ps2`
9. `sched::init` (tarefa 0 = kmain, `idle`, `kworker`) → `SCHED init`
10. `sti` + `selftest::c2()` → `APIC calibrated`, `APIC timer`, `SCHED sleep`,
    `STACK guard`, `SCHED preempt`, `SCHED reap`, `WQ drain`
11. `selftest::c3()`: PCI → virtio → `BLK rw` (só no disco `SORASCRT`) →
    `sysimg` → `PCI enum`, `VIRTIO blk`, `NET virtio`, `INPUT virtio`, `BLK rw`,
    `FS sysimg mount`, `FS sysimg verify`
12. `selftest::c3b()`: VFS → `VFS sys`, `FS data mount`, `FS data rw`, `FS data persist`
13. `selftest::c4()`: conformance A0 lida de `/sys/conformance/a0/` → `CONF a0`;
    app `/sys/apps/hello` (Rust) → `WASM hello`. Apps rodam na pilha da `kmain`.
14. `selftest::c5()`: `net::init` (+ tarefa `netd`) → `NET up`, `NET dhcp`,
    `NET tcp echo` (ver `network.md`)
15. `selftest::c5c()`: `hello` numa tarefa de app → `APP task`; dois apps em
    loop ao mesmo tempo (fuel calibrado para ~20 ticks) → `APP concurrent`
16. `selftest::c5d()`: processos em ring 3 → `USER ring3`, `USER fault`,
    `USER preempt`, `USER cleanup`
17. `gate::done()` → sai do QEMU (código 33 = sucesso)

## Módulos
| Módulo | Responsabilidade |
|---|---|
| `serial` | COM1, `kprint!`/`kprintln!` (serial + fb), lock com IRQs off |
| `gate` | marcadores de teste |
| `qemu` | `isa-debug-exit` |
| `arch::gdt` | GDT, TSS, IST |
| `arch::idt` | exceções e handlers de IRQ |
| `arch::acpi` | RSDP/RSDT/XSDT/MADT (parser próprio) |
| `arch::apic` | 8259 off, LAPIC (timer, EOI), IOAPIC (rotas) |
| `arch::port` | `inb`/`outb`/`io_wait` |
| `mm::frame` | alocador de frames por bitmap (`FRAMES`, `GlobalFrames`) |
| `mm::paging` | `OffsetPageTable` (`MAPPER`), `map_new`, `map_mmio` |
| `mm::heap` | `#[global_allocator]` |
| `sched` | escalonador round-robin preemptivo, tabela fixa de 64 tarefas |
| `sched::context` | `switch_context` (naked asm), trampolim, pilha inicial |
| `sched::stack` | slots de pilha com guard page |
| `sched::workqueue` | fila fixa de trabalho adiado + tarefa `kworker` |
| `selftest` | autotestes do boot → gates |
| `fs::sysimg` | imagem de sistema RO verificada por SHA-256 (ver `storage.md`) |
| `fs::vfs` | montagens `/sys` (sysimg) e `/data` (FAT32 via crate `sora-fat32`) |
| (crate) `sora-appvm` | runtime de apps: wasmi + ABI `sora:app` (ver `abi.md`) |
| `net` | smoltcp sobre virtio-net, DHCP, TCP, DNS; tarefa `netd` (ver `network.md`) |
| `apps` | apps em tarefas próprias: `load` (VFS), `spawn`, `wait` |
| `arch::syscall` | entrada `int 0x80` (naked), `enter_user` (iretq para ring 3) |
| `process` | processos em ring 3: espaço de endereçamento, syscalls, falhas, programas de teste |

**Pilha e wasmi:** o wasmi precisa de ~32–64 KiB de pilha (medido em release).
Desde a C5c cada app roda numa tarefa com pilha de 256 KiB (`stack::APP_STACK`);
o autoteste C4 ainda roda a conformance na `kmain` (256 KiB).
| `drivers::*` | ver `drivers.md` |

## Memória virtual
| Região | Endereço |
|---|---|
| Identidade (bootloader, contexto de boot) | < 4 GiB |
| Heap do kernel (16 MiB) | `0x0000_4444_0000_0000` |
| MMIO (sem cache, bump) | `0x0000_5555_0000_0000` |
| Pilhas de tarefas (slots de 512 KiB; pilha no topo, resto é guard) | `0x0000_6666_0000_0000` |
| Espaço de usuário (por processo; entrada P4 1) | `0x0000_0080_0000_0000` – `0x0000_00FF_FFFF_FFFF` |
| Kernel, pilha, memória física, framebuffer | metade alta (dinâmico, bootloader) |

`dynamic_range_start = 0xFFFF_8000_0000_0000` garante que o bootloader não use
a metade baixa. Novas regiões fixas do kernel vão na metade baixa.

## Interrupções
| Vetor | Origem |
|---|---|
| 0–31 | exceções (#DF usa IST 0) |
| 32 | timer LAPIC (periódico, 100 Hz, calibrado com o PIT) |
| 33 | teclado PS/2 (IRQ ISA 1 → GSI via override → IOAPIC) |
| 40–43 | linhas INTx PCI (virtio), uma por linha distinta |
| 0x80 | syscalls de ring 3 (DPL 3) |
| 0xFF | espúria do LAPIC |

## Processos em ring 3 (C5d-1)
- GDT: código/dados de kernel, dados/código de usuário (RPL 3), TSS.
  TSS mutável: **RSP0** recebe o topo da pilha de kernel da próxima tarefa a
  cada troca (`gdt::set_kernel_stack`); IST 0 continua para #DF.
- Espaço de endereçamento: P4 própria com as entradas do kernel copiadas (sem
  bit de usuário) e a **entrada P4 1** (`0x80_0000_0000..0x100_0000_0000`)
  privada. Código em `USER_CODE` (`0x80_0000_0000`), pilha de 16 KiB abaixo de
  `0xF0_0000_0000`. O kernel precisa ter todas as suas entradas P4 criadas
  antes do primeiro processo (heap, MMIO e pilhas já existem no boot).
- A tarefa do processo começa em ring 0 (`user_entry`) e salta com `iretq`.
  A troca de tarefa carrega o CR3 da próxima (kernel = CR3 da `kmain`).
- Syscalls por `int 0x80`: `rax` = número, `rdi/rsi/rdx` = argumentos.
  0 `exit`, 1 `log(ptr,len)`, 2 `yield`, 3 `getpid`. Ponteiros validados
  página a página (presentes + usuário) antes de copiar.
- #PF/#GP/#UD com CS em ring 3 → `process::fault_current` (só o processo morre).
- `process::kill`, `process::wait`; o `reap` libera pilha e espaço
  (`free_address_space`). Contadores `live_frames`/`live_spaces` para os gates.
- Ainda **não** há carregador ELF: os testes usam código de máquina escrito à
  mão (`process::programs`). O runtime WASM continua em ring 0 até a C5d-2.

## Locks (ordem para evitar deadlock)
`MMIO` → `MAPPER` → `FRAMES` → heap. `PORT` (serial), `CONSOLE` (fb), `SCHED`
e a fila da work queue só com interrupções desligadas; `CONSOLE` usa `try_lock`.
**O handler do timer não pode alocar nem mapear memória** (a tarefa
interrompida pode estar com o lock do heap/`MAPPER`/`FRAMES`).

## Escalonador (C2)
- Round-robin preemptivo: cada tick (10 ms) chama `sched::on_tick` depois do
  EOI; acorda tarefas `Sleeping` e troca para a próxima `Ready`.
- Estados: `Ready`, `Running`, `Sleeping{until}`, `Blocked`, `Dead`, `Reaping`.
- Troca de contexto: só registradores callee-saved (kernel é soft-float, sem SSE).
  Tarefa nova começa no trampolim, que liga interrupções e chama a entrada.
- `exit()` marca `Dead`; a `idle` libera a pilha (`reap`) fora de IRQ.
- Pilhas: `KERNEL_STACK` 64 KiB (`spawn`), `APP_STACK` 256 KiB, máx. 508 KiB
  (`spawn_with(nome, pilha, fn(u64), arg)`). Abaixo da pilha, o slot fica sem
  mapeamento (guard); falhas ali são reportadas como estouro da tarefa.
- API: `spawn`, `spawn_with`, `exit`, `yield_now`, `sleep_ticks`, `sleep_if`, `block_if`,
  `wake` (acorda `Blocked` ou `Sleeping`), `current`.
- Estouro de pilha → #DF (IST) → mensagem com a tarefa culpada via CR2.
- Work queue: `workqueue::push(fn(u64), arg)` (seguro em IRQ) → `kworker`.

## Próximas fases
- **C6:** compositor por software servindo `sora:gfx` (depende da A1).
