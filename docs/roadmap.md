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

Depois da v3: o **Plano v4** abaixo (a antiga N1 virou a U4 e o HTTPS a U5), C8b (Venus, em pausa) e a Linux
Edition L1–L5.

## Plano v4 (dez/2026) — userland, utilitários e bibliotecas

Depois da v3. Duas trilhas novas: **U** (programas) e **B** (bibliotecas). Os programas seguem a tese do projeto:
**todo programa é um componente WASM** (`apps/<nome>/` + `app.toml`, AOT na sysimg, mesma conformance nas duas
edições). A única exceção é o `init`, que é processo nativo de ring 3 da sysimg assinada, como o `compd` (regra 8).
Bibliotecas novas são `no_std` + `alloc`, puras (sem syscalls) e testadas no host, em `libs/<nome>/`; parsers de
entrada externa entram no `fuzz/`.

### Decisões a registrar (ADR-028 em diante)
| # | Decisão | Recomendação |
|---|---|---|
| D1 | E/S de linha de comando: entrada, saída e erro como fluxos de bytes, pipes entre programas, código de saída numérico | adotar `wasi:cli/stdin`, `stdout`, `stderr` + `wasi:io/streams`; no Core os fluxos são canais do IPC; o `sorad` ganha quase de graça pelo `wasmtime-wasi` |
| D2 | Arquivos para programas de linha de comando: diretórios, `stat` (tipo, tamanho, mtime), leitura e escrita por deslocamento sem regravar o arquivo, diretório de trabalho | subconjunto de `wasi:filesystem` sobre a árvore do `sysinfo` (`/sys` RO, `/data/home` RW), mantendo `sora:app/fs` para os apps atuais; com D1 + D2 os apps podem usar o alvo `wasm32-wasip2` e a `std` do Rust |
| D3 | Um componente por ferramenta ou um binário multichamada | um por ferramenta, com as libs em comum; medir tamanho da sysimg e tempo de AOT na U1 e juntar num `box` só se passar do limite |
| D4 | Rede para apps | `wasi:sockets` (TCP, UDP, `ip-name-lookup`) com a capability `net`; interface própria `sora:app/net` para o que o WASI não tem (estado da interface, configuração com a capability `net-admin`, eco ICMP do `ping`) |
| D5 | Criptografia e TLS | TLS 1.3 só como cliente, no espaço do usuário (lib dentro do app); escolher entre `rustls` (`no_std` + provedor próprio) e implementação própria no estilo do `vibe-tls`; raízes geradas pelo `xtask` a partir do bundle do host, nunca commitadas |
| D6 | Aleatório | o kernel **falha fechado** para criptografia: sem RDRAND/RDSEED nem virtio-rng, `random` dá erro (hoje cai para TSC/RTC, fraco); driver virtio-rng |
| D7 | Segredos (chave da API do `agent`, chaves do `sshd`) | cofre no kernel em `/data/.secrets`, inalcançável por caminho; interface `sora:app/secret` com capability própria (modelo do vibeOS) |
| D8 | `fdt` | fora do escopo: o Core é x86_64 e descobre hardware por ACPI; só entra se surgir uma porta ARM |
| D9 | `web` | navegador simples (HTML + imagens básicas, sem JS); não reabre o Servo, que continua fora do escopo |

