# AGENTS.md — guia para agentes (humanos ou IA) no SORAOS

> **Leia primeiro:** `docs/STATUS.md` (onde estamos, próximo passo). Só abra
> outros docs se a tarefa tocar aquela área. Ao terminar, atualize
> `docs/STATUS.md` e `CHANGELOG.md`.

## O projeto em 5 linhas
- SORAOS é um SO **WASM-native**: toda aplicação é um componente WebAssembly.
- **O produto é a ABI de apps** (`wit/`), não o kernel.
- Duas edições rodam os mesmos `.wasm`: **Linux Edition** (`linux/`, uso real)
  e **Core** (`core/`, kernel próprio em Rust `no_std`, resgate).
- Apps usam WebGPU (`wasi:webgpu`), nunca Vulkan direto. Vulkan é só backend.
- Fora do escopo: navegador Servo, compatibilidade com binários Linux.

## Regras de ouro (não negociáveis)
1. Nenhum app depende de nada fora de `wit/`. Interface nova = WIT versionado
   + app em `conformance/` + implementação nas **duas** edições.
2. Nada entra numa edição se quebrar a conformance da outra.
3. Core: **só entra o que roda no boot padrão e tem gate** em `core/gates.txt`.
   Módulo sem uso é apagado, não comentado. Nada de stub "para depois".
4. Um subsistema por vez, portado à mão e entendido. Nunca copiar em bloco de
   MOROS/KPIO/KnoxOS (ver `docs/references.md`). Manter cabeçalhos de licença.
   Exceção (ADR-021): **bibliotecas puras do vibeOS** (sem syscalls, sem dependências)
   podem entrar inteiras, com os testes delas, em `vendor/vibeos/<nome>`, mantendo o
   `LICENSE` (MIT) e registrando a origem e cada mudança local no `README.md` da pasta.
   Kernel, drivers e programas do vibeOS: só leitura e porte à mão.
5. `// SAFETY:` em todo `unsafe`. Laços de espera em hardware sempre com limite.
6. Sem percentuais de prontidão. Status = gates + conformance verdes.
7. Decisão grande → ADR em `docs/adr/README.md`.
8. Nada é entregue sem `cargo xtask test` verde **rodado por quem implementou**, com o resumo
   (`target/soraos/report.txt`) anexado (plano v3, ADR-020).
9. Bibliotecas puras (formatos, protocolos, sistema de arquivos, parsers) não fazem syscalls e têm
   testes no host.
10. Código novo não espera por tick em laço: espera em sinais ou interrupções (a partir da H1).
    Autoridade só por handle com direitos (a partir da H1).
11. Código nativo (`.cwasm`) só de dentro da `sysimg` assinada (a partir da W1).

## Mapa do repositório
| Caminho | O quê | Doc |
|---|---|---|
| `wit/sora-app/` | ABI `sora:app` (WIT) | `docs/abi.md` |
| `host-common/` | manifesto + capabilities, `no_std` (usado pelas 2 edições) | `docs/abi.md` |
| `sdk/sora-sdk/` | SDK Rust para apps | `docs/abi.md` |
| `apps/` | apps (`wasm32-unknown-unknown` → componente) | `docs/abi.md` |
| `conformance/` | apps de teste da ABI | `docs/testing.md` |
| `linux/sorad/` | runtime Linux Edition (wasmtime) | `docs/linux-edition.md` |
| `core/kernel/` | kernel Core | `docs/kernel.md`, `docs/drivers.md`, `docs/network.md` |
| `core/gates.txt` | gates esperados no boot | `docs/testing.md` |
| `core/rootfs/` | conteúdo da `sysimg` | `docs/storage.md` |
| `core/fat32/` | FAT32 `no_std` (kernel + xtask), testado no host | `docs/storage.md` |
| `core/appvm/` | runtime de apps do Core (wasmi + ABI canônica + `wire`), testado no host | `docs/abi.md` |
| `core/appvm-user/` | o runtime como processo de ring 3 (ELF PIE, `/sys/bin/appvm`) | `docs/kernel.md` |
| `core/sysimg/` | formato da sysimg v2 (assinada) e boot A/B (`sora-sysimg`), kernel + xtask | `docs/storage.md` (ADR-018) |
| `core/keys/` | chave de teste da sysimg (e como usar uma de release) | `core/keys/README.md` |
| `core/gpu/` | GPU por software (`sora-gpu`): WGSL via naga, interpretador, rasterizador — usada pelo `appvm` e pelo `sorad` | `docs/abi.md` (ADR-017) |
| `fuzz/` | fuzzing dos parsers (`sora-fuzz`) | `docs/testing.md` |
| `xtask/` | build, imagens, QEMU, gates, apps | `docs/testing.md` |
| `docs/` | arquitetura, roadmap, ADRs, status | `docs/architecture.md` |

