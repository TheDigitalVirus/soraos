# Roadmap

Plano completo (com justificativas) no Project do claude.ai: `SORAOS_plano.md`.
Este arquivo é o resumo operacional. Status atual em `STATUS.md`.

## Plano v3 (dez/2026) — fases atuais

Plano completo e justificativas: `SORAOS_plano.md` (Project), seções 3–6; decisões no ADR-020.
Ordem: **V0 → W1 → F1 → H1 → V1 → G1** (F1 pode andar em paralelo depois da V0).
Cada fase termina com os gates novos **e** todos os antigos verdes, rodados por quem implementou.
Bibliotecas puras do vibeOS (MIT) entram inteiras, com os testes delas, em `vendor/vibeos/` (ADR-021).

| Fase | Entrega | Gates | Situação |
|---|---|---|---|
| V0 | Verificação automática: nightly fixado por data (`nightly-2026-12-07`), `cargo xtask test` rodado na nuvem por quem implementa, resumo `target/soraos/report.txt`; depois CI no GitHub Actions | `cargo xtask test` verde na nuvem | próxima (depende do pacote do toolchain gerado no WSL) |
| W1 | Apps WASM compilados para nativo (AOT) na montagem da imagem: wasmtime/Cranelift no `xtask` → `.cwasm` na `sysimg`; wasmtime sem `std` no runtime de ring 3; wasmi só de reserva. **Plataforma pronta (W1, ADR-022): `W1 aot`, `W1 traps`.** W1b ✅: apps da imagem em `.cwasm` (`AOT load`, `AOT reject`, `AOT perf`). Plano B: wasmi + chamadas ao host, ou WASM→Rust | `AOT load`, `AOT reject`, `AOT perf` (cubo ≥ 10× mais rápido) | — |
| F1 | Sistema de arquivos à prova de queda de energia no `/data`: **adaptar o `vibe-fs`** do vibeOS (copy-on-write, superblocos alternados com checksum) e o teste de corte de energia dele; flush nos drivers (virtio-blk, AHCI, NVMe); FAT32 fica para resgate | `FS cow mount/rw/persist`, `FS powercut` (`cargo xtask fstest`) | — |
| H1 | Handles com direitos, **seguindo o modelo de objetos, direitos e sinais da `vibe-abi`**: objetos (`Process`, `Vmo`, `Channel`, `Display`, `InputQueue`, `Disk`, `Socket`, `Resource`), direitos que só diminuem, `object_wait_many` em sinais; capabilities viram handles; interfaces migram uma por vez | `OBJ handles`, `OBJ channel`, `OBJ wait`, `OBJ rights` | — |
| V1 | Testes ponta a ponta: QMP (captura de tela + mouse/teclado injetados), `cargo xtask e2e` | `E2E desktop`, `E2E terminal`, `E2E paint` | — |
| G1 | Compositor fora do kernel: processo em ring 3 (app WASM AOT; nativo se a W1 falhar) **com o `vibe-wm` (motor do compositor), o `vibe-gfx` (2D + TrueType) e o `vibe-proto` (protocolo)**; superfícies `Vmo` compartilhadas e damage; kernel só expõe `Display` e `InputQueue` | `GUI damage`, `GUI crash` + todos os `GUI`/`CONF`/`E2E` | — |

Depois da v3 (ordem a decidir): N1 (rede para apps: `Socket` + `wasi:sockets`, app `fetch`), HTTPS,
C8b (Venus, em pausa), Linux Edition L1–L5.

## Trilha A — ABI e apps
| Marco | Entrega | Status |
|---|---|---|
| A0 | `sora:app` + SDK + `hello` + conformance | ✅ |
| A1a | `surface` + `input` (ABI 0.2.0), SDK, `gradient`, conformance A1 no Linux | ✅ |
| A1b | `surface`/`input` no Core + compositor (`CONF a1`) | ✅ |
| A1c | WASI cli/clocks/random (`CONF a1c`, ADR-010) | ✅ |
| A2a | terminal + arquivos + utilitários (`CONF a2a`, ADR-011) | ✅ |
| A2b | `proc` + shell (`CONF a2b`, `SHELL script`, ADR-012) | ✅ |
| A2c | `read-key` + ANSI + editor (`CONF a2c`, `EDIT script`, ADR-013) | ✅ |
| A3a | `storage` somente leitura + MBR/GPT + app `disks` (`CONF a3a`, ADR-014) | ✅ |
| A3b | resgate FAT32 (com LFN) no app `rescue` (`FAT32 lfn`, `RESCUE fat32`) | ✅ |
| A3c | ext2/3/4 somente leitura (`sora-ext4`) no `rescue` (`EXT4 read`, `RESCUE ext4`) | ✅ |
| A3d | NTFS somente leitura (`sora-ntfs`) no `rescue` (`NTFS read`, `RESCUE ntfs`) | ✅ |
| A4a | `sora:ipc` (canais por handle) + `proc.spawn`/`proc.wait` (`CONF a4a`, ADR-015) | ✅ |
| A4b-1 | `sora:app/wm` (janelas, foco, área de trabalho) no Core e no Linux (`CONF a4b`, ADR-016) | ✅ |
| A4b-2 | app `desktop`: fundo, barra de tarefas, lançador; abre no boot interativo e no modo hardware (`DESKTOP app`) | ✅ |
| A5 | `sora:app/webgpu` (subconjunto do WebGPU, WGSL; ADR-017) + demo 3D `cube` (`CONF a5`, `GPU demo`) | ✅ |

