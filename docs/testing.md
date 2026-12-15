# Testes

## Gates (Core)

`cargo xtask gates` falha se a serial ficar **90 s sem saída** (travamento) ou
se o boot passar de 600 s; o resumo mostra o tempo total.
O kernel imprime na serial `GATE <nome> ok` / `GATE <nome> FAIL: <motivo>` e,
ao fim, `GATES DONE`; depois sai do QEMU via `isa-debug-exit` (33 = sucesso).
`cargo xtask gates [uefi|bios|all]`:
- builda kernel + imagens, sobe o QEMU sem janela (`-m 512M`);
- compara com `kernel/gates.txt`; falha se faltar gate, houver `FAIL`, não houver
  `GATES DONE` em 60 s, ou o código de saída não for 33.

Adicionar gate: chamar `gate::pass/fail` no kernel + linha em `kernel/gates.txt`
+ linha em `docs/STATUS.md`.

## Conformance (ABI)
`conformance/<marco>/` contém apps de teste (hoje em WAT, canonical ABI à mão)
que **toda edição** precisa executar igual.
- Linux Edition: `linux/sorad/tests/conformance_a0.rs` (`cargo test -p sorad`).
- Core (host): `libs/appvm/tests/conformance_a0.rs` (`cargo test -p sora-appvm`).
- Core (QEMU): gate `CONF a0` — o `xtask` coloca os componentes em
  `/sys/conformance/a0/` e o kernel confere as mesmas expectativas.

