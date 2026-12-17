# Changelog

Formato: mais recente primeiro. Cada entrada cita a fase/marco do roadmap.

## 2026-12-17 — `sora-crypto`, `sora-http` e `sora-abi` (ADR-043)

- `libs/crypto` (`sora-crypto`) e `libs/http` (`sora-http`) vêm do vibeOS, sem mudança de código: crypto `no_std` sem `alloc` (SHA-2, HMAC, HKDF, ChaCha20-Poly1305, AES-GCM, X25519, Ed25519, verificação ECDSA P-256/P-384 e RSA, CSPRNG) e http com URL, DNS, `net.conf`, cliente HTTP/1.1, push e SSE. Só com testes no host por enquanto (ainda não ligados a nada no Core nem em app). Vieram os vetores pequenos (RFCs, Wycheproof de hash/MAC/KDF/ChaCha/X25519/Ed25519, speccheck); os grandes (NIST CAVP, AES-GCM/ECDSA/RSA, ~28 MB) ficaram no vibeOS.
- `libs/abi` (`sora-abi`), escrito para o x86_64: números das 84 syscalls, erros, direitos de handle e limites. O kernel e o `user/appvm` passam a usar essas constantes (fonte única). Novo gate `ABI table` (206 gates).
- `libs/tls` continua o cliente TLS 1.3 sobre rustls (ADR-033); o `sora-tls` do vibeOS não entrou.
- Verificado na nuvem: `gates uefi` 206/206, `gates hw` 10/10, `cargo test` de `sora-abi`, `sora-crypto` e `sora-http`, clippy limpo. Máquina do usuário: pendente.

## 2026-12-17 — `$((..))` e heredocs no sh

- `sh`: aritmética inteira `$((..))` (`+ - * / %`, comparações, `&& || !`, `& | ^ ~ << >>`, parênteses, variáveis sem `$`, `0x`/octal; divisão por zero vira mensagem e `0`) e heredocs `<<`, `<<-` (tira tabs) e `<<'FIM'` (sem expansão). Corpo com `$var`, `$(..)` e `$((..))` expandidos; vários heredocs por linha; no terminal o `sh` pede mais linhas até o delimitador. `<<<` (here-string) segue sem suporte e dá erro de sintaxe. Vale também na Linux Edition (mesma `libs/sh`).
- Novo gate `SH expand` (205 gates). Verificado na nuvem: `gates uefi` 205/205, `gates hw` 10/10, `cargo test -p sora-sh` (aritmética, heredocs, parser), conformance U1 da Linux Edition (14). Máquina do usuário: pendente.

## 2026-12-17 — `poweroff` e a capability `power` (ADR-042)

- App `poweroff`: capability nova `power` + interface WIT `power.off` + syscall 83. O kernel levanta o mesmo pedido do menu "Desligar". Só o app `poweroff` a tem (`libs/pkg` a proíbe em pacotes); na Linux Edition devolve "a Linux Edition não desliga o computador". `ajuda` lista o comando.
- Novo gate `POWER off` (204 gates; modo de teste que conta o pedido sem desligar o QEMU). Verificado na nuvem: `gates uefi` 204/204, `gates hw` 10/10, conformance U1 da Linux Edition (14, `--test-threads=1`), testes de `sora-host-common`, `sora-pkg` e `sora-appvm`. Máquina do usuário: pendente.

## 2026-12-16 — ps, mem, uptime e uname

- Apps novos `ps`, `mem` e `uptime` (capability `sysinfo`, ABI inalterada) e `uname [-a|-s|-n|-r|-v|-m]` embutido no `sh`. `ps` lista PID, estado, CPU e memória; `mem` mostra total/usado/livre; `uptime` o tempo ligado e as CPUs. `ajuda` atualizada. `poweroff` **não** foi feito: não há função de desligar na ABI dos apps (hoje só o menu do desktop desliga), então pede capability e função novas.
- Novo gate `SH sys` (203 gates). Verificado na nuvem: `gates uefi` 203/203 e conformance U1 da Linux Edition (13). Máquina do usuário: pendente.

## 2026-12-16 — Comandos pequenos no sh: seq, printf, basename, dirname, clear, touch, cp, mv, rmdir, tee, mktemp, sleep

- Embutidos no interpretador (`libs/sh/src/extra.rs`), sem um app WASM cada (imagem e boot não crescem). Novos métodos opcionais no `Host` do sh: `remove`, `mkdir`, `sleep_ms`, `now_ms`. `mv` copia e apaga a origem (o `fs::rename` do SDK exige a capability `sysinfo`, que o sh não tem). `cp -r` copia pastas; `printf` aceita `%s %d %i %u %x %X %o %c %b %%`, largura, `-`, `0`, `.N` e escapes.
- `ajuda` lista os comandos novos. Novo gate `SH tools` (202 gates). Verificado na nuvem: testes de `sora-sh` (16), `gates uefi` 202/202, conformance U1 da Linux Edition (13, com `--test-threads=1`; em paralelo os testes se atropelam no mesmo diretório, problema que já existia). Máquina do usuário: pendente.

## 2026-12-16 — Sem shell aberto no fim do boot

- Boot de hardware (`hw.rs`, o `desktop` e o PC real): também não abre mais o shell; só `gui::start` e fica ocioso (a primeira correção só cobria o boot interativo dos gates). Verificado na nuvem: `gates hw` 10/10, `perf` primeiro quadro 1279 ms. Máquina do usuário: pendente.
- `shell_session` (boot interativo/`desktop`) só sobe o desktop (`gui::start`); não abre mais a janela do shell. Os terminais abrem pelo lançador. Verificado na nuvem: kernel compila (clippy); gates não reexecutados (o caminho só roda no boot interativo). Máquina do usuário: pendente.

## 2026-12-16 — Redimensionar janelas, rolagem no terminal, menu "Other apps", `ajuda` do vibeOS (ADR-041)

- Redimensionar: `Event::Configure` → `FromComp::Resize` → evento `resize` no app → `surface.resize` (syscall 82) → buffers novos no compositor. O terminal refaz a grade (linhas/colunas) e mantém o prompt visível. Só o `terminal` é redimensionável por ora; os outros apps têm layout fixo e perdem o botão de maximizar.
- Terminal: PageUp/PageDown (uma página), Shift+Home/End, roda do mouse (≈3 linhas por clique) e barra de rolagem fina. Roda: virtio-input `REL_WHEEL`/`BTN_GEAR_*` → evento `scroll`.
- Lançador: primeira página só com Terminal, Arquivos, Editor, Calculadora, Monitor e Configurações, mais o ícone "Other apps" (Paint, Gradiente, Cubo 3D, Discos, Sistema, Notas, Fotos, Relógio, Instalador); a busca procura em todos. Esc/Voltar retornam à primeira página.
- `ajuda`: mesmo formato do vibeOS (Arquivos/Programas/Sistema/Shell/Sintaxe), em português, só com comandos que existem.
- Novo gate `TERM resize` (201 gates). Verificado na nuvem: `gates uefi` 201/201, `gates hw` 10/10, testes de host (`sora-wm`, `sora-compositor`, `sora-appvm`, `sorad`, `sora-host-common`, `sora-term`, appkit). Máquina do usuário: pendente.

## 2026-12-16 — Gates estáveis no Windows (calc, terminal, porta fechada)

- Os gates partem sempre das preferências padrão (`selftest`: após montar `/data`, `settings::set` de tema/layout/fuso/relógio/idioma). O disco de dados persiste entre execuções, e uma execução interrompida no gate de Configurações deixava `layout=br-abnt2` salvo: `/` virava `0` na calculadora e `|`/`;` viravam `}`/`ç` no terminal (`APP calc`, `TERM app`).
- `NET sock tcp`: o xtask avisa o kernel que o host é Windows (`fw_cfg opt/soraos/host`); nesse host a porta fechada pode devolver "tempo esgotado" (o slirp não repassa o RST) e o gate aceita. Em Linux continua exigindo "conexão recusada". Hipótese ainda **não confirmada** no Windows.
- Verificado na nuvem: `cargo xtask gates uefi` 200/200 em 116 s. No Windows: pendente.

## 2026-12-16 — Animação de boot em paralelo (primeiro quadro 1659 → 1297 ms)

- A animação toca numa tarefa (`splash::start`) enquanto o boot sonda PCI, virtio, AHCI, NVMe e xHCI; `splash::wait` a espera antes do desktop e devolve a tela ao console. Enquanto ela toca, o console fica calado na tela (`fb::set_quiet`); a serial segue. Gates 200/200 e `gates hw` 10/10 (UEFI e BIOS) na nuvem.

## 2026-12-16 — Boot real mais rápido (primeiro quadro 2586 → 1659 ms)

- Boot de uso real (`Boot::Hardware`, PC ou `xtask desktop`): sem os testes de sono/preempção/fila de trabalho (`c2_fast`) e de tarefas nas APs (`smp_fast`); as CPUs extras sobem do mesmo jeito. O boot de verificação (gates, `hwcheck`) segue completo.
- Animação de boot: quadros de 25 ms para 10 ms (1,5 s → 0,6 s). Para voltar, `FRAME_NS` em `kernel/src/splash.rs`.
- Restam: animação 630 ms, `xhci` 235 ms, primeiro quadro do compositor 521 ms. Gates 200/200 (125 s) e `gates hw` 10/10 (UEFI e BIOS) na nuvem.

## 2026-12-16 — Gates de instalação desativados e linha do tempo do boot

- Gates `INSTALL write` e `INSTALL gui` desativados a pedido (chamadas comentadas em `kernel/src/main.rs`, linhas removidas de `kernel/gates.txt`; o instalador, o app e os testes de host continuam). Gates 200/200 em 120 s na nuvem.
- Kernel: `gate::report` imprime a linha do tempo do boot real (`[boot] ... ms`) depois do primeiro quadro. Medido na nuvem (desktop, sem gates): primeiro quadro em 2586 ms; `HW sysimg` 1950 ms, `SMP sched` 313 ms, `SCHED preempt` 199 ms.

## 2026-12-16 — Boot de verificação 3x mais rápido