## Trilha L — Linux Edition
| Fase | Entrega | Status |
|---|---|---|
| L0 | `sorad` (wasmtime) | ✅ |
| L1 | compositor Smithay + Vulkan | — |
| L2 | imagem própria RO | — |
| L3 | A/B assinado + dm-verity | — |
| L4 | WebGPU sobre Vulkan, hardware real | — |
| L5 | Flatpak/contêiner (opcional) | — |

## Trilha C — Core
| Fase | Entrega | Status |
|---|---|---|
| C0 | boot UEFI/BIOS, serial, gates, CI | ✅ |
| C1 | GDT/IDT, frames, paginação, heap, ACPI, APIC, PS/2, console fb | ✅ |
| C2 | timer calibrado, tarefas, preempção, work queue | ✅ |
| C3a | PCI, virtio blk/net/input, `sysimg` RO verificada | ✅ |
| C3b | VFS mínimo + FAT32 gravável | ✅ |
| C4 | wasmi + host da ABI (`CONF a0`) | ✅ |
| C5 | rede: virtio-net + smoltcp (DHCP, TCP) | ✅ |
| C5b | IRQs do virtio (disco e rede dormem até a interrupção) | ✅ |
| C5c | tarefas de app com pilha própria (apps fora da `kmain`) | ✅ |
| C5d-1 | ring 3: GDT de usuário, espaço por processo, syscalls `int 0x80`, isolamento de falhas | ✅ |
| C5d-2 | carregador ELF + runtime WASM como processo de usuário | ✅ |
| C5e | heap do kernel crescente + SMEP/SMAP | ✅ |
| C6 | compositor sw (`CONF a1`) | ✅ |
| C6b | mouse: `virtio-tablet`, cursor, foco/arrasto/fechar por clique, `input.wait`, app `paint` (`INPUT pointer`, `GUI cursor`, `CONF pointer`, `GUI pointer route`) | ✅ |
| C7 | GPU por software `libs/gpu`: naga (WGSL) + interpretador + rasterizador, no runtime de ring 3 (`GPU sw-triangle`) | ✅ |
| C8 | spike Venus → serviço de GPU. C8a: sonda (`cargo xtask venus-probe`: virtio-gpu 3D, capsets, contexto Venus) | C8a ✅ (WSL2: QEMU 10.2 + lavapipe; Windows nativo sem Venus) |
| C9 | `sysimg` v2 assinada (ed25519) + disco A/B com rollback (`UPD signature/slots/install`, `cargo xtask update-test` → `UPD rollback`; ADR-018) | ✅ |
| C9b | atualização pela rede: `http_get` no kernel, interface `sora:app/update` (capability `update`), app `update`; gates `UPD net`, `UPD app` (ADR-019) | ✅ |
| C10 | SMP, W^X, fuzzing, WASM em Ring 3, NVMe/AHCI/xHCI | parcial: WASM em ring 3 ✅ (C5d-2), AHCI/NVMe/xHCI ✅ somente leitura (C10a–c); SMP ✅ (C10e), W^X ✅ (C10d), fuzzing (C10f) implementado |
| C10d | W^X: NXE + WP, NX em tudo o que é gravável (kernel e processos), ELF com `PF_X` respeitado (`MM wx`, `USER wx`) | ✅ |
| C10e-1 | SMP: acordar as APs (trampolim 16→32→64 bits, GDT/TSS/LAPIC por CPU), paradas em `hlt` (`SMP boot`) | ✅ |
| C10e-2 | escalonador por CPU: tarefas e apps rodando nas APs (`SMP sched`, `SMP apps`) | ✅ |
| C10f | fuzzing dos parsers (FAT32, ext4, NTFS, partições, manifesto, sysimg, ELF, wire, IPC…) — `fuzz/`, `cargo xtask fuzz` | ✅ |
| C10a | AHCI/SATA somente leitura + camada de blocos; disco de resgate do QEMU passa a ser SATA (`AHCI init`, `AHCI identify`, `AHCI read`) | ✅ |
| C10b | NVMe somente leitura; disco de conformance do QEMU passa a ser NVMe (`NVME init`, `NVME identify`, `NVME read`) | ✅ |
| C10c-1 | USB: controladora xHCI + enumeração; pendrive de teste no QEMU (`XHCI init`, `USB enum`) | ✅ |
| C10c-2 | USB mass storage: bulk-only + SCSI (`READ(10)`), na camada de blocos (`USB storage`, `USB read`) | ✅ |
| C11a | Boot em PC de verdade: sysimg no ramdisk, modo hardware sem gates, `/data` na memória, perfil `hw` no QEMU (`FS sysimg ramdisk`, `kernel/gates-hw.txt`) | ✅ |
| C11b | Teclado USB (HID boot protocol), repetição no `inputd`; tecla de verdade pelo monitor do QEMU (`USB keyboard`, `HW usb keyboard`) | ✅ |
| C11c | Hubs USB 2/1.1 (teclados/pendrives atrás de hub); teclado do QEMU atrás de um `usb-hub` (`USB hub`) | ✅ |

Ordem sugerida: C2 → (A1 + L1) → C3 → C4 (prova da tese: mesmo `hello` no Core).