| Marco | Casos | Linux | Core |
|---|---|---|---|
| A0 | hello (log + get-info), hello sem capability (trap), error (`err("boom")`), spin (fuel) | ✅ | ✅ (`CONF a0`) |
| A1 | draw (pixels exatos), draw sem `gfx` (trap), badpresent (`err`), input com evento, input sem evento | ✅ | ✅ headless (`libs/appvm/tests`) + ring 3 (`CONF a1`) |
| A1c | wasi (args/env/relógios/aleatório), exit(ok), exit-with-code(3), pollable (trap), args extras | ✅ | headless (`libs/appvm/tests`) + ring 3 (`CONF a1c`, 4 casos) |
| A2a | term com/sem entrada, fs (operações + 3 mensagens de erro), fs sem capability | ✅ | headless + ring 3 (`CONF a2a`, `/data/home` real) |
| C10e-1 | (sem ABI nova) | `SMP boot`: todas as CPUs da MADT sobem (QEMU `-smp 4`), APIC ids distintos | gates |
| I5f | `sora-install` (6 testes: instalação relida, controle por último com falha injetada, streaming em qualquer pedaço, recusas, `verify`, hash e cabeçalho); `install` do coreutils (8 testes com disco e rede de mentira) | `INSTALL write` (o app instala num SATA em branco; o kernel confere GPT, slot A, ESP e `/data`); `cargo xtask install-test`: boot UEFI só do disco instalado → `INSTALL boot`; I5g: appkit `installer` (8 testes) e `INSTALL gui` (a janela instala no `sd2`) | host + gates + install-test |
| C9 | (sem ABI nova) `sora-sysimg`: 4 testes (imagem assinada, adulterações — cabeçalho, índice, arquivo, outra chave, assinatura, v1, truncada —, controle com checksum, A/B com atualização, falhas e rollback); `xtask`: a imagem e o disco gerados verificam com a chave de teste; fuzz `sysimg` (imagem v2 e bloco de controle) | `UPD signature` (slot montado verificado; cabeçalho alterado, chave estranha e v1 recusados), `UPD slots` (lógica A/B e escolha do disco), `UPD install` (geração seguinte instalada no slot B, relida e escolhida para o próximo boot; mesma geração e arquivo alterado recusados); `cargo xtask update-test`: 11 boots no mesmo disco → `UPD rollback` | host + gates + update-test |
| C9b | `update` (aditivo); `host-common`: `http` (URLs, pedido, cabeçalho, fim do corpo) e `update` (fio); `xtask`: o servidor dos gates responde 200/404 e recusa nomes perigosos; fuzz `http` | `UPD net` (kernel: 404, imagem alterada recusada sem mexer no controle, https recusado, geração seguinte instalada e à espera), `UPD app` (app `update` em ring 3: estado, instala a geração depois, alterada recusada com mensagem, sem capability = trap) | host + gates |
| C8a | — | `cargo xtask venus-probe` (manual, abre janela): `VENUS resultado ok` = o host criou um contexto Venus; `sem-contexto`, `sem-venus`, `sem-3d` dizem onde parou. Verificado no WSL2 (Ubuntu, QEMU 10.2, lavapipe, `gtk,gl=on`): capset venus v0 (160 B), protocolo wire 1 / venus 3, Vulkan 1.4.307, contexto ok. No Windows nativo o virglrenderer do QEMU vem sem o servidor do Venus | manual |
| C7 + A5 | `webgpu`: `conformance/a5/triangle.wat` (sem device, WGSL inválido, triângulo 32x32 conferido pela leitura, `present`, erro de validação no `submit`, textura destruída, sem capability) nas duas edições; `sora-gpu`: 10 testes (triângulo, BGRA, regra top-left sem buracos nem sobreposição, uniform + profundidade + índices, culling, recorte no plano próximo, laços/switch/funções/discard, mensagens de erro, laço infinito, limite de memória) | `GPU sw-triangle`, `CONF a5`, `GPU demo` (app `cube`, 3 quadros 256x192 com o cubo no centro) | host + gates |
| C10e-2 | (sem ABI nova) | `SMP sched`: 4 tarefas de kernel rodam em mais de uma CPU; `SMP apps`: processos rodaram em mais de uma CPU; os outros 100 gates passam com tarefas migrando entre CPUs | gates |
| C10d | (sem ABI nova) | `MM wx`: NXE/WP, 0 folhas W+X no kernel, código executável e não gravável, dados e heap NX; `USER wx`: 0 W+X num espaço de processo (só o código executável) e executar a pilha em ring 3 dá #PF | gates |
| A4b-2 | (sem ABI nova) | `DESKTOP app`: o app abre a área de trabalho, a tecla 3 no lançador abre o Paint, a janela aparece no `wm`, some ao fechar, e o desktop segue vivo | gates |
| A4b-1 | `wm`: `conformance/a4b/wm.wat` (área de trabalho única, lista com título/app/foco, `focus` válido/inválido, janela some no `destroy`, sem capability) nas duas edições; `host_common::wm` (registro + codificação) | `CONF a4b` contra o compositor | host + gates |
| A4a | `ipc` + `spawn`/`wait`: `conformance/a4a` (pai ↔ `pong` por canal, canal fechado, ponta transferida, app inexistente, sem capability) nas duas edições; `host_common::ipc` (3 testes) | `CONF a4a` em ring 3 | host + gates |
| C11c | (sem ABI nova) | `usb-hub` com o teclado na porta 1: hub configurado e teclado com route string 1 (`USB hub`); `USB keyboard` e `HW usb keyboard` passam a atravessar o hub | gates |
| C11b | (sem ABI nova) | `keys::hid_boot_diff` (teste do host); `usb-kbd` configurado (`USB keyboard`); no perfil hw o xtask manda `sendkey s` pelo monitor do QEMU ao ver `KEYWAIT usb` e o relatório tem de chegar (`HW usb keyboard`) | gates + host |
| C11a | (sem ABI nova) | ramdisk idêntico à sysimg do disco (`FS sysimg ramdisk`); boot no perfil hardware (`cargo xtask gates hw`): `HW boot`, `HW sysimg` (do ramdisk), `HW data` (na memória), `HW disks` (SATA+NVMe+USB), `HW shell` (sessão roteirizada) | gates (+ `gates-hw.txt`) |
| C10c-2 | (sem ABI nova) | pendrive: `INQUIRY` "QEMU" + 16 MiB (`USB storage`); padrão por setor em leitura longa, iguais setor a setor, último setor, fora recusado, `usb` no `storage` (`USB read`) | gates |
| C10c-1 | (sem ABI nova) | xHCI: reset, anéis, comando Noop (`XHCI init`); pendrive do QEMU (46f4:0001) endereçado, descritores lidos, interface mass storage com endpoints bulk (`USB enum`) | gates |
| C10b | (sem ABI nova) | driver NVMe: controladora + namespace (`NVME init`), `Identify` com a série `SORANVME` (`NVME identify`), leitura longa (lista de PRPs) = setor a setor, fora recusado, `conf` visível no `storage` (`NVME read`); `PARTS gpt`/`CONF a3a`/`DISKS app` agora leem pelo NVMe | gates |
| C10a | (sem ABI nova) | driver AHCI: controladora + disco (`AHCI init`), `IDENTIFY` (`AHCI identify`), leitura longa = setor a setor, fora do disco recusado, `resc` visível no `storage` (`AHCI read`); os gates `RESCUE *` agora leem pelo SATA | gates |
| C6b | `input.wait` + clique (`conformance/a1/pointer.wat`, nas duas edições) | escala do tablet (`INPUT pointer`), cursor com save-under (`GUI cursor`), `CONF pointer` em ring 3, `GUI pointer route` (app `paint`: traço, `×`) | gates |
| A3d | (sem ABI nova) `sora-ntfs` com imagem real (4 testes, inclusive `$ATTRIBUTE_LIST`); kernel lê NTFS (`NTFS read`); `rescue` ls/cat/cp (`RESCUE ntfs`) | — | gates |
| A3c | (sem ABI nova) `sora-ext4` com imagens reais (3 testes); kernel lê ext4 (`EXT4 read`); `rescue` ls/htree/cat/cp (`RESCUE ext4`) | — | gates |
| A3b | (sem ABI nova) kernel lê FAT32 com LFN no disco `resc` (`FAT32 lfn`); app `rescue` ls/cat/cp/erros (`RESCUE fat32`) | — | gates |
| A3a | acha o disco de conformance, 3 erros de leitura, cabeçalho GPT, sem capability | ✅ | headless + ring 3 (`CONF a3a`); GPT no kernel (`PARTS gpt`); app (`DISKS app`) |
| A2c | roteiro de teclas `aB<enter><up><ctrl-s><esc>` e vazio, ANSI passando direto | ✅ | headless + ring 3 (`CONF a2c`); grade ANSI (`TERM ansi`); editor (`EDIT script`) |
| A2b | pai roda `child` (mesmo terminal), filho com código 3, app inexistente, `list-apps`, sem capability | ✅ | headless + ring 3 (`CONF a2b`); sessão do shell (`SHELL script`) |