### Fases da trilha U
| Fase | Entrega | Bibliotecas | Gates | Situação |
|---|---|---|---|---|
| U0 | ABI de linha de comando (D1, D2): fluxos, pipes, código de saída, diretório de trabalho, arquivos por deslocamento, `proc.spawn` com E/S; conformance nas duas edições | `abi`, `rt`, `fs` | `CONF u0` (fluxos, pipe, saída, arquivo por deslocamento), `CLI pipe`, `PERF pipe` | parcial: U0a–U0d ✅, cwd herdado ✅, `rename-at` de pastas e mtime ✅ (falta U0e: `/sys` somente leitura e escrita por deslocamento) |
| U1 | `sh` (reescreve `apps/shell`: parser em árvore, pipes, redirecionamentos, `if`/`for`/`while`/`case`, funções, `$(...)`), `terminal` (app de janela com grade, rolagem e ANSI) e utilitários de texto: `true`, `false`, `env`, `head`, `tail`, `wc`, `cut`, `tr`, `uniq`, `sort`, `find`, `grep`, `cksum` | `term`, `text` (regex linear) | `SH script`, `SH pipe`, `TERM app`, `CLI text` (roteiro com saída esperada) | — |
| U2 ✅ | `sed`, `diff` (unificado), `patch` (atômico por arquivo) | `text` (diff, patch, capturas na regex) | `CLI sed`, `CLI diff-patch` | — |
| U3 ✅ | `gzip`, `gunzip`, `zcat`, `tar` (ustar/pax/GNU, `-z`), `unzip` (stored/deflate, zip64); extração segura (sem `..`, sem caminhos absolutos, sem links, arquivo temporário + rename) | `flate`, `archive` | `ARC gzip`, `ARC tar`, `ARC unzip`, `ARC unsafe` + fuzz | — |
| U4 | Rede para apps (D4; era a N1): `Socket` no kernel, smoltcp por processo, configuração em `/data/etc/net.conf`; `ping`, `host`, `ifconfig`, `nc`, `curl` e `wget` em `http://` | `net`, `http`, `json` | `NET sock tcp`, `NET sock udp`, `CLI ping`, `CLI host`, `CLI nc`, `CLI curl` (servidores de teste no `xtask`) | U4a ✅ (ABI, ADR-032), U4b ✅ (sockets no Core), U4c ✅ (`net.conf` adiado) |
| U5 | HTTPS (D5, D6): virtio-rng, aleatório que falha fechado, raízes em `/etc/ssl/roots.bin`; `curl`/`wget` em `https://` | `crypto`, `tls` | `RNG closed`, `RNG virtio`, `TLS ok`, `TLS reject` (servidor HTTPS do `xtask` com CA própria) + fuzz de X.509 | U5a ✅ (aleatório que falha fechado, virtio-rng), U5b ✅ (`libs/tls`, ADR-033), U5c ✅ (`https://`, gates `TLS ok`/`TLS reject`) — **U5 completa** |
| U6 | Serviços e acesso remoto: `init` (gerente de serviços nativo: inicia e reinicia `compd` e `sshd`, recarrega por canal com capability), cofre de segredos (D7), `sshd` (só chave pública ed25519, uma suíte, pty pelo `term`), página Acesso remoto em Configurações | `ssh`, `crypto`, `term` | `INIT services`, `SECRET store`, `SSH login` e `SSH reject` (OpenSSH do host pelo `xtask`) | — |
| CI1 | CI/CD no GitHub (mapeado, não iniciado): workflow de Actions que a cada tag compila, roda `cargo xtask gates uefi` e os testes de host, gera a sysimg e **assina com a chave de release**, e publica o índice `os-<canal>` e os arquivos (kernel, bootloader, boot.json, sysimg) no GitHub Pages ou Releases. O `update` e o `install` de uma máquina já instalada apontam para essa URL (troca do slot B, com rollback). Pontos a decidir: onde fica a chave privada (assinar local e o CI só publicar, ou secret do GitHub), Pages (serve direto) × Releases (redireciona; conferir se o cliente HTTP segue), tempo do gate no runner (~10 min, precisa de QEMU e OVMF via apt) | C9, I6, I5 | `UPD channel`, `UPD https` na pipeline | ⏳ ideia |
| U7 | Apps de janela novos: `about` (versão, geração da sysimg, hardware), `widgets` (galeria do toolkit), `gfxdemo` (2D + GPU, junta as demos atuais), `tests` (executor de testes dentro do sistema), `web` (D9), `agent` (cliente de LLM: conversa, ferramentas, chave no cofre) | `ui`, `app`, `gfx`, `html`, `http`, `tls`, `json`, `agent` | `APP about`, `APP widgets`, `APP gfxdemo`, `TESTS run`, `APP web`, `APP agent` (servidor falso no `xtask`) | — |
| U8 | Melhorias nos apps existentes (em paralelo, a qualquer momento): `monitor` (encerrar processo, pede `proc.kill`), `editor` (fonte monoespaçada, seleção, abrir pelo `files`), `files` (copiar, mover, apagar, abrir com), `settings` (Rede, Acesso remoto, escala da interface), `calc` (histórico, modo científico), `compositor` (redimensionar, maximizar, `wm_focus` real, escala da interface) | `ui`, `wm`, `gfx`, `app` | gates `APP` existentes ampliados + `GUI resize` | — |

Ordem: **U0 → U1 → U2**; **U3** e **U4** podem andar em paralelo depois da U1; **U5 → U6** depois da U4; **U7**:
`about`, `widgets`, `gfxdemo` e `tests` podem vir antes (não dependem da U0), `web` depois da U5 e `agent`
depois da U6. Os utilitários `cat`, `echo`, `ls`, `mkdir`, `rm`, `hexdump`, `put` e `edit` que já existem migram para
os fluxos da U0 na própria U1.