- `xtask`: cada gate é cronometrado (`target/gate-times.txt` e os 15 mais lentos no fim). `UPD net` e `UPD app` gastavam 190 s cada baixando imagens de ~13 MiB; as imagens de rede dos gates agora levam só arquivos pequenos (o download grande segue coberto pelo `INSTALL`). Gates 202/202 em **201 s** na nuvem (antes 582 s).
- Gate `NET sock tcp`: prazo da porta fechada de 3 s para 10 s (no Windows a recusa de loopback leva ~2 s; hipótese, a confirmar na máquina do usuário). O teto do boot volta a 900 s.

## 2026-12-16 — Layout do workspace (ADR-040)

- `Cargo.toml` raiz e pastas no layout pedido: `vendor/vibeos/{fs,gfx,proto,wm}` → `libs/*` (`vibe-*` → `sora-*`), `vibe-ui` → `libs/ui` (`sora-ui`; o toolkit antigo dos apps virou `sora_ui::kit`, feature `kit`), `vendor/assets` → `assets/`.
- Crates reservados e vazios: `libs/{abi,fdt,http,html,json,agent,net,crypto,ssh,rt,app}` e `boot/efi`. `default-members = ["xtask"]`; `kernel` é membro; perfis `dev`/`release` únicos.
- xtask: o kernel compila com `debug=false` (o `line-tables-only` do release inflava o ELF para 21 MiB e faltava memória para DMA) e o teto do boot de verificação subiu para 900 s. Gates 202/202 na nuvem (571 s).
- `xtask/src`: o `core.rs` foi separado em `uefi.rs` (firmware), `image.rs` (kernel, imagens, sysimg), `netserve.rs` (servidores de teste) e `qemu.rs` (linha de comando e execução); o `core.rs` ficou com os gates e o `perf`. Gates 202/202 na nuvem (572 s).
- `xtask/src`: módulos reservados e vazios (`e2e*.rs`, `qmp`, `gpt`, `fat`, `disk`, `ssh`, `relay`, `tlsfront`, `tlsserve`, `fakemodel`, `screenshot`, `consolecheck`, `userland`, `agentkey`, `fstest`), ainda não declarados no `main.rs`.

## 2026-12-15 — `xtask desktop` e × do terminal

- `cargo xtask desktop [uefi|bios] [--sem-janela]`: QEMU sem gates, direto no desktop (caminho de PC comum), com o disco `/data` persistente, rede e mouse absoluto.
- O × da janela de terminal encerra o shell, como `sair` (antes o kernel descartava o pedido). Gate `GUI term close` (202/202).
- No modo hardware/`desktop`, fechar o terminal não reabre o shell: o desktop segue e o Terminal se abre pelo menu.

## 2026-12-15 — I5g: instalador com tela

- App `installer` (`libs/appkit/src/installer.rs`): repositório/canal, disco, idioma, teclado, fuso, confirmação e progresso; roda o `install` como filho. `install` imprime fases e `progresso N%`.
- Glue do appkit reabre `pty` depois que o filho termina. Gate `INSTALL gui` (201/201). ADR-039 aceito (falta PC real).

## 2026-12-15 — I5f-4: boot do disco instalado

- `cargo xtask install-test`: disco montado com `sora-install`, QEMU/OVMF só com ele, modo `inst` do kernel; gate `INSTALL boot`.

## 2026-12-15 — I5f-3: app install (instalação pela rede)

- `update.files` (índice assinado com kernel/bootloader/boot.json), `verify_index_max` (teto de imagem do sistema), ferramenta e app `install`, disco `sd2` e gate `INSTALL write` (200/200).

## 2026-12-15 — I5f-2: biblioteca sora-install

- `libs/install`: GPT, ESP, slot A em streaming, `/data` com `settings.cfg`, controle por último e `verify`; 5 testes de host.

## 2026-12-15 — I5f-1: `/data` na partição SORA-DATA

- `VibeDisk::Part` (vibe-fs dentro de uma partição) e `vfs::mount_data` com a partição `SORA-DATA` do disco instalado; `storage::partition`.
- Gate `DATA gpt` (199/199).

## 2026-12-15 — I5e: o kernel acha o volume A/B na GPT

- `fs/sysimg.rs`: camada de blocos (qualquer barramento) e `Volume`; sem ramdisk, procura a partição `SORABOOT` na GPT dos discos não-USB e monta o slot pelos setores do controle.
- `Control::with_slots` (slots em setores absolutos) e `layout::find_role`.
- Gate `SYSIMG gpt` (198/198). O boot completo do disco instalado fica para a I5f.

## 2026-12-15 — I5d: escrita em NVMe e SATA

- Drivers: AHCI (`WRITE DMA EXT`, `FLUSH CACHE EXT`) e NVMe (`Write`, `Flush`); `block::write` cobre virtio, SATA e NVMe.
- Trava: disco com layout SORAOS (`SORA-*`/`SORABOOT` na GPT) fica protegido, salvo se reivindicado nesta execução; USB segue somente leitura.
- xtask: discos em branco SATA e NVMe; gates `DISK nvme write`, `DISK sata write`, `DISK layout` (197/197).

## 2026-12-15 — I5c: escrita em disco para apps

- `sora:app/storage`: `write` (aditivo em 0.2.0) com a capability `disk-write`; syscall 81; `--disk-rw` na Linux Edition.
- Kernel: trava que só deixa `scratch` e `vdN` em virtio aceitarem escrita; `disks` informa `read-only` de verdade.
- Conformance `i5c`, gates `DISK guard` e `CONF i5c` (194/194).
- Correção: `build_gpt` (I5a) apagava o marcador do setor 0 do disco de conformance.

## 2026-12-15 — I5b: FAT32 com nomes longos

- `sora-fat32`: `write_file_long` (alias 8.3 único + entradas LFN; substituição sem vazar clusters).
- Correção: `append_entries` deixava slots `0x00` no cluster antigo ao estender o diretório, escondendo as entradas novas.
- 4 testes novos (16 no crate).

## 2026-12-15 — I5a: layout do disco instalado
- `sora_parts::{gpt_blocks, layout::plan}` (ESP, controle, slots A/B, dados; ADR-039 proposto). Só biblioteca; verificado só na nuvem: 12 testes do `sora-parts`.

## 2026-12-15 — I1: tema azul-noite
- Paleta "azul-noite"/"alvorada" e tokens em `libs/ui`; papel de parede com órbitas; cores soltas migradas para o `Theme`. Moldura das janelas e fusão U8 pendentes. Verificado só na nuvem: `gates uefi` 192/192.

## 2026-12-15 — I2: animação de boot
- Crate `libs/splash` (desenho puro) + `kernel/src/splash.rs`; toca no `hw::run`. Gate `BOOT splash`. Verificado só na nuvem: `gates uefi` 192/192.

## 2026-12-15 — I6: atualização por canais e https
- `sora:app/update`: `check`/`image-begin`/`image-write`/`image-commit` (ADR-038, syscall 80); canais `stable`/`testing` com índice assinado; `update` como ferramenta do coreutils (`channel`, `check`, `upgrade`, URL `https://` em partes); `pkg upgrade`; HTTP em streaming. Gates `UPD channel`, `UPD https`. Verificado só na nuvem: `gates uefi` 191/191.

## 2026-12-15 — I4c: comando `pkg`
- `pkg update/install/list/remove` (app `pkg`, `libs/coreutils/src/pkg.rs`); repositório de teste no xtask; gate `CLI pkg`. Verificado só na nuvem: `gates uefi` 189/189.

## 2026-12-15 — I4b: `sora:app/pkg`
- Interface `sora:app/pkg` (capability `pkg`, ADR-037): o app entrega os bytes, o host confere e instala em `/data/apps`. Mesmo `Repo` no Core (syscall 79) e na Linux Edition; apps instalados rodam por `proc.run`/`spawn`.
- Gates `CONF p1`, `PKG install`, `PKG signature`, `PKG run`. Verificado só na nuvem: `gates uefi` 188/188.

## 2026-12-15 — I4a: formato de pacote
- `libs/pkg`: `.sorapkg` assinado (ed25519), índice assinado com anti-rollback, política de capabilities; ADR-036 (proposto). Só testes de host, sem gate.

## 2026-12-15 — I3: AltGr, idioma e `date`
- ABNT2 com camada AltGr; preferência `language` (pt-BR, en), `host_common::i18n`, página Idioma nas Configurações; app `date` (`-u`, `+FORMATO`).
- Gates `KBD altgr`, `SET language`, `CLI date`. Verificado só na nuvem: `gates uefi` 184/184.

## 2026-12-15 — I0: `proc.kill` e `proc.kill-pid`
- `sora:app/proc`: `kill(job)` e `kill-pid(pid)` (capability `proc-admin`, ADR-035); Core com as syscalls 77 e 78; Linux Edition com interrupção por época do wasmtime.
- Conformance `CONF i0` e teste `conformance_i0` do `sorad`. Verificado só na nuvem: `gates uefi` 181/181.

## 2026-12-15 — Trilha I (proposta)
- Roadmap: Trilha I (identidade, instalação e pacotes); ADR-034 (tema) proposto. Só documentação.

## 2026-12-15 — U5c: `https://`
- `sora:app/net.trust-roots`, `roots.bin` (xtask + `sora_tls::roots`), `curl`/`wget` em `https://` (TLS 1.3, certificado e nome validados), servidores HTTPS de teste no xtask.
- Gates `TLS ok` e `TLS reject` (180); fuzz `roots`. Verificado só na nuvem: `gates uefi` 180/180.

## 2026-12-15 — U5b: `libs/tls`
- ADR-033; `sora-tls`: provedor TLS 1.3 de cliente (derivado do rustls-rustcrypto, aleatório que falha fechado), `Config` e `Stream` sobre a API unbuffered do rustls.
- 12 testes de host contra servidor rustls/ring (suítes, grupos, ECDSA/Ed25519/RSA, erros). Verificado só na nuvem; sem gate novo.

## 2026-12-15 — U5a: aleatório que falha fechado
- virtio-rng, `rng::Generator` (`fill_secure`, `mix`), syscall `random` sem entropia de hardware = erro; xtask com `virtio-rng-pci`.
- Gates `RNG closed` e `RNG virtio` (178). Verificado só na nuvem: `gates uefi` 178/178.

## 2026-12-15 — U4c: ferramentas de rede
- Apps `ping`, `host`, `ifconfig`, `nc`, `curl`, `wget` (`libs/coreutils`: `Io::with_net`, cliente HTTP, `sora_sdk::net::calls`); `run_tool` inline reduz cada app a ~70–95 KB.
- Gates `CLI host|ping|nc|curl` (176). A falha do `nc` era do gate (sem pipe, o `nc` esperava EOF do terminal). `net.conf` adiado. Verificado só na nuvem: `gates uefi` 176/176.

