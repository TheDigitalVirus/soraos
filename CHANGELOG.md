# Changelog

Formato: mais recente primeiro. Cada entrada cita a fase/marco do roadmap.

## 2026-12-03 — C3a (dispositivos e sysimg do Core)
- C3 dividida em C3a (dispositivos + sysimg) e C3b (VFS + FAT32).
- `drivers::pci`: enumeração por portas 0xCF8/0xCFC (todos os barramentos).
- `drivers::virtio`: crate `virtio-drivers` 0.13, polling; HAL com DMA
  contíguo e bounce buffers; blk, net (MAC) e input inicializados; gpu detectada.
- `mm`: `phys_to_virt`, `alloc_contiguous`/`dealloc_contiguous`, `map_mmio`
  por faixas (reaproveita mapeamentos que cobrem o pedido).
- `fs::sysimg`: imagem RO com índice e arquivos verificados por SHA-256.
- `core/rootfs/` (`/etc/motd`, `/etc/version`) + `xtask/src/sysimg.rs`
  (gerador + teste de ida e volta).
- QEMU: disco de boot via `ide-hd` com `bootindex=0`; discos virtio `sysimg`
  (readonly) e `scratch` (`SORASCRT`, recriado a cada boot); virtio-net; virtio-keyboard.
- Regra nova: o kernel só escreve em discos marcados (`docs/storage.md`).
- 7 gates novos (27 no total). C2 verificada (20/20).

## 2026-12-03 — C2 (tarefas e preempção do Core)
- Timer do LAPIC calibrado com o canal 2 do PIT; periódico a 100 Hz (`apic::HZ`).
- `sched`: escalonador round-robin preemptivo com tabela fixa (64 tarefas, sem
  alocação no caminho do timer); `switch_context` em naked asm; trampolim;
  tarefas `kmain`, `idle` (libera pilhas mortas + `hlt`) e `kworker`.
- `sched::stack`: pilhas de 64 KiB com guard page, região `0x6666_0000_0000`.
- Handlers de #PF/#DF identificam estouro de pilha pela guard page (CR2).
- `sched::workqueue`: fila fixa de 256 itens, segura em IRQ.
- `mm::paging`: `unmap_and_free`, `is_mapped`.
- `selftest.rs`: autotestes do boot separados do `main`.
- 7 gates novos (20 no total).
- C1 verificada na máquina do usuário (13/13 gates, UEFI e BIOS).

## 2026-12-03 — C1 (núcleo do Core) + documentação de contexto
- **core/kernel (C1):**
  - GDT + TSS com pilha IST para double fault.
  - IDT: #BP, #UD, #GP, #PF, #DF; vetores 32 (timer), 33 (teclado), 0xFF (espúrio).
  - `mm`: alocador de frames por bitmap, `OffsetPageTable`, `map_mmio` (sem cache),
    heap de 16 MiB em `0x4444_0000_0000` com `linked_list_allocator`.
  - Bootloader restrito à metade alta (`dynamic_range_start`); metade baixa
    reservada ao kernel.
  - ACPI: parser próprio de RSDP → RSDT/XSDT → MADT (CPUs, IOAPICs, overrides).
  - APIC: 8259 remapeado e mascarado; LAPIC habilitado; timer periódico;
    IOAPIC roteia IRQ 1 → vetor 33.
  - PS/2: inicialização do 8042 com self-tests; fila de scancodes lock-free.
  - Console de texto no framebuffer (noto-sans-mono 16 px, Latin-1).
  - Serial com `spin::Mutex` + `without_interrupts`; `kprintln!` escreve na
    serial e no framebuffer; desbloqueio forçado no pânico.
  - 9 gates novos (ver `core/gates.txt`).
- **docs:** `AGENTS.md`, `CLAUDE.md`, `docs/STATUS.md`, `architecture.md`,
  `abi.md`, `kernel.md`, `drivers.md`, `gui.md`, `linux-edition.md`,
  `testing.md`, `roadmap.md`, `references.md`.

## 2026-12-03 — A0 + L0 + C0
- `wit/sora-app`: ABI `sora:app@0.1.0` (`log`, `host.get-info`, export `run`).
- `host-common`: manifesto `app.toml` + capabilities (`no_std`).
- `linux/sorad`: runtime wasmtime com fuel e capabilities.
- `conformance/a0`: hello, error, spin (+ teste sem capability).
- `sdk/sora-sdk` + `apps/hello`.
- `core/kernel` (C0): boot UEFI/BIOS (bootloader 0.11.17), serial, gates.
- `xtask`: kernel, image, qemu, gates, app, run-app, test (via `Command`).
- ADRs 001–007.
