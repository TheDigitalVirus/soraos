# Drivers

## Core (`core/kernel/src/drivers/`)
| Driver | Arquivo | Fase | Estado |
|---|---|---|---|
| Serial COM1 (16550) | `serial.rs` (raiz) | C0 | ✅ |
| Console framebuffer | `drivers/fb.rs` | C1 | ✅ |
| PS/2 (8042) + teclado | `drivers/ps2.rs` | C1 | ✅ |
| LAPIC/IOAPIC | `arch/apic.rs` | C1 | ✅ |
| PIT (só calibração do LAPIC) | `arch/apic.rs` | C2 | ✅ |
| PCI (enumeração, portas 0xCF8/0xCFC) | `drivers/pci.rs` | C3a | ✅ |
| virtio HAL (DMA contíguo + bounce buffers) | `drivers/virtio/hal.rs` | C3a | ✅ |
| virtio-blk (+ `read_sectors`/`write_sectors`) | `drivers/virtio/mod.rs` | C3a | ✅ |
| virtio-net (smoltcp via `net::device`) | `drivers/virtio/mod.rs`, `net/device.rs` | C3a/C5 | ✅ init, ⏳ pilha |
| virtio-input (só init; eventos com `sora:input`) | `drivers/virtio/mod.rs` | C3a | ✅ |
| virtio-gpu 2D | — | C6 | detectada, sem driver |
| NVMe, AHCI, xHCI (USB) | — | C10 | planejado (essencial p/ resgate em hardware real) |
| virtio-gpu 3D (Venus) | — | C8 | spike |

### Detalhes
- **fb:** usa o framebuffer do bootloader (RGB/BGR/U8). Fonte noto-sans-mono
  16 px com Latin-1. Rolagem por `copy_within`. É só console de diagnóstico.
- **ps2:** todos os laços com limite (`SPINS`). Self-test do controlador (0xAA→0x55)
  e da porta 1 (0xAB→0x00). IRQ enfileira scancodes (set 1, tradução do 8042
  ligada) numa fila SPSC lock-free; `read_scancode()` consome.
  Decodificação/layout entra com `sora:input` (A1/C6).
- **apic:** 8259 remapeado (0x20/0x28) e mascarado. LAPIC: SVR=0x1FF, timer
  periódico div 16 a 100 Hz, calibrado medindo 10 ms no canal 2 do PIT (modo 0). IOAPIC: respeita
  polaridade/disparo dos overrides da MADT; destino = LAPIC atual.

- **pci:** mecanismo #1 por portas (funciona sem ECAM, ex.: QEMU `pc`).
  Reaproveita os tipos `PciRoot`/`ConfigurationAccess` do `virtio-drivers`.
  Varre os 256 barramentos.
- **virtio:** crate `virtio-drivers` 0.13, transporte PCI moderno, **polling**
  (sem IRQ ainda). O probe liga `MEMORY_SPACE | BUS_MASTER`. HAL: DMA em frames
  contíguos (`alloc_contiguous`), `share`/`unshare` com bounce buffers (heap
  não é contíguo fisicamente), MMIO via `map_mmio`.

### Regras para drivers do Core
- Nada de espera infinita em hardware.
- MMIO sempre via `mm::paging::map_mmio` (sem cache).
- Handler de IRQ: mínimo de trabalho, sem alocação, termina com `apic::eoi()`.
- Cada driver novo traz um gate (ex.: `BLK rw`, `NET dhcp`).

## Linux Edition
Usa os drivers do Linux. Nada a implementar além do compositor/serviços (ver
`linux-edition.md`).