## 2026-12-14 — U4b: sockets no Core
- `kernel/src/net/sock.rs`, syscall `net` (76), `host_common::net::wire` (`Remote`/`serve`), `Syscalls::net` no runtime de ring 3.
- Gates `NET sock tcp|udp|icmp` (172) com eco UDP, cliente TCP e `hostfwd` no xtask. Verificado só na nuvem: `gates uefi` 172/172.

## 2026-12-14 — U4a: ABI de rede `sora:app/net`
- ADR-032; WIT `net`, capability `net`, `host-common::net` (`Net`, `Loop`), `net_abi.rs` + `Platform::net()`, `sora_sdk::net`, sorad `net_host.rs`.
- Conformance `u4/net.wat` em appvm e sorad. Verificado só na nuvem; sem gate novo (o Core liga a pilha na U4b).

## 2026-12-14 — U3: gzip, tar, unzip
- `libs/flate` e `libs/archive`; apps `gzip`/`gunzip`/`zcat`/`tar`/`unzip`; extração segura (ADR-031); `sora_sdk::fs::rename`; `Io::with_dirs`.
- Gates `ARC gzip|tar|unzip|unsafe` (169); fuzz `flate`/`tar`/`zip`. Verificado só na nuvem: `gates uefi` 169/169.

## 2026-12-14 — U2: sed, diff, patch
- `sora-text`: capturas na regex, `diff` (Myers) e `patch`; `Io::with_write`; apps `sed`, `diff`, `patch` (patch atômico, `-R`, `--dry-run`).
- Gates `CLI sed` e `CLI diff-patch` (165). Verificado só na nuvem: `gates uefi` 165/165.

## 2026-12-14 — U0e (rename de pastas, mtime no stat)
- `Fs::rename` nas duas edições (Core: `FS_RENAME` 5); `Entry.mtime` e `Stat.mtime` → `data-modification-timestamp`.
- Conformance `u0/files`: `mtime=` e `renomeou=e`. Verificado na nuvem: `gates uefi` 163/163.

## 2026-12-14 — U1e (terminal de janela)
- ADR-030; `libs/term` (grade + ANSI), `appkit::terminal`, app `terminal`, `Host::pty_*`, `sh --stdio`.
- Gate `TERM app` (163). Verificado na nuvem: `gates uefi` 163/163.
- O lançador (compositor e `apps/desktop`) passa a abrir `terminal` em vez de `shell`; `gates uefi` 163/163.

## 2026-12-14 — U1d: apps antigos nos fluxos
- `cat`, `echo`, `ls`, `mkdir`, `rm`, `hexdump`, `put` sobre `wasi:cli`; macros `out!`/`outln!`/`errln!` no SDK; teste e gate ampliados. Verificado só na nuvem.

## 2026-12-14 — U1c: sh
- `libs/sh` (parser + interpretador), `apps/sh`, `sora_text::glob` (o `find` passa a usá-lo), gates `SH pipe` e `SH script`. Verificado só na nuvem.

## 2026-12-14 — U1b: grep, find e a lib text
- `libs/text` (regex linear), `grep` e `find` em `libs/coreutils`, apps `grep`/`find`, casos novos na conformance `CLI text` e no gate. Verificado só na nuvem.

## 2026-12-14 — U1a: utilitários de texto
- `libs/coreutils` (`true`, `false`, `env`, `head`, `tail`, `wc`, `cut`, `tr`, `uniq`, `sort`, `cksum`), apps correspondentes, `sora_sdk::cli`, conformance `CLI text` nas duas edições e gate `CLI text`. Verificado só na nuvem.

## 2026-12-14 — U0d: arquivos pelo WASI (ADR-028)
- WIT: `wasi:filesystem/types` e `preopens` no mundo `app`. `host-common::wasifs`; `appvm::wasifs_abi` e `sorad` (traits do `bindgen!`); fluxos de arquivo em `wasi:io/streams`. Conformance `u0/files` e caso `arquivos` no gate `CONF u0`. Verificado só na nuvem.

## 2026-12-14 — U0c: pipes (ADR-028)
- WIT: `proc.spawn-io` e `stdio-ends`. `Hub::add_process_io`/`stdio_end`; `appvm` (`Platform::proc_spawn_io`, `stdio_read`, `stdio_write` com pipe), `sorad`, kernel (`proc_spawn` com bits dos fluxos, syscalls `stdio_write`/`stdio_read`) e SDK (`proc::spawn_io`). Conformance `u0/pipe` e `u0/pipe_perf`; gate `PERF pipe` (70 MiB/s na primeira medição). Verificado só na nuvem.

## 2026-12-14 — U0b: código de saída (ADR-028)
- WIT: `proc.wait-code` e o registro `exit-status`. `host-common::proc::exit_code`, `wasi::parse_exit_message`; `appvm`, `sorad` e SDK. Conformance `u0/exitcode` e caso novo no gate `CONF u0`. Verificado só na nuvem.

## 2026-12-14 — U0a: fluxos padrão (ADR-028)
- WIT: `wasi:cli/stdin|stdout|stderr` e `wasi:io/streams|error` no mundo `app`. `host-common::stdio`; `appvm` (imports à mão, `Platform::stdio_write`) e `sorad` (traits do `bindgen!`). Conformance `u0` e gate `CONF u0` (157). Verificado só na nuvem.

## 2026-12-14 — Gates PERF e `cargo xtask perf`
- Kernel: `gui::first_frame_ns`, `selftest::perf` (`PERF boot`, `PERF mem idle`, `PERF mem apps`, 156 gates) e `hw::perf_report`; xtask: `cargo xtask perf [uefi|bios]`. Medidas de partida no ADR-028. Correção: o modo hardware abre o desktop (shell do vibe-wm + terminal) em vez de procurar o app `desktop`, que já não existe. Verificado só na nuvem.

## 2026-12-14 — Plano v4 (userland e bibliotecas)
- `docs/roadmap.md`: trilha U (U0–U8: ABI de linha de comando, `sh`/`terminal`/utilitários de texto, `sed`/`diff`/`patch`, compressão e arquivos, rede para apps, HTTPS, `init`/`sshd`, apps novos, melhorias) e trilha B (bibliotecas `abi`, `rt`, `fs`, `term`, `text`, `flate`, `archive`, `net`, `http`, `json`, `crypto`, `tls`, `ssh`, `html`, `agent` e as do toolkit), com as decisões D1–D9 a registrar. Só doc.

## 2026-12-14 — Reestruturação de pastas por papel (ADR-027)
- Só mudança de lugar, nomes dos crates intactos: `core/kernel` → `kernel/` (com `gates.txt` e `gates-hw.txt`); `core/*-user` → `user/{appvm,compositor,aot}`; bibliotecas puras (`appvm`, `compositor`, `aotcfg`, `fat32`, `ext4`, `ntfs`, `parts`, `gpu`, `sysimg`, `host-common`, `sdk/sora-sdk`, `sdk/sora-ui`, `sdk/sora-appkit`) → `libs/` (`sdk`, `ui`, `appkit`); `core/rootfs` e `core/keys` → `assets/`. `apps/`, `conformance/`, `linux/`, `wit/`, `fuzz/`, `xtask/`, `vendor/`, `docs/` ficam. Caminhos atualizados em Cargo.toml, `include!`, `#[path]`, xtask e docs; histórico (CHANGELOG, ADRs antigos) mantém os nomes velhos. Script: `restructure.py`.
- Verificado só na nuvem: `cargo xtask gates uefi` 153/153 EXIT=0, `cargo test` das libs e do `sorad`, clippy do kernel; na máquina do usuário ainda não.

## 2026-12-14 — CLAUDE.md e AGENTS.md reorganizados
- `AGENTS.md` virou o guia completo (regras de ouro inalteradas, layout, plataforma, arquitetura do Core, apps e ABI, gráficos, comandos, convenções, como trabalhar como agente); `CLAUDE.md` ficou só com o específico do Claude.

## 2026-12-12 — Arquivos, Editor, Monitor e Gradiente; ADR-026
- Nomes longos no `fs`; interface `sora:app/sysinfo` (syscalls 68–72, conformance `y1`). Apps `files` (novo), `editor` (novo), `monitor` (abas) e `degrade` (novo) em `sdk/sora-appkit`; gates `CONF y1`, `SYS tree`, `SYS stats`, `APP editor`, `APP degrade` (153). Verificado só na nuvem (`cargo xtask test` EXIT=0).

## 2026-12-11 — Apps do desktop e Configurações
- Apps `calc`, `clock`, `monitor`, `notes`, `files`, `photos`, `settings` (`sdk/sora-appkit`), nos dois lançadores. Interface `sora:app/settings` (capability `settings`, conformance `s1`, Core syscalls 66/67, Linux `settings.cfg`); tema, fuso, relógio 24 h e layout ABNT2 aplicados de verdade. `present_texture` espera por tempo. 148 gates. Music fica para depois (ADR de áudio). Verificado só na nuvem.

## 2026-12-11 — ADR-024, degrau 4a: `webgpu.present` direto no buffer do compositor
- `present_texture` (appvm): swapchain compartilhado criado sob demanda, escrita em pedaços (`write_texture_bgra`), sem clone da textura; fallback de cópia sem memória compartilhada. Gate `GPU mapped` (139 gates). Não é textura de GPU compartilhada real (GPU ainda por software no app). Verificado só na nuvem.

## 2026-12-11 — ADR-024, degrau 3g: gate do swapchain mapeado com o compd morto
- `swaploop.wat` (só Core) + gate `COMPD fallback mapped` (138 gates). Corrigido: o `compd` trocava R e B nas janelas mapeadas (bytes BGRA). Verificado só na nuvem.

## 2026-12-11 — ADR-024, degrau 3f: gate do compd morto
- Gate `COMPD fallback` (137 gates): mata o `compd` e confere que o motor do kernel volta a desenhar. Swapchain mapeado: com o `compd` morto, `swap_commit` copia para o motor e `swap_poll` devolve os buffers pendentes (sem gate). Verificado só na nuvem.