### Programas (o que já existe e o que é novo)
| Programa | Tipo | Fase | Situação |
|---|---|---|---|
| `true`, `false`, `env`, `head`, `tail`, `wc`, `cut`, `tr`, `uniq`, `sort`, `find`, `grep`, `cksum` | linha de comando | U1 | novo |
| `sh` | linha de comando | U1 | reescrever `apps/shell` |
| `terminal` | janela | U1 | novo (hoje a grade é do kernel/compositor) |
| `sed`, `diff`, `patch` | linha de comando | U2 | novo |
| `gzip`, `gunzip`, `zcat`, `tar`, `unzip` | linha de comando | U3 | novo |
| `ping`, `host`, `ifconfig`, `nc`, `curl`, `wget` | linha de comando | U4/U5 | novo |
| `init` | serviço nativo (ring 3) | U6 | novo |
| `sshd` | serviço WASM | U6 | novo |
| `about`, `widgets`, `gfxdemo`, `tests`, `web`, `agent` | janela | U7 | novo (`gfxdemo` junta `cube`/`degrade`/`gradient`) |
| `monitor`, `editor`, `files`, `settings`, `calc`, `compositor` | janela / ring 3 | U8 | melhorar |

### Trilha B — bibliotecas
| Biblioteca | Onde | Para quê | Fase |
|---|---|---|---|
| `abi` | `libs/abi` (novo) | números de syscall, structs e códigos de erro num só lugar, usados pelo kernel e por `user/*` (hoje duplicados em `process/syscall.rs` e `user/appvm/src/sys.rs`) | U0 |
| `rt` | `libs/sdk` (crescer) | runtime dos apps: fluxos, arquivos por deslocamento, env, processos com E/S, sockets, segredos; com D1/D2, camada fina sobre a `std` do `wasm32-wasip2` | U0, U4, U6 |
| `fs` | `vendor/vibeos/fs` + `host-common::fs` | diretórios, `stat`/mtime, escrita por deslocamento sem regravar, rename atômico entre pastas | U0 |
| `term` | `libs/term` (novo) | parser VT/ANSI, grade com rolagem e atributos, tamanho da janela, Ctrl-C; usado pelo `terminal`, pelo `sh` e pelo pty do `sshd` | U1 |
| `text` | `libs/text` (novo) | regex linear (sem retrocesso, mais à esquerda e mais longo), diff, utilitários UTF-8; base de `grep`/`sed`/`diff`/`patch` e da busca do `editor` | U1, U2 |
| `flate` | `libs/flate` (novo) | inflate/deflate, gzip, CRC32 (o de `libs/parts` passa a vir daqui) | U3 |
| `archive` | `libs/archive` (novo) | tar (ustar/pax/GNU) e zip (zip64), com as regras de extração segura | U3 |
| `net` | `libs/net` (novo) | resolvedor DNS, `/etc/hosts`, endereços, formato de `net.conf` | U4 |
| `http` | `libs/http` (sai de `host-common::http`) | cliente HTTP/1.1: URL, cabeçalhos, chunked, redirecionamentos (sem levar credenciais a outro host), keep-alive; o `update` do kernel continua usando | U4 |
| `json` | `libs/json` (novo) | leitura e escrita de JSON `no_std`, com limites de profundidade e tamanho | U4 |
| `crypto` | `libs/crypto` (novo) | SHA-2, HMAC, HKDF, ChaCha20-Poly1305, AES-GCM, x25519, ed25519, verificação ECDSA P-256/P-384 e RSA, CSPRNG; preferir crates RustCrypto `no_std` auditados, embrulhados (a `sysimg` já usa `sha2` e `ed25519-compact`) | U5 |
| `tls` | `libs/tls` (novo) | cliente TLS 1.3 e validação X.509 (D5) | U5 |
| `ssh` | `libs/ssh` (novo) | servidor SSH puro: `curve25519-sha256`, `ssh-ed25519`, `chacha20-poly1305@openssh.com`, KEX estrito, `authorized_keys`; documento de ameaças junto | U6 |
| `html` | `libs/html` (novo) | tokenizador HTML, árvore simplificada e layout de texto/links/imagens para o `web` | U7 |
| `agent` | `libs/agent` (novo) | cliente da API do agente: mensagens, ferramentas, streaming (SSE) sobre `http` + `tls` + `json` | U7 |
| `app` | `libs/appkit` | widgets, fonte monoespaçada, seleção de texto, escala da interface | U7, U8 |
| `ui` | `libs/ui` + `vendor/vibeos/ui` | juntar os dois toolkits em um só (hoje há dois) | U8 |
| `wm` | `vendor/vibeos/wm` | redimensionar, maximizar, foco por API, layouts de teclado | U8 |
| `gfx` | `vendor/vibeos/gfx` | escala da interface (100–200 %), fonte monoespaçada | U8 |
| `proto` | `vendor/vibeos/proto` | decidir entre manter o protocolo próprio do `compd` (`bridge.rs`) e adotar o `vibe-proto` inteiro | U8 |
| `fdt` | — | fora do escopo (D8) | — |

Cada interface nova da ABI segue a regra 1 (WIT, `host-common`, `appvm`, `sorad`, SDK, conformance nas duas
edições, ADR). A ABI segue aditiva em 0.2.x enquanto nada for removido.