## Unitários
`cargo test -p sora-host-common` (manifesto, compatibilidade de ABI).
`cargo test -p xtask` (gerador da `sysimg` relido com as regras do kernel; disco de dados).
`cargo test -p sora-appvm` também cobre o protocolo `wire` (kernel ↔ runtime em ring 3).
`cargo test -p sora-fat32` (FAT32 com disco em memória: formatar, ler/escrever,
diretórios, crescimento de diretório, nomes inválidos, disco cheio, remontagem).

## Fuzzing (C10f)
`fuzz/` (`sora-fuzz`): mutação **determinística** de entradas válidas — a
semente e o número da iteração reproduzem qualquer achado; sem libFuzzer, roda
em qualquer máquina.

| Alvo | Entrada | O que roda |
|------|---------|-----------|
| `fat32` | disco de resgate (`testimg`) | montar, percorrer, ler; escrever/criar/apagar no volume corrompido |
| `ext4`, `ext2` | fixtures de `libs/ext4` | montar, percorrer, ler arquivos e links |
| `ntfs` | fixture de `libs/ntfs` | montar, percorrer (`list`, `file_names`), ler |
| `parts` | imagem GPT da conformance | `read_table` (MBR/GPT), tamanho de disco também corrompido |
| `sysimg` | índice como o `xtask` gera | `parse_index` do kernel (`#[path]`), `count` corrompido |
| `elf` | ELF PIE sintético (RELA e RELR) + `/bin/appvm` real no `xtask fuzz` | `process::elf::load` do kernel (`#[path]`) |
| `manifest` | `app.toml` dos apps | `Manifest::parse` + ida e volta |
| `wire` | entradas e resultados codificados | `decode_input`, `decode_outcome` (+ ida e volta) — é o que ring 3 entrega ao kernel |
| `wasm` | módulo e componente mínimos | `main_module` |
| `keys` | relatórios HID aleatórios, roteiros | `hid_boot_diff`, `from_hid`, `parse_script` |
| `ipc`, `wm` | sequências aleatórias de operações | `ipc::Hub`, `wm::Registry` |
| `gpu` | WGSL com pedaços trocados/inseridos | compilar, criar pipeline e desenhar com estado aleatório (`sora-gpu`) |

Achados: pânico (overflow incluído: o perfil `fuzz` e os testes têm
`overflow-checks`), alocação acima de 64 MiB (no kernel seria pânico por falta
de memória) e iteração acima de 20 s (travamento).

- `cargo test -p sora-fuzz`: 300 iterações por alvo (regressão).
- `cargo xtask fuzz [alvo|all] [n] [semente]`: campanha longa (padrão 20 000
  por alvo). `SORA_FUZZ_TRACE=1` imprime o backtrace de cada pânico.

Achados corrigidos na C10f: ELF com imagem de até 128 GiB (agora 16 MiB) e
segmento vazio no fim da imagem; NTFS com chave de índice maior que a entrada,
atributo residente curto e bloco INDX de até 4 GiB; FAT32 com tamanho de
arquivo maior que a cadeia (alocação de 4 GiB) e volume sem clusters; ext2/4
com `first_data_block` além do total de blocos; índice da `sysimg` com
`count` do cabeçalho (não coberto pelo hash) virando reserva gigante. Os
leitores de inteiros de FAT32, ext4 e NTFS devolvem 0 fora do buffer em vez de
entrar em pânico.

## CI
`.github/workflows/ci.yml`: fmt, clippy (`-D warnings`), testes, `run-app hello`,
`gates all`.