## 2026-12-11 — ADR-024, degrau 3e: buffer mapeado com fences
- O app escreve direto em buffers `Shared` compartilhados com o `compd` (syscalls 63–65, `ToComp::Rebuffer`); o kernel só repassa `Commit`/`Released`. Buffer múltiplo entre kernel e `compd` (`Commit{buffer}`/`Released`).
- `host-common::gfx`: `BufMem`, swapchains externos com release explícito (substituído e lido). `appvm`: hooks no `Platform`. Conformance `swap`/`fence` esperam o release assíncrono. Gates `COMPD fences` e `SWAP mapped` (136). Verificado só na nuvem (`cargo xtask test` EXIT=0).

## 2026-12-11 — ADR-024, degrau 3d: desktop padrão no compositor de ring 3
- O desktop padrão agora é desenhado pelo `compd` (ring 3); `gui.rs` virou o lado kernel da ponte (janelas, entrada, consultas de geometria, conferência de pixels feita pelo `compd`). Fallback para o motor do kernel se o `compd` morrer (sem gate).
- Protocolo: `Frame` (geometria, ponteiro, operações desenhadas) e `Verified` do `compd`; `Commit` com amostras. `input::set_default_sink`, `input::deliver_event`.
- Corrigido: travas da ponte (nunca segurar `BRIDGE`/`OUTBOX` ao usar IPC ou `PROCS`). Verificado só na nuvem (`cargo xtask test` EXIT=0, 134 gates).

## 2026-12-11 — ADR-024, degrau 3c: compositor em ring 3
- Novo crate `core/compositor-user` (`compd`, entra na sysimg como `/sys/bin/compd`): roda o sora-compositor como processo de exibição, desenha no framebuffer mapeado (bpp 3/4) e recebe a entrada bruta.
- Ponte do kernel em `core/kernel/src/compd.rs` (janelas em objetos `Shared` + `Create`/`Commit`/`Destroy`; volta `Ready`/`Deliver`/`Launch`/`PowerOff`); protocolo em `sora_compositor::bridge`; `LAUNCHER` e `evdev_from_hid` movidos para `sora-compositor`.
- Gate `COMPD ring3` (134 gates). Verificado só na nuvem (`cargo xtask test` EXIT=0). A área de trabalho padrão continua a do kernel.

## 2026-12-11 — ADR-024, degrau 3b: IPC de objetos, framebuffer e entrada para ring 3

- Syscalls 59–62 (`ipc_send_object`, `ipc_recv_object`, `fb_map`, `input_grab`), `Spawn::display`, `Msg::Object` no IPC compartilhado; gates `IPC object`, `FB map`, `INPUT grab` (133).
- Verificado só na nuvem (`cargo xtask test` EXIT=0).

## 2026-12-11 — ADR-024, degrau 3a: memória compartilhada mapeável

- Objeto `Shared`, syscalls `handle_shared`/`handle_map`/`handle_unmap` (56–58), bit de PTE `SHARED_PTE`; gates `SHARED map` e `SHARED frames` (130 gates).
- Verificado só na nuvem (`cargo xtask test` EXIT=0).

## 2026-12-11 — ADR-024, degrau 2: fences e release

- `commit-fenced`, `poll-release`, `create-fence`/`signal-fence`/`fence-signaled`/`destroy-fence` (aditivo, ABI 0.2.0); SDK `gfx::Fence`; `conformance/a1/fence.wat`.
- Verificado só na nuvem (`cargo xtask test` EXIT=0).

## 2026-12-11 — ADR-024, degrau 1: swapchain na `surface`

- `create-swapchain`, `acquire-next`, `write-buffer`, `commit` (aditivo, ABI 0.2.0); `host-common::gfx::Swapchains`; SDK; `conformance/a1/swap.wat`.
- Verificado só na nuvem.

## 2026-12-11 — ADR-024: buffers por handle, buffer múltiplo e fences

- Decisão de design (sem código): swapchain, `commit` com fence de acquire e evento de release.

## 2026-12-11 — G1 (passo 3): shell do vibe-wm no kernel

- `gui.rs` reescrito sobre `sora-compositor`; shell do vibe-wm (barra, lançador, menu, Alt-Tab) substitui o app `desktop`.
- Teclas: Alt, F1–F12, Logo em `input.rs`; lançador inicia apps via `input::launch`.
- `fb::Canvas::blit_u32`; gates `CONF h1e`, `GUI vibe-wm`, `DESKTOP shell`.
- Corrigido travamento intermitente (leitura de VFS com `PROCS` travado) com `gui::prepare()`.
- Verificado só na nuvem (`cargo xtask test` EXIT=0).

## 2026-12-10 — G1 (passo 2): cola `core/compositor`

- `sora-compositor` sobre o `vibe-wm`, com testes e prévia em PNG. Só na nuvem; o kernel ainda não usa.

## 2026-12-10 — G1 (passo 1): importação de vibe-gfx/ui/proto/wm

- `vendor/vibeos/{gfx,ui,proto,wm}` + `vendor/assets`; testes no `cargo xtask test`. Verificado na nuvem; não verificado na máquina do usuário.

## 2026-12-10 — H1 (V1): teste ponta a ponta com apps do SDK

- Novos apps `h1e2e` e `h1peer`; gate `CONF h1e` (Core) e `cargo xtask run-app h1e2e` (Linux Edition). Verificado na nuvem (127/127); não verificado na máquina do usuário.

## 2026-12-10 — GUI: toolkit `sora-ui` e novo desktop

- Novo `sdk/sora-ui` (canvas, texto Inter, ícones, temas, shell) e `apps/desktop` reescrito com ele; raiz `Cargo.toml` exclui `sdk/sora-ui`.
- Verificado na nuvem (126/126); não verificado na máquina do usuário.

## 2026-12-10 — H1 (passo 4): superfícies emprestadas
- ABI: `ipc.send-surface`/`recv-surface`, direitos `present`/`destroy`/`transfer` (só Core); `host-common::gfx::BorrowedTable`; kernel syscalls 54–55 e revogação quando o dono sai; conformance `surf_parent`/`surf_child` e gate `CONF h1d` (126 gates). Imagens de atualização servidas pela rede ficam menores nos testes.

## 2026-12-10 — H1 (passo 3c): handle entre dois processos
- Conformance `xfer_parent`/`xfer_child` (pai passa só leitura ao filho pelo IPC) nas duas edições e gate `CONF h1c` (125 gates); `Headless` compartilha a pasta pessoal entre pai e filho.

## 2026-12-10 — H1 (passo 3): handles pelo IPC
- ABI: `ipc.send-handle`/`recv-handle` e direito `transfer` (aditivo, ABI 0.2.0); `host-common` (`ipc::Grant`, `FileHandles::export/import`); kernel syscalls 52–53; `appvm-user`, `sorad`, SDK; conformance `transfer.wat` e gate `CONF h1b` (124 gates).

## 2026-12-10 — H1 (passo 2b): `sora:app/handle` para apps
- ABI: interface `handle` (open/read/write/size/dup/close, direitos read/write/dup), capability `fs`; `host-common::handle::FileHandles`; hosts `appvm` e `sorad`; SDK `sora_sdk::file`; conformance H1 nas duas edições e gate `CONF h1` (123 gates).

## 2026-12-10 — H1 (passo 2): arquivos como handle
- Kernel: `Object::File`, `home::open`, syscalls 50–51, programa de teste de ring 3 (`programs::handles`) e gates `HANDLE ring3`, `HANDLE file`, `HANDLE open cap` (122 gates). `AOT perf` mais estável (3 execuções, 1,5x).

## 2026-12-10 — H1 (passo 1): handles com direitos
- Kernel: `handle.rs` (tabela por processo, direitos, `dup` que só diminui, época anti-reuso) e syscalls 44–49; gates `HANDLE rights`, `HANDLE dup`, `HANDLE close` (119 gates).

## 2026-12-10 — F1 (parte 2): vibe-fs em /data
- Kernel: `vfs::DataFs` (vibe-fs ou FAT32 legado), `virtio::flush`, detecção `VIBEFS` em `storage`; gate `FS powercut`.
- `xtask`: disco de dados `data-vibe.img` formatado com o vibe-fs.

## 2026-12-10 — W1b: apps da imagem em código nativo
- `core/appvm`: camada `rt.rs` sobre wasmi/wasmtime (feature `aot`); `appvm-user` ganha a feature `aot` e vira `/bin/appvm-aot` (alvo com SSE2, `-Zbuild-std`).
- Kernel: `mem_map` só reserva com prot 0 e `mem_protect` aloca sob demanda; `apps::load` lê `<app>.cwasm` só em `/sys/`; `spawn_opts` escolhe o runtime pelo ELF.
- `xtask`: compila `appvm-aot` e o `.cwasm` de cada app. Gates novos: `AOT load`, `AOT reject`, `AOT perf` (115 gates).

## 2026-12-10 — W1 (plataforma): wasmtime AOT em ring 3
- Kernel: syscalls 41–43 (`mem_map`, `mem_protect`, `mem_unmap`; W^X preservado) e estado SSE/FPU por tarefa (`sched::fpu`).
- `core/aot-user` (sonda `aotprobe`, wasmtime sem `std`, alvo próprio com SSE2 + `-Zbuild-std`) e `core/aotcfg` (configuração única do wasmtime).
- `xtask`: compila a sonda e o `.cwasm` (`conformance/w1/probe.wat`) para a sysimg. Gates novos: `W1 aot`, `W1 traps` (112 gates).
- ADR-022 com o resultado e o que falta (W1b: portar a camada de chamadas do `appvm`, compilar os apps, combustível).

## 2026-12-09 — V0: verificação automática
- Nightly fixado em `nightly-2026-12-07`. `cargo xtask test` verde na nuvem (110/110 Full e 10/10 Hardware em UEFI e BIOS; update-test 11/11).
- `xtask`: `SORA_OVMF_CODE` e `SORA_OVMF_VARS` usam um OVMF já instalado (sem baixar), para ambientes com proxy/sem rede.

## 2026-12-09 — W1 (spike, parcial)
- ADR-022: wasmtime 51 só-runtime compila `no_std`; `.cwasm` rodou ~7,5x mais rápido que o wasmi no host (fib(35)).
  Falta ligar ao kernel (ganchos de memória/traps, syscall de mapear páginas RX): depende da V0.