## Trilha I — identidade, instalação e pacotes (proposta, jan/2027)

Nascida do pedido de uma identidade visual própria, animação de boot, instalador com escolhas prévias, pacotes fora do core e atualização "como o Linux".
**Nada aqui está implementado; as fases abaixo são propostas e dependem das decisões marcadas.** Reaproveita C9/C9b (A/B assinado, `sora:app/update`), U4/U5 (rede e HTTPS) e a U8 (fusão dos toolkits, `monitor`).

| Fase | Entrega | Depende de | Gates (propostos) | Situação |
|---|---|---|---|---|
| I0 | `proc.kill` (filho) e `proc.kill-pid` (qualquer app do Core, capability `proc-admin`), ADR-035; as métricas de CPU/memória já existiam em `sysinfo.procs` | U0 | `CONF i0` nas duas edições | ✅ |
| I1 | Tema do SoraOS (ADR-034): tokens de paleta, raios, espaços e escala de texto em `libs/ui` ("azul-noite" escuro e "alvorada" claro); aplicados no papel de parede, lançador e barra do `apps/desktop` e, pelo `Theme`, em todos os apps do `appkit`. Pendente: moldura das janelas (`libs/compositor`/`kernel/src/gui.rs`) e a fusão U8 | U8 (fusão dos toolkits) | `E2E desktop` com captura do tema | parcial ✅ |
| I2 | Animação de boot no framebuffer do kernel: crate `libs/splash` (desenho puro, testado no host) + `kernel/src/splash.rs`; ~1,5 s no modo hardware, sem pausas nos gates ✅ | C11a | `BOOT splash` (termina e devolve o framebuffer) | ✅ |
| I3 | ✅ 2026-12-15 (escopo reduzido). Já existiam layouts US/ABNT2 com teclas mortas, fuso fixo, relógio 24 h, Configurações e `/data/settings.cfg`. Entregue: camada AltGr do ABNT2 (° ¹ ² ³ £ ¢ ¬ ª º § € / ?), preferência `language` (pt-BR, en) com nomes de dias e meses (`host_common::i18n`), página Idioma em Configurações, comando `date` (`-u`, `+FORMATO`). Fora do escopo: tradução dos demais textos, mais layouts, fusos nomeados | S1 | `KBD altgr`, `SET language`, `CLI date` | ✅ (só nuvem) |
| I4 | Pacotes: `sora:app/pkg` + app `pkg`; componente WASM + `app.toml` + assinatura ed25519 por pacote; índice assinado por HTTPS; instala em `/data/apps`; wasmi (AOT no dispositivo fica para decisão futura) | U5, I0 | `PKG install`, `PKG signature`, `PKG run` | I4a ✅ 2026-12-15 (formato, `libs/pkg`, ADR-036 proposto); I4b ✅ 2026-12-15 (`sora:app/pkg`, ADR-037, gates `CONF p1`, `PKG install`, `PKG signature`, `PKG run`); I4c ✅ 2026-12-15 (comando `pkg`, gate `CLI pkg`). Pendente: `pkg upgrade`, `https://` num repositório de verdade e portar um `btop`/`htop` |
| I5 | Instalador do Core: app `installer` (idioma, teclado, fuso, disco), grava os slots A/B (C9), cria o `SORADATA` e `/data/etc/locale.conf` | C9, I3 | `INSTALL write`, `INSTALL boot` | I5a ✅ 2026-12-15 (layout e GPT, ADR-039 proposto); I5b ✅ 2026-12-15 (FAT32 com nomes longos); I5c ✅ 2026-12-15 (escrita em disco para apps: `storage.write` + `disk-write` + trava); I5d ✅ 2026-12-15 (escrita NVMe/SATA); I5e ✅ 2026-12-15 (o kernel acha o volume A/B na GPT); I5f-1 ✅ (`/data` na partição); I5f-2 ✅ (biblioteca `sora-install`); I5f-3 ✅ (app `install` pela rede, gate `INSTALL write`); I5f-4 ✅ (`xtask install-test`, gate `INSTALL boot`: boot UEFI só do disco instalado). I5g ✅ (app `installer` com tela, gate `INSTALL gui`). Falta só um teste em PC real. Fases:  I5e boot do kernel pelo layout instalado; I5f app `installer` + gates |
| I6 | Atualização: `https://` no `update`, canais (stable/testing) com índice assinado, `pkg upgrade` ✅ (ADR-038); página em Configurações, aviso na barra e agendamento seguem pendentes (precisam do `init`, U6) | C9b, U5 |

Decisões abertas (a confirmar): tema sem trocar libs vendored (recomendado); animação no kernel; instalador só no Core no MVP; pacotes em wasmi sem dependências; idioma só com catálogo mínimo.
Fora do roadmap até decidir: instalador e pacotes na Linux Edition (dependem de L2/L3).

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