## Comandos
```sh
cargo test -p sora-host-common -p sorad -p xtask -p sora-fat32 -p sora-appvm   # unit + conformance (2 edições) + sysimg + FAT32
cargo test -p sora-ext4 -p sora-ntfs -p sora-parts -p sora-fuzz -p sora-gpu     # resgate + fuzzing curto + GPU de software
cargo xtask run-app cube -- 5 --frames target/frames   # demo 3D (WebGPU/WGSL) na Linux Edition, quadros em PPM
cargo xtask fuzz all 20000                # fuzzing longo dos parsers (C10f); achado = linha de reprodução
cargo xtask update-test                   # C9: 11 boots sobre um disco A/B (atualização, recusas, rollback)
cargo xtask venus-probe                   # C8a: o QEMU desta máquina dá Venus? (no WSL2; abre janela)
# C9b: nos gates, o xtask serve target/soraos/updsrv em 127.0.0.1:47124 (UPD net/UPD app);
# no Core: `update` (estado) e `update http://servidor/sysimg.img` (instala no slot inativo)
cargo xtask run-app hello                 # app de exemplo no sorad
cargo xtask run-app sysinfo -- a b        # WASI: args, relógios, aleatório
cargo xtask run-app put -- nota.txt ola     # utilitários: echo cat ls put rm mkdir hexdump (--home DIR antes do --)
cargo xtask run-app shell                 # shell na Linux Edition (compila todos os apps)
cargo xtask run-app disks --disk X.img    # discos/partições de uma imagem (somente leitura)
cargo xtask run-app rescue --disk target\soraos\resc.img -- ls resc 2   # arquivos de partição FAT32/ext4/NTFS (ls/cat/cp)
cargo xtask gates all                     # Core: boot UEFI+BIOS no QEMU + gates
cargo xtask qemu uefi                     # Core com janela; depois dos gates abre o shell (sair = desliga)
cargo xtask hw                            # Core como num PC comum (sem virtio, /sys do ramdisk) — ver docs/hardware.md
cargo xtask gates hw                      # o mesmo, verificado por core/gates-hw.txt
cargo xtask test                          # tudo
```
Toolchain: nightly (via `rust-toolchain.toml`), alvos `x86_64-unknown-none` e
`wasm32-unknown-unknown`. QEMU necessário para o Core.

## Convenções
- Documentação, comentários e mensagens ao usuário: **português**.
  Identificadores de código: inglês.
- Commits: `<área>: <o quê>` (ex.: `core/mm: alocador de frames por bitmap`).
- Lógica do Core que não depende de hardware (FS, parsers) vai em crate `no_std`
  separado e testável no host (ex.: `core/fat32`).
- Crates do kernel: preferir poucas dependências; `x86_64` **sem** a feature
  `nightly` (quebra em Rust recente), com `instructions` + `abi_x86_interrupt`.

## Definição de pronto (por mudança)
- [ ] `cargo xtask test` verde (ou, no mínimo, os testes da área tocada).
- [ ] Gate/conformance novo para o comportamento novo.
- [ ] `docs/STATUS.md` e `CHANGELOG.md` atualizados; doc da área, se mudou.