## 2026-12-09 — F1 (parte 1): vibe-fs importado
- `vendor/vibeos/fs` (vibe-fs do vibeOS, MIT) importado inteiro, com `LICENSE`, `README.md` de origem e os testes dele;
  entrou nos membros do workspace. Única mudança local: `version`/`edition` herdados do workspace.
- Verificado na nuvem (Rust stable, cópia isolada): 35 testes passam (inclui corte de energia em `tests/crash.rs`);
  3 testes longos marcados `#[ignore]` pelo vibeOS ainda não foram rodados.
- Falta: ligar à camada de blocos, `flush` nos drivers, gate `FS powercut` (precisa da V0).

## 2026-12-09 — Plano v3
- Novo plano após a análise do vibeOS (ADR-020): V0 (verificação automática), W1 (apps compilados AOT
  com wasmtime), F1 (dados à prova de queda de energia, com o `vibe-fs`), H1 (handles com direitos), V1 (testes ponta
  a ponta), G1 (compositor fora do kernel). `docs/roadmap.md` (seção "Plano v3") e `docs/STATUS.md`
  atualizados; L1 deixa de ser o próximo passo.
- ADR-021: bibliotecas puras do vibeOS (MIT) entram inteiras em `vendor/vibeos/`: `vibe-fs` na F1,
  `vibe-wm`/`vibe-gfx`/`vibe-proto` na G1; a H1 segue o modelo da `vibe-abi`. Regra 4 do `AGENTS.md`
  ganha essa exceção; `docs/references.md` lista o vibeOS.

## 2026-12-14 — U0e (diretório de trabalho herdado)
- ADR-029: `cwd` por processo, herdado em `proc.spawn`/`run`; `sora:app/fs` `chdir`/`getcwd`.
- `host-common`: `fs::resolve`, `Files::set_cwd`; `appvm`/`sorad`/SDK resolvem caminhos relativos ao `cwd`.
- Core: `SYS_CWD_SET` (75), `wire::Input.cwd`, `cwd` no processo do kernel; `sh` com `cd` e `pwd`.
- Gate `SH cd` (162). Verificado na nuvem: `gates uefi` 162/162.

## 2026-12-07 — C9b (atualização pela rede)
- `host-common`: `http` (URL `http://`, pedido GET, cabeçalho da resposta,
  fim do corpo; sem chunked) e `update` (formato no fio); capability
  `update`.
- Kernel: `net::http_get` (TCP com buffer de 64 KiB, limite de tamanho,
  prazo total e de inatividade); `update::status`/`install_url` (download →
  `sysimg::install`, uma instalação por vez); syscalls 39/40; gates
  `UPD net` e `UPD app` (110).
- ABI: interface `sora:app/update` (aditiva, 0.2.0; ADR-019) no `appvm`
  (ABI canônica à mão, carga alinhada a 8), no runtime de ring 3 e no
  `sorad` (responde que é só do Core); SDK `sora_sdk::update`; app `update`.
- xtask: `updsrv/` com `gen3.img`, `gen4.img`, `alterada.img`; servidor HTTP
  em `127.0.0.1:47124` (`serve_dir`, com teste); fuzz `http`.
- Verificada no PC: 110/110 gates (UEFI e BIOS), 10/10 hw, `update-test`
  11 boots (`UPD rollback`).

## 2026-12-06 — C8a (sonda do Venus)
- Kernel: `drivers/virtio/gpu3d.rs`, virtio-gpu 3D mínimo direto na fila de
  controle (o `virtio-drivers` não fala 3D): negocia VIRGL, RESOURCE_BLOB e
  CONTEXT_INIT, lista capsets, lê o capset Venus e cria/destrói um contexto
  Venus. Modo de boot `venus` (`venus.rs`).
- xtask: `cargo xtask venus-probe [uefi|bios]` sobe o QEMU com
  `virtio-gpu-gl-pci,blob=true,hostmem=256M,venus=true` (janela
  `sdl,gl=on`, ou `SORA_VENUS_DISPLAY`) e diz se o Venus funciona nesta
  máquina. Fora do `cargo xtask test` (precisa de tela com OpenGL). Tenta
  várias telas GL; no Linux usa OpenGL por software (`LIBGL_ALWAYS_SOFTWARE`).
- Verificada: no WSL2 (QEMU 10.2, lavapipe, `gtk,gl=on`) o contexto Venus
  sobe (protocolo venus 3, Vulkan 1.4.307). No Windows nativo não: o
  virglrenderer do QEMU vem sem o servidor do Venus.

## 2026-12-06 — C9 (sysimg assinada e boot A/B com rollback)
- `core/sysimg` (`sora-sysimg`, `no_std`): formato v2 (cabeçalho assinado com
  ed25519, geração, tamanho, id da chave), verificação completa, bloco de
  controle A/B `SORABOOT` (prioridade, tentativas, confirmado, inutilizável,
  geração; checksum) e as regras de escolha, tentativa, confirmação,
  atualização e rollback. O índice saiu do kernel para cá.
- Chaves em `core/keys`: a de teste (pública de propósito) e o caminho para
  uma de release (`SORA_SYSIMG_SEED`, `cargo xtask sysimg-key`; com
  `release-sysimg.pub` o kernel aceita só ela). `build.rs` do kernel embute a
  chave.
- Kernel: `fs/sysimg.rs` monta do disco A/B (escolhe o slot, gasta tentativa,
  marca inutilizável e cai para o outro) ou do ramdisk; `mark_successful` no
  fim do boot; `install` (confere tudo, anti-rollback, grava no slot inativo,
  relê). Modo `upd` (`update.rs`) para os boots do `update-test`. Discos
  `sys` (A/B) e `upd` no `storage`. Anti-rollback compara também com a
  geração de um slot ainda utilizável (`Control::newest_usable`): reinstalar
  uma atualização já pendente é recusado (achado no primeiro `cargo xtask
  test` no PC, gate `UPD install`).
- xtask: imagens v2 assinadas, `sys-ab.img` (A/B, `snapshot=on` nos gates) e
  `update.img` (geração seguinte); `cargo xtask update-test` (11 boots:
  instala, recusa chave/hash/versão, rollback por tentativas e por imagem
  corrompida) roda no `cargo xtask test`.
- Gates `UPD signature`, `UPD slots`, `UPD install` (108) + `UPD rollback`
  no update-test. Fuzz: `sysimg` cobre a imagem v2 e o bloco de controle.
- C7 + A5 e C10f verificadas no PC; C9 verificada no PC (108 gates + `UPD rollback`).

## 2026-12-06 — C7 + A5 (GPU por software, `sora:app/webgpu`, demo 3D)
- `core/gpu` (`sora-gpu`, `no_std`): subconjunto do WebGPU. WGSL compilado e
  validado pelo naga 31 e interpretado (funções, laços, switch, structs,
  arrays, matrizes, `discard`, ~50 funções embutidas; orçamento de passos por
  invocação). Rasterizador: vértices de buffers (f32/u32/i32/unorm8x4),
  índices u16/u32, lista/faixa de triângulos, recorte no volume de visão,
  culling, regra top-left com subpixel de 8 bits, varyings com correção de
  perspectiva (`linear`/`flat`), profundidade `depth32float`, mistura alfa;
  uniform/storage só leitura com layout automático. Limites para código não
  confiável (memória, tamanhos, vértices por draw).
- ABI: interface `webgpu` em `sora:app@0.2.0` (aditiva), capability `gpu`,
  ADR-017. No Core, roda dentro do runtime de apps em ring 3
  (`core/appvm/src/webgpu_abi.rs`, ABI canônica à mão; o kernel desliga a
  feature `gpu` do `sora-appvm`); na Linux Edition, `sorad/src/webgpu_host.rs`
  com a mesma GPU.
- SDK: `sora_sdk::gpu` (`RenderPass`, `buffer_with`, `f32_bytes`, `present`).
- `apps/cube`: cubo iluminado girando (256x192, profundidade, culling); no
  lançador do desktop como "Cubo 3D". Espaço pausa, setas mudam a rotação.
- Conformance A5 (`conformance/a5/triangle.wat`) nas duas edições; gates
  `GPU sw-triangle`, `CONF a5`, `GPU demo` (105 no total).
- Fuzz: alvo `gpu` (WGSL mutado → compilar, pipeline, desenhar).
- `appvm-user`: `sora-gpu` e naga com `opt-level = 3`.

## 2026-12-05 — C10f (fuzzing dos parsers)
- Crate `fuzz/` (`sora-fuzz`): fuzzer por mutação determinística (semente +
  iteração reproduzem), sem libFuzzer. 13 alvos: `fat32`, `ext4`, `ext2`,
  `ntfs`, `parts`, `sysimg`, `elf`, `manifest`, `wire`, `wasm`, `keys`, `ipc`,
  `wm`. Guardas: pânico, alocação > 64 MiB, iteração > 20 s. Perfil `fuzz`
  (release com `overflow-checks`). `cargo xtask fuzz` (usa o `/bin/appvm` real
  como semente do ELF); `cargo xtask test` roda o fuzz curto.
- O índice da `sysimg` (`fs/sysimg_index.rs`) e o carregador ELF são o mesmo
  código no kernel e no fuzzer (`#[path]`).
- Corrigidos (achados do fuzzer): ELF aceitava imagem de até 128 GiB (agora
  16 MiB) e quebrava com segmento vazio no fim; NTFS: chave de índice maior
  que a entrada, atributo residente curto, bloco INDX de até 4 GiB, VCN com
  overflow; FAT32: tamanho de arquivo maior que a cadeia virava alocação de
  4 GiB, volume sem clusters (divisão por zero ao alocar); ext2/4:
  `first_data_block` além do total; `sysimg`: `count` do cabeçalho (fora do
  hash) virava reserva gigante, e bytes sobrando no índice agora são erro.
  Leitores de inteiros de FAT32/ext4/NTFS devolvem 0 fora do buffer.
- C10e-2 verificada: 102/102 no UEFI e no BIOS, 10/10 no perfil hw; as 4 CPUs
  rodaram tarefas e processos.

## 2026-12-04 — C10e-2 (escalonador por CPU)
- As APs entram no escalonador (`sched::ap_main`): o fluxo de boot de cada AP
  vira a ociosa dela e o timer do LAPIC dela liga (`apic::start_timer`).
  Tarefas e processos rodam em qualquer CPU.
- `sched`: tarefa atual por CPU (`CURRENT`), `ON_CPU` + `finish_switch` (a
  tarefa que sai só fica disponível depois de salvar o `rsp`), `rsp` em
  atômicos fora do lock, afinidade (ociosas fixas), aviso de `wake` (`woken`)
  para não perder wakes entre CPUs, `kill` de tarefa rodando em outra CPU,
  geração do TLB (`paging::tlb_gen`) aplicada no escalonamento.
- Só o tick do BSP avança o relógio; IRQs roteadas sempre para o BSP.
- TSS por CPU (`gdt::set_kernel_stack(cpu, …)`); `smp::cpu_index`.
- Processos nascem parados e começam depois de montados (`sched::start`;
  `proc.spawn` só libera o filho depois de passar as pontas de canal).
  `process::wait` testa e retira sob o mesmo lock.
- PCI: cada acesso endereço/dado é atômico (lock `CFG`).
- Gates `SMP sched` e `SMP apps` (102 no total).
- C10e-1 verificada: 100/100 no UEFI e no BIOS, 10/10 no perfil hw.

## 2026-12-04 — C10e-1 (SMP: acordar as CPUs)
- `smp.rs`: trampolim de modo real (16 → 32 → 64 bits) numa página abaixo de
  1 MiB, mapeada em identidade só durante o boot das APs; INIT + 2 SIPI por
  AP da MADT. Cada AP: GDT/TSS própria (`gdt::init_ap`), IDT, SMEP/SMAP,
  LAPIC (`apic::init_ap`), e fica parada. IPIs pelo ICR (`apic::send_init`,
  `send_sipi`); `paging::map_identity`. A página baixa do trampolim é separada
  na inicialização do alocador de frames (`frame::take_low_frame`): o alocador
  entrega os endereços mais baixos primeiro, e no UEFI nada abaixo de 1 MiB
  sobrava quando o SMP rodava. Cada AP marca a etapa em que está (diagnóstico).
  O trampolim usa uma pilha dentro da própria página (depois do SIPI, SS:SP é
  0:0 e os `push` corrompiam a memória física 0xFFFC; em 32 bits, com a
  paginação já ligada, gravavam em 0xFFFFFFFC e davam triple fault), empilha o
  salto para 64 bits antes de ligar a paginação e marca a etapa 3 pelo
  mapeamento da memória física (a identidade da página é só leitura).
  Verificada no UEFI: 100/100, `3 AP(s) no ar, APIC ids [0, 1, 2, 3]`.
- QEMU com `-smp 4`. Gate `SMP boot` (100 no total). C10d verificada (99/99).

## 2026-12-04 — C10d (W^X)
- `mm/wx.rs`: `EFER.NXE` + `CR0.WP` no início do `mm::init`; depois do heap,
  NX em toda folha gravável das tabelas do bootloader; auditoria das tabelas.
- Heap, pilhas do kernel e MMIO com NX. Processos: NX em toda página que não
  vem de um segmento `PF_X` (pilha, heap, dados); ELF com página gravável e
  executável recusado; `appvm` ligado com `-z separate-code`.
- Gates `MM wx` e `USER wx` (este com um programa de ring 3 que executa a
  própria pilha → #PF). 99 no total. A4b-2 verificada (97/97 + 10/10; Terminal
  e Paint alternando pela barra de tarefas).

## 2026-12-04 — A4b-2 (desktop shell)
- App `apps/desktop` (WASM, capabilities `gfx`, `input`, `proc`, `wm`): área
  de trabalho, barra de tarefas (Apps, janelas abertas com foco destacado,
  relógio UTC) e lançador (Terminal, Editor, Paint, Gradiente) com mouse e
  teclado; abre apps com `proc.spawn` e colhe os que terminam. Mesma fonte do
  terminal do Core (`noto-sans-mono-bitmap`).
- SDK: `wm::desktop()` devolve uma `Surface`; `Surface::id()`.
- Core: o boot interativo e o modo hardware abrem o desktop (o shell se ele
  não abrir). Gate `DESKTOP app` (97 no total). A4b-1 verificada (96/96).

## 2026-12-04 — A4b-1 (gerência de janelas para o desktop shell)
- ABI (aditiva, 0.2.0): interface `wm` (capability nova `wm`): `windows`,
  `focus`, `screen-size`, `desktop`. ADR-016.
- `host_common::wm`: registro de janelas sem tela (ordem, foco, área de
  trabalho única), mensagens e codificação da lista, com testes.
- Linux (`sorad`): registro compartilhado pela execução, tela 1280×800.
  Core: runtime (`appvm`) e syscalls 35–38; o compositor ganhou id global por
  janela, nome do app e a área de trabalho (atrás de tudo, recebe cliques fora
  das janelas e o teclado sem janelas). SDK: módulo `wm`.
- Conformance `a4b` nas duas edições e gate `CONF a4b` (96 no total). A4a
  verificada (95/95 + 10/10).

## 2026-12-04 — A4a (canais entre apps + spawn)
- ABI (aditiva, 0.2.0): interface `ipc` (capability nova `ipc`): `channel`,
  `send`, `recv` com prazo, `close`, `inherited`; e `proc.spawn` (inicia sem
  esperar, passando pontas) + `proc.wait` (com prazo). ADR-015.
- `host_common::ipc::Hub`: as regras (pontas por app, filas, limites, erros),
  com testes; o mesmo código nas duas edições.
- Linux (`sorad`): hub num `Mutex` por execução; `spawn` roda o filho numa
  thread. Core: runtime (`appvm`, ABI canônica à mão; o `Headless` roda os
  filhos quando o pai espera), syscalls 28–34 no kernel, pontas fechadas no
  fim do processo. SDK: `proc::spawn`/`wait` e o módulo `ipc`.
- Conformance `a4a` (pai ↔ app `pong`) nas duas edições e gate `CONF a4a`
  (95 no total). C11c verificada.
- **Correção de travamento (boot BIOS, aleatório):** o heap, `FRAMES`,
  `MAPPER`, `MMIO`, `PROCS`, `JOBS`, `RNG`, `SYSIMG` e `RAMDISK` usavam
  spinlocks comuns, travados tanto por tarefas (interrupções ligadas) quanto
  por syscalls (desligadas): uma tarefa preemptada segurando o lock deixava a
  syscall girando para sempre. Agora são `sync::IrqMutex` (desliga as
  interrupções enquanto preso). `dma::wait_for` ganhou limite de voltas.
  Ficou muito mais provável desde a C11b (o `inputd` aloca a cada tique).

## 2026-12-04 — C11c (hubs USB)
- `xhci.rs`: hubs USB 2/1.1 em cascata (até 5): slot marcado como hub, portas
  ligadas e resetadas por requisições de classe, dispositivos atrás deles
  endereçados com route string e TT. A enumeração virou uma fila (portas raiz,
  depois o que estiver atrás de hubs). Hubs SuperSpeed recusados com aviso.
- QEMU: o `usb-kbd` fica atrás de um `usb-hub` (porta raiz 3, porta 1 do hub),
  então `USB keyboard` e `HW usb keyboard` atravessam o hub.
- Gate `USB hub` (94 no total). C11a e C11b verificadas (93/93 + 10/10 hw).

## 2026-12-04 — C11b (teclado USB)
- `xhci.rs`: teclado HID no boot protocol (interface 3/1/1): endpoint de
  interrupção, `SET_PROTOCOL(boot)`, `SET_IDLE(0)`, 8 TRBs sempre na fila;
  eventos do teclado separados dos de comandos/discos (`handle_async`);
  `poll_keyboard` sem esperar o lock. `Configure Endpoint` virou
  `configure_endpoints` (pendrive e teclado).
- `inputd`: relatórios → teclas (`keys::hid_boot_diff`, com teste no host) e
  repetição da tecla segurada (500 ms, depois a cada 50 ms).
- QEMU: `usb-kbd` nos dois perfis; nos gates do perfil hw, o xtask aperta "s"
  pelo monitor do QEMU (`sendkey`) ao ver `KEYWAIT usb`.
- Gates `USB keyboard` (93) e `HW usb keyboard` (10 no perfil hw).

## 2026-12-04 — C11a (boot num PC de verdade)
- As imagens UEFI/BIOS levam a sysimg como **ramdisk**; o kernel monta o `/sys`
  dele quando não há disco virtio (`fs/sysimg.rs`, `Source::Ram`). Gate `FS
  sysimg ramdisk` confere que o ramdisk é idêntico ao disco.
- Modo hardware (`hw.rs`): sem `fw_cfg` do QEMU, o kernel não roda gates —
  inicializa PCI/AHCI/NVMe/xHCI (e virtio se houver), `/sys` do ramdisk,
  `/data` no disco `SORADATA` ou num FAT32 de 40 MiB na memória, teclado e
  shell.
- Serial opcional: sem COM1 o kernel não entra em pânico (antes, `expect`).
- xtask: perfil `hw` do QEMU (sem nenhum virtio): `cargo xtask hw` (janela) e
  `cargo xtask gates hw` (`core/gates-hw.txt`), incluído no `cargo xtask test`.
- `docs/hardware.md`: como gravar o pendrive e as limitações (teclado USB
  ainda não).
- C10c-2 verificada (91/91).

## 2026-12-04 — C10c-2 (USB mass storage, somente leitura)
- `xhci.rs`: `Configure Endpoint` dos endpoints bulk, `SET_CONFIGURATION`, e
  SCSI bulk-only (CBW/CSW): `INQUIRY`, `READ CAPACITY(10)`, `READ(10)` de até
  128 setores por um buffer de 64 KiB alinhado. Sem escrita.
- Camada de blocos e `storage` incluem os pendrives (`usb` para o de teste,
  `ubN` sem marcador) — os apps (`disks`, `rescue`) já os enxergam.
- Gates `USB storage`, `USB read` (91 no total). C10c-1 verificada (89/89).

## 2026-12-04 — C10c-1 (USB: xHCI e enumeração)
- Driver `drivers/xhci.rs`: posse tomada do firmware, reset, DCBAA/scratchpad,
  anel de comandos e de eventos (polling), reset de porta, `Enable Slot`,
  `Address Device`, transferências de controle e leitura dos descritores
  (dispositivo, configuração, strings); acha a interface mass storage
  bulk-only e os endpoints bulk.
- QEMU: `qemu-xhci` + `usb-storage` com o pendrive de teste `usb.img`
  (16 MiB, padrão por setor, `SORAUSB0`).
- Gates `XHCI init`, `USB enum` (89 no total). C10b verificada (87/87) depois
  de desligar o INTx do AHCI e do NVMe (o boot BIOS travava após `UTIL
  coreutils`).

## 2026-12-04 — C10b (discos NVMe, somente leitura)
- Driver `drivers/nvme.rs`: desliga/liga a controladora, fila de administração,
  `Identify` (controladora e namespaces de 512 B), um par de filas de E/S e
  `Read` por polling, com PRP1/PRP2/lista de PRPs e limite `MDTS`. Sem escrita.
- `drivers/dma.rs`: DMA sem bounce e `wait_for`, compartilhados com o AHCI.
- Camada de blocos e `storage` incluem os namespaces NVMe (`nvN` sem marcador).
- QEMU: o disco de conformance (`conf`) agora é NVMe (`serial=SORANVME`,
  `snapshot=on`), então `PARTS gpt`, `CONF a3a` e `DISKS app` leem pelo driver.
- Gates `NVME init`, `NVME identify`, `NVME read` (87 no total). C10a
  verificada (84/84; `ide-hd` exigiu `snapshot=on` no lugar de `readonly=on`).

## 2026-12-04 — C10a (discos SATA/AHCI, somente leitura)
- Driver `drivers/ahci.rs`: reset da controladora, portas com disco ATA,
  `IDENTIFY DEVICE` (modelo, série, LBA48) e `READ DMA EXT` em blocos de até
  128 setores, por polling. Sem caminho de escrita.
- Camada `drivers/block.rs`: discos virtio e SATA numa numeração só; o
  `storage` (apps) passa por ela. Discos SATA sem marcador viram `sdN`.
- QEMU: controladora `ahci`; o disco de resgate de teste (`resc`) agora é SATA,
  então os gates `RESCUE *` leem pelo driver novo. Boot fixo em `ide.0`.
- Gates `AHCI init`, `AHCI identify`, `AHCI read` (84 no total). C6b verificada.

## 2026-12-04 — C6b (mouse no Core)
- ABI: `input.wait(timeout-ms)` (aditivo em 0.2.0) — espera um evento sem gastar
  CPU. Linux (`sorad`), runtime do Core e syscall 27 (`SYS_INPUT_WAIT`); SDK
  `input::wait`. Conformance `a1/pointer` (clique + espera) nas duas edições.
- Core: `virtio-tablet-pci` no QEMU; `inputd` escala `EV_ABS` para a tela e
  traduz `BTN_LEFT/RIGHT/MIDDLE` (1/2/3).
- Compositor: cursor com save-under (`with_screen` em todo desenho), clique traz
  a janela para a frente, arrastar pela barra move, `×` manda `close`, eventos
  `pointer-*` em coordenadas locais com captura; janela coberta recompõe a tela.
- App `paint` (gfx, input): desenha com o mouse (esquerdo preto, direito
  vermelho, C limpa).
- Gates `INPUT pointer`, `GUI cursor`, `CONF pointer`, `GUI pointer route`
  (81 no total). A3d verificada (77/77, commit `7dba068`).

## 2026-12-04 — A3d (resgate de arquivos NTFS)
- Crate `core/ntfs` (`sora-ntfs`, `no_std`, somente leitura): MFT, fixups,
  runlists (esparsos), `$ATTRIBUTE_LIST`, índices B-tree `$I30`, hard links.
  Imagem de teste real (`fixtures/ntfs.img.gz`) e `make.sh` (mkntfs + ntfs-3g).
- `rescue` abre FAT32, ext4 ou NTFS automaticamente.
- Disco `resc` ganha a partição 3 NTFS (64 MiB no total).
- Gates `NTFS read`, `RESCUE ntfs` (77 no total). A3c verificada (75/75).
- Correção (1ª rodada, 76/77, 306 s): o `PartDev` do gate do kernel pedia mais
  de 256 setores de uma vez ao `storage::read`; agora em pedaços (e `sora-ext4`/
  `sora-ntfs` também quebram leituras em pedaços de 128 setores).
- Desempenho: a tarefa ociosa cede a vez assim que uma interrupção acorda alguém
  (antes, cada E/S esperava o próximo tique: até 10 ms); `sora-fat32` com cache
  de um setor da FAT (escrita adiada, descarregada no fim de cada operação) e
  clusters consecutivos em blocos de até 64 setores (300 KB: ~6000 → <40 E/S).

## 2026-12-04 — A3c (resgate de arquivos ext2/3/4)
- Crate `core/ext4` (`sora-ext4`, `no_std`, somente leitura): extents, 64 bits,
  blocos indiretos, htree, links simbólicos. Imagens de teste reais
  (`fixtures/ext4.img.gz`, `ext2.img.gz`) e o script `make.sh` que as gera.
- `rescue` abre FAT32 ou ext4 automaticamente; links aparecem como `a -> b`.
- Disco `resc` ganha a partição 2 ext4 (xtask, `flate2`).
- Gates `EXT4 read`, `RESCUE ext4` (75 no total). A3b verificada (73/73).

## 2026-12-04 — A3b (resgate de arquivos FAT32)
- `sora-fat32`: lê nomes longos (LFN) com soma de verificação; caminhos aceitam
  nome 8.3 ou longo; `set_long_name`; `testimg::rescue_image` (40 MiB, MBR +
  FAT32 com nomes longos e arquivo de 70 KB). Nome fora de 8.3 → "não existe".
- App `apps/rescue` (`ls`, `cat`, `cp`): FAT32 lido dentro do app sobre um
  dispositivo somente leitura; copia para a pasta pessoal; detecta ext/NTFS.
- Kernel: disco `resc` nomeado; xtask grava `resc.img` (5º disco virtio, RO).
- Gates `FAT32 lfn`, `RESCUE fat32` (73 no total). A3a verificada (71/71).
- Correção (1ª rodada, 72/73): o boot de verificação passou de 60 s. `xtask gates`
  agora falha só após 90 s **sem saída** na serial (teto de 600 s) e mostra o tempo
  total; `rescue` lê 64 setores por vez (cache de leitura antecipada); o gate
  imprime cada passo com o tempo.

## 2026-12-04 — A3a (leitura de discos e partições)
- ABI: interface `storage` (capability `storage`, somente leitura): `disks`,
  `read(disco, lba, setores)`. ADR-014. `host-common::storage`.
- Crate `core/parts` (`sora-parts`, `no_std`): MBR, GPT (CRC32), tipos comuns,
  `build_gpt`, `conformance_image` (disco de conformance igual nas duas edições).
- `sorad`: `storage_host.rs`, `--disk IMG`. `appvm`: `storage_abi.rs`,
  `Headless::disks`. Kernel: `storage.rs`, syscalls 25–26.
- xtask: `conf.img` como 4º disco virtio (somente leitura); sysimg com `disks`.
- SDK: `storage`. App `apps/disks`.
- Gates `PARTS gpt`, `CONF a3a`, `DISKS app` (71 no total). A2c verificada (68/68).

## 2026-12-04 — A2c (teclas cruas, ANSI e editor)
- ABI: `term.read-key -> option<key>` e subconjunto ANSI em `term.write`. ADR-013.
- `host-common::keys`: `Key`/`KeyCode`, `parse_script`, `from_hid` (Shift/Ctrl).
- `sorad`: `crossterm` (leitura crua, tamanho do terminal, VT no Windows);
  `Runtime::term_keys`; roteiro de terminal (`TermScript`) herdado pelos filhos.
- `appvm`: `read-key`; `Headless::term_keys`.
- Kernel: syscall 24; fila de teclas por terminal (`read-line` edita a partir
  dela); Ctrl, Esc, Delete, Home/End, PgUp/PgDn; grade do terminal com ANSI e
  vídeo inverso, redesenhando só o que mudou.
- SDK: `term::read_key`, `term::ansi`. App `apps/edit` (Ctrl+S, Ctrl+Q).
- Gates `TERM ansi`, `CONF a2c`, `EDIT script` (68 no total). A2b verificada (65/65).

## 2026-12-04 — A2b (um app inicia outro + shell)
- ABI: interface `proc` (capability `proc`): `run(nome, args)` síncrono no mesmo
  terminal e `list-apps`. ADR-012. `host-common::proc` (regras e mensagens).
- `sorad`: `proc_host.rs`; `run_inner` executa filhos dentro da chamada do pai
  herdando a entrada do terminal; `Runtime::apps_dirs` (`$SORA_APPS`).
- `appvm`: `proc_abi.rs`, `proc_result`; `Headless` executa filhos (testes).
- Kernel: syscalls 22–23; `Proc::term_owner`/`depth` (filho escreve e lê no
  terminal do pai); `qemu::fw_cfg_file`/`interactive`; shell no teclado depois
  dos gates no `cargo xtask qemu`.
- SDK: `proc`. App `apps/shell` (comandos internos `ajuda`, `sair`; aspas).
- xtask: sysimg com `shell` e `child`; `run-app` de app com `proc` compila todos
  e define `SORA_APPS`; `qemu` passa `opt/soraos/mode=interactive`.
- Gates `CONF a2b`, `SHELL script` (65 no total). A2a verificada (63/63).

## 2026-12-04 — A2a (terminal, arquivos e utilitários)
- ABI: interfaces `term` (capability `term`) e `fs` (capability `fs`, pasta
  pessoal, nomes 8.3 minúsculos) no mundo `gui-app`. ADR-011.
- `host-common`: `fs` (regras, erros, `MemFs`, listagem no fio), `keys`
  (HID → caractere, US), capabilities `term`/`fs`.
- `sorad`: `term_fs.rs` (stdout/stdin, `DiskFs`), `--home`, `RunOutcome::term_output`.
- `appvm`: `term_fs.rs`; `Platform: Fs` + terminal; `Headless` com `MemFs`;
  fio de entrada leva argumentos (`wire::Input`).
- Kernel: syscalls 17–21; `fs/home.rs` (`/data/home`); terminal 80×25 no
  compositor com eco e edição de linha; teclado com shift e pontuação; lock do
  volume de dados cede a vez; `apps::Opts` (args, entrada de terminal).
- SDK: `term`, `fs`, `print!`/`println!`. Apps: echo, cat, ls, put, rm, mkdir, hexdump.
- Conformance A2a nas duas edições. Gates `TERM keys`, `FS home`, `CONF a2a`,
  `GUI terminal`, `UTIL coreutils` (63 no total).
- A1c verificada (58/58).

## 2026-12-03 — A1c (WASI básico, sem resources)
- ABI: o mundo `app` importa `wasi:cli/environment`, `wasi:cli/exit`,
  `wasi:clocks/{monotonic-clock,wall-clock}`, `wasi:random/random` (0.2.12;
  WIT em `wit/sora-app/deps`). ADR-010. Pacote `sora:app` continua 0.2.0.
- `host-common::wasi`: versão, `SORA_EDITION`, `exit_result`, `unix_seconds`.
- `sorad`: hosts WASI próprios (`wasi_host.rs`, sem `wasmtime-wasi`);
  `Runtime::args`; CLI `-- args...`.
- `appvm`: `wasi.rs` (ABI canônica à mão); `Platform` ganha args/env/relógios/
  aleatório; `exit` encerra por trap e vira `Status::Ok`/`AppError`.
- Kernel: `drivers/rtc.rs` (CMOS), `time.rs` (TSC calibrado + RTC), `rng.rs`
  (RDRAND + SHA-256 em modo contador); syscalls 14–16. QEMU com `+rdrand`.
- SDK: `env`, `time`, `random`, `process::exit`. App `apps/sysinfo`.
- Conformance A1c (4 componentes) nas duas edições.
- Gates `TIME clock`, `RNG seed`, `CONF a1c`, `WASM sysinfo` (58 no total).
- C6 verificada (54/54, após a correção de cópias de tamanho 0).

## 2026-12-03 — A1b + C6 (gráficos e entrada no Core)
- `host-common::gfx`: regras de superfície/eventos compartilhadas pelas duas
  edições (saíram do `sorad`); `Surfaces::frame`.
- `appvm`: `surface`/`input` na ABI canônica; trait `Platform` (`NoPlatform`,
  `Headless`, e no ring 3 `Syscalls`); `run_with`. Conformance A1 headless (5).
- Kernel: syscalls 9–13 (`gfx_create`, `gfx_present`, `gfx_destroy`,
  `input_poll`, `last_error`) com checagem de capability **também no kernel**;
  `process::Spawn` (caps, eventos iniciais); `Finished::frames`.
- `gui`: compositor por software (janelas em cascata, barra de título, foco na
  mais nova, autoverificação lendo o framebuffer); `fb::Canvas`,
  `suspend_console`. Janelas somem quando o processo é liberado.
- `input`: scancode set 1 (com E0) e evdev → HID; tarefa `inputd` entrega à
  janela em foco.
- `apps::spawn_with_events`; sysimg com `apps/gradient` e conformance A1.
- Gates `INPUT translate`, `SYS cap check`, `CONF a1`, `GUI compositor`,
  `GUI gradient`, `INPUT inputd` (54 no total).
- A1a verificada (48/48 + `run-app gradient`).
- Correção (1ª rodada, 52/54): cópias de/para usuário com tamanho 0 não validam o
  ponteiro (lista vazia de `damage` vem com ponteiro pendurado).

## 2026-12-03 — A1a (gráficos e entrada na ABI, Linux Edition)
- **ABI 0.2.0** (ADR-009): interfaces `surface` (create/present/destroy, ids
  `u32`) e `input` (`poll`), mundo `gui-app`. 0.1 → 0.2 é incompatível; todos
  os manifestos, a conformance A0 e o `appvm` foram atualizados.
- `host-common`: capabilities `gfx` e `input`.
- `sorad`: mundo `gui-app`; superfícies headless (`gfx.rs`, 2 testes);
  `run_with_events`; `RunOutcome::frames`; CLI `--frames DIR` (PPM).
- Conformance A1 (5 casos) passando na Linux Edition.
- SDK: `gfx::Surface`, `input::poll`; app `apps/gradient`.
- `xtask run-app <app> [args]` repassa argumentos ao `sorad`.
- C5e verificada (48/48).

## 2026-12-03 — C5e (heap crescente, SMEP/SMAP)
- `mm::heap`: alocador global crescente (16 MiB iniciais, blocos ≥ 4 MiB, até 1 GiB).
- `map_mmio` solta o `MAPPER` antes de alocar (regra: sem alocação com
  `MAPPER`/`FRAMES` travados).
- `arch::cpu`: SMEP/SMAP via CPUID + CR4; `user_access` (`stac`/`clac`) nas cópias
  de/para usuário.
- `arch::probe`: sondas de leitura/execução com recuperação no handler de #PF.
- `process::with_test_space` para testar proteções.
- QEMU com `-cpu qemu64,+smep,+smap`.
- Gates `MM heap grow`, `CPU smep smap`, `CPU user isolation` (48 no total).

## 2026-12-03 — C5d-2 (runtime de apps em ring 3) — verificada 45/45
- `core/appvm-user`: o `sora-appvm` como processo de usuário (ELF PIE),
  heap crescente via syscall, pânico reportado sem alocar.
- `sora_appvm::wire`: protocolo kernel ↔ runtime (entrada e `Outcome`), 3 testes.
- `Manifest::to_toml` (+ teste de ida e volta).
- Kernel: `process::elf` (PIE estático, RELA/RELR), `Image`, entrada/saída de
  dados por processo, heap de usuário, syscalls `ticks`, `mem_grow`,
  `input_len`, `input_read`, `result`; `copy_to_user` com checagem de escrita.
- `apps` passa a executar cada app como processo de ring 3.
- `xtask`: compila o runtime e o coloca em `/sys/bin/appvm`.
- Carregador validado no host contra o mesmo runtime gerado como PIE estático
  (1500/1500 realocações).
- Gate `APP ring3` (45 no total). C5d-1 verificada (44/44).

## 2026-12-03 — C5d-1 (processos em ring 3)
- GDT com segmentos de usuário; TSS mutável com RSP0 atualizado a cada troca.
- `arch::syscall`: entrada `int 0x80` (naked, salva todos os GPRs) e `enter_user`.
- `process`: espaço de endereçamento por processo (entrada P4 1 privada),
  syscalls `exit`/`log`/`yield`/`getpid` com validação de ponteiros, falhas em
  ring 3 encerram só o processo, `kill`/`wait`, liberação no `reap`.
- `sched`: CR3 por tarefa, `spawn_user`, `kill`, `kernel_cr3`.
- Programas de teste em código de máquina (`process::programs`).
- Gates `USER ring3`, `USER fault`, `USER preempt`, `USER cleanup` (44 no total).
- C5c verificada (40/40).

## 2026-12-03 — C5c (apps em tarefas próprias)
- `sched`: pilhas de tamanho variável (slots de 512 KiB, pilha no topo,
  resto como guard); `spawn_with(nome, pilha, fn(u64), arg)`; trampolim passa
  o argumento em `r13`.
- `apps`: `load` (manifesto + `.wasm` do VFS), `spawn` (tarefa com 256 KiB),
  `wait`; registra ticks de início/fim de cada app.
- `mm::paging::try_is_mapped` (para handlers de falha).
- Gates `APP task`, `APP concurrent` (40 no total).
- C5b verificada (38/38).

## 2026-12-03 — C5b (interrupções do virtio)
- `drivers::virtio::irq`: INTx via IOAPIC (vetores 40–43), ISR lido direto
  pelo MMIO no handler (lock-free), `wait` com reserva por polling.
- Disco: `read_sectors`/`write_sectors` com a API não bloqueante do
  `virtio-drivers`, dormindo até a IRQ; `lock_blk()` cede a CPU.
  `sysimg`, VFS e autotestes passam a usar esse caminho.
- Rede: `netd` dorme até a IRQ ou o `poll_delay` do smoltcp (máx. 0,5 s).
- `sched`: `sleep_if`, `current`; `wake` também acorda tarefas dormindo.
- `acpi`: MADT guardada (`acpi::madt()`), `has_override`; `apic::route_gsi`.
- Gates `VIRTIO irq`, `NET irq` (38 no total).
- Roadmap: fundação antes dos detalhes (C5b → C5c → C5d).
- C5 verificada (36/36).

## 2026-12-03 — C5 (rede do Core)
- `net`: smoltcp 0.14 sobre virtio-net (`net::device`), tarefa `netd`
  (poll a cada tick), DHCPv4, `tcp_exchange`, `resolve` (DNS).
- `xtask`: servidor de eco TCP em `127.0.0.1:47123` durante `gates`/`qemu`.
- Gates `NET up`, `NET dhcp`, `NET tcp echo` (36 no total). DNS só diagnóstico.
- `docs/network.md`.
- C4 verificada (33/33): o mesmo `hello.wasm` roda nas duas edições.

## 2026-12-03 — C4 (runtime WASM do Core) — o mesmo app nas duas edições
- `core/appvm` (crate `sora-appvm`, `no_std`): wasmi 2.0.5 (`libm`, `validate`,
  `portable-dispatch`); extrai o módulo principal do componente e implementa
  `sora:app` na ABI canônica; fuel, limite de memória, capabilities.
  6 testes no host com os componentes da conformance A0.
- Kernel: `selftest::c4` roda a conformance A0 e o app `hello` (Rust) a partir
  de `/sys`. Gates `CONF a0` e `WASM hello` (33 no total).
- `xtask`: a `sysimg` inclui `/apps/hello/` (compilado) e `/conformance/a0/*.wasm`.
- ADR-008. Medição: wasmi precisa de ~32–64 KiB de pilha (release).
- C3b verificada (31/31).

## 2026-12-03 — C3b (VFS + FAT32 do Core)
- `core/fat32` (crate `sora-fat32`): FAT32 `no_std` com leitura, escrita,
  diretórios, remoção e formatação; nomes 8.3; 9 testes no host.
- `fs::vfs`: montagens `/sys` (sysimg, só leitura) e `/data` (FAT32 `SORADATA`).
  O FAT32 só é montado com o rótulo `SORADATA`.
- `drivers::virtio`: `read_sectors`, `write_sectors`, `disk_sectors`.
- `xtask`: disco de dados `data.img` (64 MiB, persistente, formatado com o
  mesmo crate); comando `reset-data`; `test` e CI incluem `sora-fat32`.
- `/data/boot.cnt` conta boots (prova de persistência).
- 4 gates novos (31 no total). C3a verificada (27/27).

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
