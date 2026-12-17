# ADRs — Decisões de arquitetura

| # | Decisão | Status |
|---|---|---|
| 001 | A ABI de apps (WASI + `sora:*` + `wasi:webgpu`) é o produto; kernels são implementações | Aceita |
| 002 | Duas edições — Linux Edition e Core — com a mesma suíte de conformance | Aceita |
| 003 | Apps usam WebGPU, nunca Vulkan direto; Vulkan é backend (Mesa no Linux, software/Venus no Core) | Aceita |
| 004 | Sem navegador Servo e sem compatibilidade Linux como modelo de apps | Aceita |
| 005 | Core: UEFI primeiro, `bootloader 0.11.17`, imagens via `Command` (sem bindeps), wasmi no kernel (Ring 3 depois) | Aceita |
| 006 | Raiz imutável + atualizações A/B assinadas nas duas edições | Aceita |
| 007 | A0 sem WASI: o mundo `sora:app` importa só `log` e `host`; WASI entra em A1+ | Aceita |
| 008 | Core roda componentes extraindo o módulo principal e implementando a ABI canônica à mão (wasmi) | Aceita |
| 009 | ABI 0.2.0: gráficos/entrada com identificadores `u32` (sem `resource`); quebra 0.1 → 0.2 | Aceita |

---

## ADR-001 — A ABI é o produto
**Contexto.** Um kernel próprio leva anos para alcançar drivers e hardware reais.
**Decisão.** O que define o SORAOS é o modelo de apps. Apps só enxergam as interfaces WIT de `wit/`.
**Consequência.** Os apps sobrevivem a qualquer mudança de kernel. Toda capacidade nova nasce como interface WIT versionada.

## ADR-002 — Duas edições
**Decisão.** Linux Edition (uso real) e Core (kernel próprio) implementam a mesma ABI. `conformance/` roda nas duas.
**Consequência.** A lógica comum vai para `host-common` (`no_std`). O Core pode andar mais devagar sem bloquear o produto.

## ADR-003 — WebGPU para apps
**Contexto.** O Vulkan quase não valida comandos; não é seguro para código não confiável.
**Decisão.** Os apps usam `wasi:webgpu`. Vulkan é só backend.
**Consequência.** O "exclusivo para Vulkan" significa "Vulkan é o único backend de GPU".

## ADR-004 — Fora do escopo
Servo exige `std` completo e milhões de linhas. Compatibilidade Linux contradiz o modelo WASM-native e consome o projeto.

## ADR-005 — Boot do Core
`bootloader 0.11.17`, UEFI e BIOS. As imagens são geradas pelo `xtask` com `std::process::Command`, não com artifact dependencies (bindeps), que são instáveis.

## ADR-006 — Raiz imutável
Sistema somente leitura, verificado por hash. Atualizações em slots A/B assinados (ed25519), com rollback automático.

## ADR-007 — A0 sem WASI
**Contexto.** Componentes com imports WASI exigem um adapter e um alvo `wasm32-wasip2`. O Core ainda não tem WASI.
**Decisão.** O primeiro mundo (`sora:app@0.1.0`) só importa `log` e `host`. Apps compilam para `wasm32-unknown-unknown` + wit-bindgen e são convertidos em componente pelo `xtask`.
**Consequência.** Um app A0 roda em qualquer host que implemente duas funções. WASI entra no marco A1, com conformance própria.

## ADR-008 — Componentes no Core sem component model
**Contexto.** O wasmi (interpretador `no_std` do Core) não implementa o
component model; o wasmtime sim. Os apps são componentes.
**Decisão.** `core/appvm` lê o **mesmo `.wasm`**: percorre as seções do
componente, extrai o módulo core que exporta `run` e implementa diretamente
os imports de `sora:app` na ABI canônica (strings via `cabi_realloc`,
retornos indiretos por ponteiro). Módulos core puros também são aceitos.
**Consequência.** Funciona para mundos planos (sem resources, sem WASI).
Quando a ABI ganhar resources ou WASI (A1+), o `appvm` precisará de um
instanciador de componentes de verdade (ou de shims). A conformance roda nas
duas edições e detecta divergências. Despacho do wasmi: `portable-dispatch`
(o padrão usa tail calls, que estouram a pilha sem otimização).

## ADR-009 — ABI 0.2.0: gráficos e entrada sem `resource`
**Contexto.** A1 precisa de objetos do host (superfícies). O WIT oferece
`resource`, mas o runtime do Core (ADR-008) só implementa mundos planos.
**Decisão.** Superfícies são identificadas por `u32` (`create` → id,
`present(id, …)`, `destroy(id)`); entrada é uma fila consultada por `poll`.
Novas interfaces `surface` e `input` no pacote `sora:app@0.2.0`, com o mundo
`gui-app` = `app` + `surface` + `input`. A versão sobe de 0.1 para 0.2 agora
(fase 0.x: minor diferente = incompatível), porque todos os apps ainda são
compilados a partir do código no repositório.
**Consequência.** Mesma ABI implementável nas duas edições sem component model
no Core. Se um dia migrarmos para `resource`, será uma nova versão da ABI.

## ADR-010 — Subconjunto WASI 0.2 sem resources (A1c)
**Contexto.** Apps precisam de argumentos, ambiente, relógio e aleatório. O
WASI 0.2 cobre isso, mas quase tudo dele usa `resource` (streams, arquivos,
sockets), que o runtime do Core não implementa (ADR-008). O `wasmtime-wasi`
traria o WASI inteiro (e tokio) para a Linux Edition.
**Decisão.** O mundo `app` importa só interfaces WASI **planas**:
`wasi:cli/environment`, `wasi:cli/exit`, `wasi:clocks/monotonic-clock`,
`wasi:clocks/wall-clock`, `wasi:random/random` (pacotes 0.2.12, WIT copiados do
wasmtime-wasi 51 para `wit/sora-app/deps`). As duas edições implementam à mão.
`subscribe-*` (pollables) e `wasi:io/poll` existem no WIT mas o host recusa
com trap ("pollables não são suportados"). Nada disso exige capability.
`args[0]` = nome do app; o ambiente sempre tem `SORA_EDITION`. `exit(ok)` /
código 0 = sucesso; outro código = erro "o app saiu com código N".
O pacote `sora:app` continua 0.2.0: a mudança é aditiva (apps antigos
continuam válidos; nenhum nome de import mudou).
**Consequência.** Mesmo subconjunto, mesmas mensagens nas duas edições
(conformance A1c). stdout/stderr/arquivos ficam para quando houver `resource`
no Core (ou interfaces planas próprias em `sora:storage`, A3).

## ADR-011 — Terminal e arquivos planos (A2a)
**Contexto.** Shell, editor e utilitários (A2) precisam de texto e de
arquivos. `wasi:cli/stdout` e `wasi:filesystem` usam `resource` (ADR-008/010).
**Decisão.** Duas interfaces planas no pacote `sora:app@0.2.0`:
`term` (capability `term`: `write`, `size`, `read-line` bloqueante, `none` =
fim da entrada) e `fs` (capability `fs`: `read`, `write`, `list-dir`, `mkdir`,
`remove` por caminho). `fs` enxerga só a **pasta pessoal** do usuário (Core:
`/data/home`; Linux: `--home`/`$SORA_HOME`/`~/.local/share/soraos/home`), não
uma pasta por app — utilitários precisam ver os mesmos arquivos. Nomes 8.3 em
minúsculas nas duas edições (o FAT32 do Core não tem nomes longos); regras e
mensagens em `host_common::fs`. Ambas entram no mundo `gui-app` (que vira o
mundo completo). Argumentos chegam ao runtime do Core pelo fio de entrada.
**Consequência.** Utilitários do MOROS portáveis já (echo, cat, ls, put, rm,
mkdir, hexdump). Pasta por app/permissões finas e nomes longos ficam para
depois (aditivos). Um app iniciar outro (shell) é a A2b.

## ADR-012 — `proc.run` síncrono, no mesmo terminal (A2b)
**Contexto.** O shell precisa iniciar apps. Processos concorrentes com IPC
(pipes, sinais, espera assíncrona) exigiriam `resource`s e um modelo de
concorrência que a ABI ainda não tem.
**Decisão.** Interface `proc` (capability `proc`): `run(nome, args)` executa o
app **até o fim** e devolve `ok` ou o motivo do erro; `list-apps()` lista os
instalados. O filho compartilha o terminal (saída e entrada) e a pasta pessoal
do pai, mas usa as capabilities do **próprio** manifesto. Profundidade máxima
4. Mensagens em `host_common::proc`. Apps instalados: Core `/sys/apps/<nome>`;
Linux `$SORA_APPS` (o `xtask run-app` aponta para `target/apps`).
**Consequência.** Shell funcional nas duas edições sem IPC. Jobs em segundo
plano, pipes e `sora:ipc` ficam para a A4. No Core, o kernel avisa pelo
`fw_cfg` (`opt/soraos/mode=interactive`) quando o boot é interativo, e então
abre o shell no teclado depois dos gates.

## ADR-013 — Teclas cruas e um subconjunto fixo de ANSI (A2c)
**Contexto.** Um editor de tela cheia precisa ler teclas sem eco (setas, Ctrl)
e posicionar o cursor. Uma API própria de "desenhar texto" não funcionaria nos
terminais de verdade da Linux Edition; ANSI completo é grande demais para o
terminal do Core.
**Decisão.** `term.read-key -> option<key>` (`key-code` + `ch` + `ctrl`) e um
**subconjunto fixo** de ANSI em `term.write`: `ESC[2J`, `ESC[H`,
`ESC[<l>;<c>H`, `ESC[K`, `ESC[7m`, `ESC[0m`, `ESC[?25l/h`; o resto é ignorado.
Linux: os bytes vão direto ao terminal (Windows: VT ligado pelo `crossterm`);
leitura crua com `crossterm` só durante `read-key`. Core: a grade do terminal
interpreta o subconjunto e redesenha só células que mudaram. Testes usam
roteiros de teclas (`host_common::keys::parse_script`, ex. `ola<enter><ctrl-s>`).
**Consequência.** O mesmo editor roda nas duas edições. Cores e outras
sequências podem entrar depois (aditivo, sempre nas duas edições).

## ADR-014 — Leitura de discos crus, somente leitura, e partições no app (A3a)
**Contexto.** Apps de resgate precisam ver discos e partições. Escrever em
disco de usuário é o maior risco de uma plataforma de resgate.
**Decisão.** Interface `storage` (capability `storage`): `disks()` e
`read(disco, lba, setores)` em setores de 512 bytes, até 256 por chamada,
**somente leitura** nas duas edições. Core: discos virtio (nomes por marcador:
`sys`, `scratch`, `data`, `conf`, senão `vdN`). Linux: imagens passadas com
`--disk` (nada de `/dev` cru por padrão). A interpretação (MBR/GPT, depois
sistemas de arquivos) fica **no app**, com crates `no_std` compartilhados
(`sora-parts`), que também rodam no kernel e nos testes. Um disco de
conformance gerado por código (`sora_parts::conformance_image`) é o mesmo nas
duas edições.
**Consequência.** Nenhum caminho de escrita em disco cru existe na ABI. Escrita
(reparo) virá depois, com capability própria e confirmação explícita.

## ADR-015 — Canais por handle e `spawn` sem esperar (A4a)
**Contexto.** Um desktop shell (e serviços do sistema) precisa iniciar apps
que continuam rodando e conversar com eles. `proc.run` (ADR-012) espera o
filho terminar e só compartilha o terminal.
**Decisão.** Interface `ipc` (capability `ipc`): canais de duas pontas,
mensagens de bytes em ordem, pontas como `u32` numerados por app (sem
`resource`, como no ADR-009). Pontas só mudam de dono no `proc.spawn` (o pai
perde, o filho ganha, em `ipc.inherited()`), o que dá um modelo de
capabilities: um app só fala com quem lhe entregou uma ponta. Nada de nomes
globais nem descoberta de serviços por enquanto. `proc.spawn` não espera;
`proc.wait(id, prazo)` colhe o resultado. Quando um app termina, as pontas dele
fecham. As regras (filas, limites, mensagens de erro) ficam em
`host_common::ipc::Hub`, o mesmo código nas duas edições: Linux guarda o hub
num `Mutex` e roda cada filho numa thread; o Core guarda o hub no kernel
(syscalls 28–34) e cada filho é um processo de ring 3.
**Consequência.** Serviços (desktop, depois áudio, rede...) podem ser apps
comuns que recebem pontas. Passar pontas dentro de mensagens, nomes de
serviço e notificação de várias pontas ao mesmo tempo (`select`) ficam para
quando um app precisar — sempre aditivos.

## ADR-016 — Gerência de janelas mínima para um desktop shell em WASM (A4b)
**Contexto.** O desktop shell tem de ser um app comum (ABI, nas duas
edições), mas precisa ver e mudar as janelas dos outros apps e desenhar o
fundo da tela.
**Decisão.** Interface `wm` com capability própria (`wm`), dada só ao app de
desktop do sistema: `windows()` (id global por janela, app, título, foco),
`focus(id)`, `screen-size()` e `desktop()` — uma superfície comum (o app usa
`surface.present` e recebe eventos de ponteiro/teclado por `input`), só que
do tamanho da tela, sem moldura e sempre atrás. Molduras, arrastar e o botão
× continuam no compositor (Core) — o desktop shell não desenha as janelas dos
outros. Uma área de trabalho por vez. A lista e as regras ficam em
`host_common::wm` (registro sem tela usado pela Linux Edition até a L1 e pelos
testes do Core; mensagens iguais nas duas).
**Consequência.** O desktop shell não tem acesso aos pixels nem à entrada dos
outros apps. Minimizar, mover/redimensionar pela API e notificações de mudança
ficam para quando forem necessários (aditivos).

## ADR-017 — GPU para apps: subconjunto do WebGPU com WGSL, por software nas duas edições (A5, C7)
**Contexto.** O plano (ADR-003) dá aos apps WebGPU, nunca Vulkan. O
`wasi:webgpu` da proposta wasi-gfx usa `resource`s e descritores aninhados
que o runtime do Core (wasmi, sem component model, ABI canônica à mão) não
implementa, e a Linux Edition ainda não tem compositor (L1) nem wgpu (L4).
**Decisão.** Interface `sora:app/webgpu` (capability `gpu`) com o **modelo**
do WebGPU — shader module em WGSL, buffer, textura, render pipeline, bind
group com layout automático, command encoder, render pass, submit, leitura e
`present` numa superfície — com objetos por número `u32` (ADR-009) e
descritores achatados (`pipeline-state` + `flags`; layouts de vértice com a
lista de atributos). Erros de validação voltam como `err` com a mensagem, na
criação ou no `submit`. A implementação é uma só, `core/gpu` (`sora-gpu`,
`no_std`): o WGSL é compilado e validado pelo **naga** (o front-end do wgpu) e
a IR é **interpretada**; um rasterizador de triângulos (recorte, top-left,
perspectiva, profundidade, mistura) desenha. No Core ela roda **dentro do
runtime de apps em ring 3** (o kernel não muda nem vê shaders); na Linux
Edition, no `sorad`. Primeiro corte: vértice + fragmento, uniform/storage só
leitura; sem texturas em shaders, samplers e compute.
**Consequência.** O mesmo app desenha pixel a pixel igual nas duas edições,
e a conformance A5 confere a imagem. É lento (interpretado, ponto flutuante
por software no Core): bom para demos e UI simples, não para jogos. A GPU de
verdade entra por trás da mesma interface — wgpu na L4, Venus/virtio-gpu no
Core (C8) — e o `wasi:webgpu` oficial pode virar uma segunda interface quando
o component model chegar ao Core; as duas convivem.

## ADR-018 — sysimg assinada com ed25519 e boot A/B com rollback no Core (C9)
**Contexto.** A `sysimg` v1 tinha hashes do índice e dos arquivos, mas o
cabeçalho (com o hash do índice) não era protegido: quem trocasse o disco
trocava tudo. Atualizar o sistema exigia regravar o disco inteiro, sem volta.
**Decisão.** Formato v2 com **assinatura ed25519** sobre o cabeçalho (que
inclui o hash do índice, a geração e o tamanho); a chave pública vem embutida
no kernel na compilação. Uma chave de **teste** fica no repositório (como as
test-keys do Android) para desenvolvimento e gates; um build de release usa
outra (`SORA_SYSIMG_SEED` + `cargo xtask sysimg-key`) e o kernel aceita só
ela. Disco do sistema com **dois slots** e um bloco de controle (prioridade,
tentativas, confirmado, inutilizável): atualização vai para o slot inativo,
conferida antes e depois de gravada, com anti-rollback por `generation`;
cada boot não confirmado gasta uma tentativa; três falhas ou uma imagem que
não verifica voltam ao outro slot sozinhas. O kernel continua sem escrever
fora dos discos que reconhece (agora: `SORASCRT`, `SORADATA` e o de
`SORABOOT`, só no controle e no slot inativo). Formato e regras num crate
`no_std` compartilhado (`core/sysimg`), testado no host e no fuzzer.
**Consequência.** O que está em `/sys` é exatamente o que a chave assinou. O
kernel em si (no pendrive/ESP) ainda não está no A/B nem é verificado por
ele — é o próximo passo natural (Secure Boot/UKI ou A/B do kernel pelo
bootloader). A origem da atualização hoje é um disco à parte; instalar pela
rede ou por um app pede uma interface com capability própria, mais tarde.

## ADR-019 — Atualização pela rede por `http://`, confiança na assinatura (C9b)
**Contexto.** A C9 instalava atualizações só de um disco à parte. Para um
sistema de resgate e utilitários, o caminho normal é baixar a imagem nova
pela rede, a partir de um app.
**Decisão.** Interface `sora:app/update` (`status`, `install(url)`) com
capability própria `update`, que só o app `update` declara. O download é do
kernel (cliente HTTP/1.0 mínimo sobre o smoltcp; parsers puros em
`host-common::http`, testados e no fuzzer), e a imagem passa pelo mesmo
`sysimg::install` da C9: assinatura ed25519, hashes, geração maior que a em
uso e que a de uma atualização pendente, gravação no slot inativo e
releitura. **Sem TLS**: o transporte não é confiável por projeto (como o apt
sobre http), quem garante a imagem é a assinatura; uma rede hostil consegue
só negar a atualização. Limite de 64 MiB por imagem, prazo de 2 min, uma
instalação por vez. A Linux Edition responde que a atualização é do Core.
**Consequência.** Atualizar é `update http://servidor/sysimg.img` e
reiniciar. Sem TLS, quem observa a rede vê qual versão foi baixada. HTTPS,
um índice de versões no servidor, atualização em segundo plano e A/B do
kernel ficam para depois.

## ADR-020 — Plano v3: verificação automática, AOT, dados à prova de queda de energia, handles e compositor fora do kernel
**Contexto.** A análise do vibeOS (SO em Rust para arm64, feito por agentes em 4 dias) mostrou o que mais
pesa: verificação automática sem intermediário, um modelo único de autoridade, compositor em espaço de
usuário e dados à prova de queda de energia. No SORAOS, cada fase esperava o usuário rodar
`cargo xtask test`; os apps interpretados pelo wasmi são o gargalo de desempenho (cubo ~140–210 ms por
quadro); o `/data` em FAT32 pode corromper; a autoridade são syscalls avulsas com checagem de capability;
o compositor está no kernel.
**Decisão.**
1. *Verificação automática (V0):* nada é entregue sem `cargo xtask test` verde rodado por quem
   implementou, com resumo anexado; toolchain fixado por data; CI depois.
2. *AOT (W1):* manter WASM e compilar os apps para nativo na montagem da imagem (wasmtime/Cranelift →
   `.cwasm`), executados por wasmtime sem `std` em ring 3. Código nativo só da `sysimg` assinada; apps
   fora dela continuam no wasmi. Alvo de CPU conservador (x86-64-v2). Spike antes de adotar.
3. *Dados à prova de queda de energia (F1, com o `vibe-fs`: ADR-021):* sistema de arquivos copy-on-write com commit atômico no `/data`, testado com cortes de
   energia no host (todos os pontos de escrita) e no QEMU; FAT32 fica para resgate.
4. *Handles com direitos (H1):* objetos do kernel acessados por handles cujos direitos só diminuem;
   espera em sinais em vez de laços por tick; capabilities do manifesto viram handles.
5. *Compositor fora do kernel (G1):* processo em ring 3 com superfícies em memória compartilhada; a ABI
   dos apps não muda.
Não muda: x86_64, dependências externas permitidas, duas edições, WebGPU para os apps.
**Consequência.** A ordem passa a ser V0 → W1 → F1 → H1 → V1 → G1; N1 (rede para apps), HTTPS, C8b e
L1–L5 ficam depois. Riscos e planos B no `SORAOS_plano.md` (seção 5).

## ADR-021 — Importar bibliotecas puras do vibeOS (MIT)
**Contexto.** O vibeOS (arm64, só QEMU, sem dependências externas) tem bibliotecas puras: não fazem
syscalls, recebem tempo e eventos de quem as chama e têm muitos testes. Rodadas em x86_64 (Rust stable
1.97), 531 de 532 testes de 10 delas passaram; a falha é de um teste do `vibe-tls` que confere se uma
chave some da memória liberada. Kernel, drivers (device tree, GIC, PSCI, virtio-mmio) e programas
nativos são presos ao arm64 e às syscalls do vibeOS.
**Decisão.** Manter o SORAOS (x86 com hardware real, apps WASM isolados, A/B assinado, duas edições) e
importar bibliotecas puras do vibeOS inteiras, com os testes, em `vendor/vibeos/<nome>`:
- F1: `vibe-fs` (sistema de arquivos copy-on-write) + o teste de corte de energia do `xtask` dele;
- G1: `vibe-wm` (motor do compositor), `vibe-gfx` (2D, TrueType), `vibe-proto` (protocolo de janelas);
- H1: o modelo de objetos, direitos e sinais da `vibe-abi` como desenho (portado à mão, não importado).
Regras: manter o `LICENSE` MIT e o crédito; `README.md` em cada pasta com a origem (vibeOS `main`,
snapshot de 2026-12-03) e a lista de mudanças locais; os testes da biblioteca rodam no CI e no
`cargo xtask test`. Não entram: kernel, drivers, programas nativos e arm64.
**Consequência.** F1 e G1 encolhem para adaptar e integrar. Outras bibliotecas (`vibe-tls`/`vibe-crypto`
para HTTPS, `vibe-ui`, `vibe-term`, `vibe-text`, `vibe-flate`, `vibe-archive`) podem entrar depois
pela mesma regra, cada uma com um ADR curto ou uma linha neste.

## ADR-022 — W1: AOT com wasmtime (`.cwasm`) em ring 3
**Contexto.** O wasmi deixa os apps lentos (ADR-020). A W1 prova, de ponta a ponta, que o wasmtime sem `std` roda em
ring 3 e carrega código compilado antes (AOT), com o kernel do SORAOS.
**Decisão e resultado (2026-12-10, gates `W1 aot` e `W1 traps`, UEFI e BIOS, 112/112).**
- *Compilação (xtask, no host):* `Engine::precompile_module` do wasmtime 51 com a configuração única de `core/aotcfg`
  (`signals_based_traps(false)`, sem reserva nem guarda de memória, alvo `x86_64-unknown-none`, sem modelo de
  componentes) gera o `.cwasm` para a sysimg (`/w1/probe.cwasm`). Hoje só a sonda; os apps ainda não.
- *Runtime (ring 3):* `core/aot-user` (`aotprobe`, 629 KB, contra 3,1 MB do `appvm` com wasmi): wasmtime
  `default-features=false, features=["runtime","custom-virtual-memory","custom-sync-primitives"]`, com os ganchos de
  plataforma em `platform.rs` (mmap/mprotect/munmap sobre as syscalls novas, TLS estático, travas de uma thread, sem
  imagens de memória). Traps: sem sinais, o wasmtime as devolve como `Err(Trap)`; divisão por zero, `unreachable` e
  memória fora do limite chegam certas e a instância segue utilizável.
- *Kernel:* syscalls `mem_map`/`mem_protect`/`mem_unmap` (41–43; o código nasce RW e vira RX; W e X juntos são recusados,
  então o `MM wx` continua valendo) e **estado SSE/FPU por tarefa** (`sched::fpu`: `fxsave64`/`fxrstor64` na troca de
  contexto; CR0/CR4 ligados em cada CPU). O kernel continua soft-float.
- *ABI de ponto flutuante:* o alvo `x86_64-unknown-none` é soft-float e o wasmtime recusa carregar código nativo nele.
  O runtime de ring 3 usa um alvo próprio (`core/aot-user/target-spec/x86_64-unknown-none.json`: SSE2, ABI de hardware) com
  `-Zbuild-std`; o arquivo mantém o nome do alvo padrão para o wasmtime reconhecer o triplo, e a `aotcfg` declara
  `x86_float_abi_ok(true)`. Por isso o build de ring 3 exige o nightly com `rust-src`.
- *CPU:* o `.cwasm` usa só x86-64 base (SSE2). Instruções de x86-64-v2 exigiriam as `target_feature` no binário de ring 3
  (o wasmtime sem `std` não detecta a CPU) e CPU de teste com SSE4 no QEMU; fica como melhoria.
- *Medido:* host (stable): `fib(35)` 69 ms no `.cwasm` contra 523 ms no wasmi 2.0.5 (~7,5x). No QEMU/TCG (não é medida de
  desempenho real): `fib(30)` em ~37 ms no `.cwasm`.
**Falta (W1b).** Portar a camada de chamadas do `appvm` (`sora:app`, WASI, WebGPU, wm, IPC, update; ~1,5 mil linhas escritas
para o wasmi) ao wasmtime; gerar `.cwasm` de todos os apps da imagem; combustível (`DEFAULT_FUEL`) com `consume_fuel` ou
interrupção por época; apps instalados fora da imagem e os autotestes que rodam o `appvm` dentro do kernel continuam no
wasmi; gates `AOT load`, `AOT reject`, `AOT perf` do roadmap; `.cwasm` com versão do wasmtime e flags no manifesto.
**Plano B** (se o port travar): wasmi com chamadas nativas para trechos quentes, ou WASM→Rust na montagem.

## ADR-023 — F1: `/data` em vibe-fs
**Status:** aceito (2026-12-10). **Contexto:** o FAT32 não sobrevive a queda de energia no meio de uma escrita (FAT e
diretório ficam inconsistentes). **Decisão:** `/data` usa o vibe-fs importado em ADR-021, escolhido pela assinatura do
superbloco; o FAT32 `SORADATA` continua montável para discos antigos. Cada operação de escrita do VFS termina em `sync()`
(commit + `flush`). `/data` sem disco também é vibe-fs (40 MiB na memória). **Consequências:** `xtask` cria
`data-vibe.img`; o `data.img` antigo não é tocado nem migrado. **Pendente:** `flush` nos drivers NVMe/AHCI quando ganharem
escrita; migração de dados FAT32 → vibe-fs; `fsck` no boot após corte de energia.

## ADR-024 — Buffers de apresentação: handle opaco, buffer múltiplo e fence explícito (G1)
**Contexto.** Hoje `surface.present` copia `w*h*4` bytes por quadro (ADR-009/017), e o `sora-compositor` copia de novo no
lugar do `Vmo` do vibe-proto. Isso escala mal com resolução, taxa de quadros e número de janelas, e não serve ao
compositor em ring 3 nem à GPU compartilhada. O vibeOS só tem memória compartilhada de CPU (Vmo), sem fences. O Wayland
resolve com buffer por handle (`wl_shm`/dma-buf), `commit` com dano, `release` e sync explícito (acquire/release).
**Decisão.** (1) O app recebe um **handle opaco** `buffer` (`u32`, ADR-009), contado por referência, cujo ciclo de vida é do
kernel; o app só tem o direito `write` e o compositor só `read` (direitos H1). (2) `surface` ganha `create-swapchain(surface,
count 2..=4, format)` → buffers; `acquire-next(swapchain) -> buffer` e `commit(surface, buffer, damage, acquire: fence)`.
(3) **Fences explícitos**: `acquire` = o app terminou de escrever (o compositor só lê depois); `release` = o compositor
terminou de ler (o app só reescreve depois), entregue por evento `buffer-released`. Fence é handle (`u32`) sinalizável e
consultável, com ponto monotônico (estilo syncobj); sem fence = pronto na hora (caminho de CPU). (4) Dois tipos de
armazenamento atrás do mesmo handle: **memória de CPU** (`shm`, pixels BGRA8) e **textura de GPU** (`gpu`, de
`webgpu.create-texture` com uso `present`); o compositor escolhe a leitura pelo tipo, sem o app mudar. (5) Se o app
morrer, os buffers em uso pelo compositor ficam vivos até o `release` e depois são liberados; um fence nunca sinalizado
vira `lost` e o quadro é descartado (sem travar o compositor). (6) `surface.present(pixels)` continua como atalho
(copia para um buffer interno), para não quebrar apps existentes.
**Plano em degraus.** 1) `shm` + buffer múltiplo + `release`, com fences triviais (sinalizados no commit), no kernel;
2) fences de verdade e `buffer-released`; 3) compositor em ring 3 recebendo os handles (traduzir vibe-proto `Vmo` →
`buffer`); 4) textura de GPU compartilhada (exige o Device fora do app: ADR próprio quando a GPU de hardware chegar; hoje a
GPU é por software, ADR-017, então `gpu` é só memória de CPU com o formato da textura).
**Consequências.** Custo por janela passa a ser constante (sem cópia) e há contrapressão natural (sem buffer livre o
`acquire-next` espera ou devolve `none`). O ABI continua 0.2.0 (funções novas em `surface`, aditivas; `present` mantido). Mais
estado no kernel (swapchains, fences, contagem de referências) e mais gates: buffer duplo sem rasgo, `release` só depois
da leitura, app que morre com buffer em uso, fence perdido. **Alternativas descartadas:** snapshot somente leitura da
textura (cópia por quadro, não escala); expor o Device ao compositor (acopla o compositor ao app). **Degrau 1 feito (2026-12-11):** `create-swapchain`, `acquire-next`, `write-buffer`, `commit`; o release é observado por `acquire-next` (devolve o buffer liberado ou `none`), sem evento ainda. **Degrau 2 feito (2026-12-11):** fences de acquire (`commit-fenced`) e release por `poll-release`, sem evento assíncrono. **Degraus 3a–3e feitos (2026-12-11):** memória compartilhada (`Shared`), IPC de objetos, framebuffer e entrada em ring 3, e o compositor `compd` em ring 3 verificado por gate próprio (o desktop padrão já é o `compd`; o app escreve direto no buffer mapeado, com buffer múltiplo e release explícito entre app e compositor). **Degrau 4a feito (2026-12-11):** o `present` da textura de GPU de software vai direto para o buffer compartilhado do swapchain (sem clone da textura). **Pendente:** degrau 4b (textura de GPU compartilhada de verdade: Device fora do app, depende de ADR próprio com a GPU de hardware), fences de GPU, formato
do evento `buffer-released` na `sora:app`, limites (≤ 4 buffers, ≤ 8192², 96 MiB por app) e a política de `acquire-next`
bloqueante.

## ADR-025 — Áudio: interface `sora:app/audio`, driver Intel HDA no Core e backend na Linux Edition (Music)
**Status:** proposto (2026-12-11). **Contexto:** o app Music do vibeOS (tocar áudio) não existe no SORAOS porque não há
caminho de áudio em nenhuma camada: nem driver no Core, nem interface WIT, nem backend na Linux Edition. Regra de ouro 1:
nenhum app depende de nada fora de `wit/`; regra 3: o Core só recebe o que roda no boot padrão **e tem gate**, sem stubs.
**Decisão (proposta).**
1. **WIT `audio` (versionada, capability `audio`):** `open-output(rate: u32, channels: u8) -> result<stream, string>`;
   `stream.write(samples: list<s16>) -> result<u32, string>` (devolve quantas amostras coube; não bloqueia),
   `stream.queued() -> u32`, `stream.drain()`, `stream.close()`. Formato único PCM s16 little-endian, 44100/48000 Hz,
   1–2 canais. O app decodifica (WAV primeiro; outros formatos depois, como biblioteca do app) e só entrega PCM.
2. **Core:** driver **Intel HDA** (o controlador que o QEMU emula com `-device intel-hda -device hda-duplex`), com buffer
   circular por DMA (BDL), IRQ/polling de posição e conversão simples de taxa. Novo syscall (próximo livre: 68+) e
   `appvm-user::Platform` correspondente. AC97 fica fora (hardware antigo). Sem controlador → `open-output` devolve erro
   claro, nunca silêncio fingido.
3. **Linux Edition:** backend atrás de um trait no `sorad`; saída real por ALSA/PulseAudio via crate opcional, e um
   backend **nulo que grava em arquivo** para testes (determinístico).
4. **Conformance `au1`:** o mesmo componente nas duas edições abre a saída, escreve uma senoide conhecida e confere
   `queued()`/`drain()`; no Core o gate lê de volta o buffer do dispositivo emulado (QEMU `-audiodev wav`) e compara o
   WAV gerado.
5. **App `music`:** lista `.wav` da pasta pessoal (`musica/`), play/pause/seek/volume, barra de progresso; só entra no
   lançador quando os gates `CONF au1` e `APP music` existirem.
**Consequências.** `xtask` passa `-audiodev wav,id=a0,path=...` e `-device intel-hda` nos perfis de gate (Hardware inclui);
o gate deve falhar se o WAV sair vazio. Volume é feito no app (sem mixer do sistema nesta fase; um só stream por vez).
**Fora de escopo / pendente:** mixagem de vários apps, captura (microfone), MP3/OGG/FLAC no host, sincronia áudio-vídeo,
áudio USB, hardware real fora do HDA. **Ordem de trabalho:** (a) esta ADR aceita; (b) WIT + conformance + backend nulo
Linux; (c) driver HDA + syscall + gate; (d) app `music` + gate; (e) lançadores e docs.

## ADR-026 — Nomes longos no `fs` e interface `sysinfo` (árvore, volumes, estatísticas)

- **Status:** aceito.
- **Contexto:** os apps do desktop (Arquivos, Editor, Monitor) precisam de nomes legíveis
  (`Documents`, `Relatório final.txt`), de uma árvore única (`/`, `/bin`, `/data`), de datas de
  modificação, do espaço dos volumes e de números reais de CPU, memória e rede. A regra 8.3 do
  `fs` (vinda do FAT32 do disco de dados) e a falta dessas informações na ABI impediam isso.
- **Decisão:**
  1. `fs` aceita nomes UTF-8 de até 255 bytes (sem `/ \ : * ? " < > |`, sem controles, sem `.`/`..`,
     sem espaço no início nem espaço/ponto no fim). A pasta pessoal do Core (vibe-fs) e a do Linux
     já suportam isso; o disco FAT32 antigo continua 8.3 e responde erro.
  2. Nova interface versionada `sora:app/sysinfo` (capability `sysinfo`): `list(path)` e
     `volume-info(path)` sobre a árvore do sistema (`/`, `/bin`, `/data`, `/data/home`),
     `rename(source, target)` (só dentro de `/data/home`), `snapshot()` e `procs()`.
     Tudo fora de `/data/home` é somente leitura.
  3. Core: syscalls 68–72 (`vfs_list`, `vfs_volume`, `vfs_rename`, `sys_stats`, `sys_procs`),
     contabilidade de CPU por tarefa no escalonador (janelas de ≥ 400 ms), `mtime` pelo relógio de
     parede no `vfs`, contadores de bytes da rede. Linux: `sysinfo_host` (árvore virtual, `statvfs`, `/proc`).
  4. Conformance `y1` nas duas edições; gates `CONF y1`, `SYS tree`, `SYS stats`.
- **Consequências:** o app `files` deixa de ser só a pasta pessoal; `monitor` ganha CPU/memória/rede
  reais; ainda não existe ABI para encerrar processos (botão inativo) nem para maximizar/redimensionar
  janelas (ADR-024 pendente).

## ADR-027 — Pastas por papel: `kernel/`, `libs/`, `user/`, `assets/`
**Contexto.** O layout antigo misturava papéis: `core/` guardava o kernel, bibliotecas
puras, processos de ring 3 e dados da imagem; `sdk/` guardava bibliotecas usadas pelos
apps e pelo kernel. Achar "onde mora X" exigia conhecer o histórico.
**Decisão.** Reorganizar por papel, mantendo as duas edições: `kernel/` (o kernel e seus
gates); `libs/` (bibliotecas testáveis no host: `host-common`, `appvm`, `compositor`,
`gpu`, `sysimg`, `aotcfg`, `fat32`, `ext4`, `ntfs`, `parts`, e as do SDK: `sdk`, `ui`,
`appkit`); `user/` (processos de ring 3: `appvm`, `compositor`, `aot`); `assets/`
(`rootfs`, `keys`). Ficam onde estavam `apps/`, `conformance/`, `linux/`, `wit/`,
`fuzz/`, `xtask/`, `vendor/` (ADR-021) e `docs/`. **Só mudam pastas**: os nomes dos
crates (`sora-*`) não mudam.
**Consequência.** Nenhum comportamento mudou (153/153 gates). Histórico (CHANGELOG, ADRs
anteriores) cita os caminhos antigos de propósito: `core/kernel` → `kernel`,
`core/*-user` → `user/*`, `core/<lib>` e `sdk/sora-*` → `libs/<lib>`, `core/rootfs|keys`
→ `assets/`. Pastas `target/` antigas ficam órfãs e podem ser apagadas.

## ADR-028 — Linha de comando: fluxos e arquivos pelo WASI (U0) — ACEITO
**Status.** Aceito em 2026-12-14. Implementação: U0a (fluxos padrão com terminal) feita; U0b (código de saída numérico, `proc.wait-code`) U0c (pipes, `proc.spawn-io`, `PERF pipe`) e U0d (`wasi:filesystem` sobre a pasta pessoal, pré-aberta como `/data/home`) feitas; faltam `/sys` somente leitura, escrita por deslocamento sem regravar e `rename-at` de pastas (U0e).
**Contexto.** Os programas da trilha U (`sh`, `grep`, `tar`, `curl`…) precisam de entrada, saída e erro como
fluxos de bytes, pipes, código de saída, diretório de trabalho e arquivos com diretórios, `stat` e leitura/escrita
por deslocamento. Hoje só existem `term` (linha ou tecla, sem fluxos nem pipes), `proc.run`/`spawn` (sem E/S) e `fs`
(por caminho, arquivo inteiro, nomes sem diretórios). Sem isso cada ferramenta precisaria de uma ABI própria.
**Decisão.**
1. **Fluxos (D1):** adotar `wasi:cli/stdin`, `stdout`, `stderr`, `exit` (já importamos `exit`) e `wasi:io/streams`.
   No Core, os fluxos são pontas de canal do IPC (ADR-015); `proc.spawn` ganha a forma de ligar stdin/stdout/stderr
   do filho a pontas do pai (pipe) ou ao terminal. Sem ligação, `stdout` e `stderr` vão ao terminal do pai, como hoje.
   Erro e saída são fluxos separados; o `terminal` os mistura na grade. Código de saída numérico (0–255) devolvido
   por `proc.wait`. Ctrl-C vira o sinal `interrupt` no fluxo de controle do terminal.
2. **Arquivos (D2):** subconjunto de `wasi:filesystem` (`open-at`, `read-via-stream`, `write-via-stream`, `stat`,
   `read-directory`, `create-directory-at`, `remove-*`, `rename-at`) sobre a árvore do `sysinfo`: `/sys` somente
   leitura e `/data/home` gravável; diretório de trabalho herdado, padrão `/data/home`. Escrita por deslocamento sem
   regravar o arquivo (muda o `vibe-fs`/`host-common::fs`). `sora:app/fs` continua para os apps atuais.
3. **Capabilities:** os fluxos padrão exigem a capability `term` (o kernel já a confere nas syscalls do terminal, e o fluxo é o terminal); `filesystem` exige `fs`; os caminhos seguem as regras de
   nomes de `host-common::fs` (ADR-026).
4. **Alvo:** ferramentas novas compilam para `wasm32-wasip2` com a `std` do Rust; o SDK `sora-sdk` fica para apps de
   janela. Os utilitários antigos (`cat`, `echo`, `ls`, `mkdir`, `rm`, `hexdump`, `put`, `edit`) migram na U1.
5. **Linux Edition:** `sorad` liga os mesmos fluxos e o subconjunto de arquivos pelo `wasmtime-wasi` com pasta
   pré-aberta; a conformance `u0` roda nas duas edições.
**Alternativas descartadas.** (a) Estender `term`/`fs` com mais funções próprias: cada ferramenta ficaria presa ao
SDK e nada da `std` funcionaria. (b) WASI completo (`sockets`, `http`, `cli/terminal-*`) já: grande demais; rede
entra na U4 por decisão própria (D4).
**Consequência.** Programas portáveis, pipes e redirecionamento do `sh` sem ABI sob medida. Custo: mexer em
`proc` (E/S dos filhos), no `fs` (diretórios, deslocamento) e no runtime de ring 3; a ABI continua aditiva (0.2.x).
Riscos: o tamanho dos componentes com a `std` e o tempo de AOT (medir na U1, D3); o desempenho do pipe por canal do IPC.

**Medidas de partida (2026-12-14, nuvem, release; base para o orçamento de tamanho e desempenho).**
| Medida | Hoje |
|---|---|
| Imagem do kernel (ELF `soraos-kernel`) | 5 180 KiB (3 914 KiB carregados: text 3 706 + data 177 + bss 30) |
| Imagem de sistema (`sysimg`, 63 arquivos, 29 apps em `apps/`, sem CA roots: ainda não há TLS) | 21,3 MiB (22 300 672 B) |
| Módulo `.wasm` de app atual (`hello`, `cat`, `ls`) | 28–32 KB → `.cwasm` 98–119 KB; `calc`: 276 KB → 1 005 KB |
| Ferramenta de teste com `std` (tipo `cat`, `grep`, `uniq`; `wasm32-unknown-unknown`) | 14–43 KB → `.cwasm` 88–232 KB, AOT em 30–83 ms |
| RAM livre no fim do boot dos gates (QEMU `-m 512M`) | 493–499 MiB (heap do kernel 16 → 40 MiB) |
| Vazão da lógica do `Hub` de IPC (host, sem syscall) | 1,5 GiB/s com 64 B; 15–27 GiB/s com 4–64 KiB |
| Do TSC calibrado ao primeiro quadro do desktop (`cargo xtask perf`, perfil hardware, QEMU/TCG) | 1,2 s (UEFI); não inclui firmware nem bootloader |
| RAM em uso, desktop com um terminal aberto (perfil hardware, 512 MiB) | 113 MiB (heap do kernel 56 MiB, terminal 83 MiB) |
| RAM em uso com terminal + monitor + calculadora abertos (gate `PERF mem apps`) | +36 MiB sobre o desktop parado (≈12 MiB por app); total absoluto 251 MiB numa rodada dos gates, que deixa ~130 MiB de heap residual |
| Vazão real do pipe entre processos de ring 3 (gate `PERF pipe`, 16 MiB pela saída padrão) | 228 ms = 70 MiB/s (QEMU/TCG, sem KVM; Linux Edition debug: 280 ms) |
**Orçamento (proposto).** Gates `PERF` **implementados** (`PERF boot`, `PERF mem idle`, `PERF mem apps`; só registram os números em
`[perf] ...` e exigem que a medida exista) e `cargo xtask perf [uefi|bios]` (boot real sem gates, sem janela, imprime
as linhas `[perf]`). `PERF pipe` (16 MiB entre dois processos de ring 3) implementado na U0c. Cada
fase da trilha U roda esses gates e registra os números no STATUS; uma queda além do combinado (a definir depois da
primeira medição) bloqueia a fase. Mantém-se um componente por ferramenta (D3) enquanto a `sysimg` ficar dentro do
orçamento; se passar, junta-se numa multichamada.

## ADR-029 — Diretório de trabalho por processo, herdado (U0e) — ACEITO

**Contexto.** O ADR-028 ligou arquivos ao WASI, mas só com a pré-abertura `/data/home` e caminhos relativos a ela. O `sh`
precisa de `cd`/`pwd` e de programas que enxerguem o mesmo diretório.

**Decisão.** Cada processo tem um diretório de trabalho (`cwd`), relativo à raiz da pasta pessoal, herdado do pai em
`proc.spawn`/`proc.run` e copiado no nascimento. `sora:app/fs` ganha `chdir(path) -> result<_, string>` (confere que o
diretório existe) e `getcwd() -> string` (`/` + cwd). O runtime resolve caminhos relativos (léxico, `.` e `..`, nunca sai da
raiz) em `fs` e `handle`, e o descritor raiz do `wasi:filesystem` passa a apontar para o `cwd`, então programas WASI também
veem o diretório certo. Um `chdir` só afeta o próprio processo e os filhos criados depois. No Core, o runtime de ring 3 avisa o
kernel por `SYS_CWD_SET` (75) e recebe o `cwd` inicial na entrada (`wire::Input.cwd`); o kernel guarda no processo e entrega
aos filhos. Na Linux Edition o `AppState` carrega o `cwd`.

**Alternativas.** `cwd` só no `sh` (sem herança): programas não veem o `cd`. Global por sessão: um `cd` mudaria processos em
paralelo.

**Consequências.** ABI aditiva (0.2.x); mudanças no `appvm`, `sorad`, SDK, runtime de ring 3 e kernel; gate `SH cd`.

## ADR-030 — Terminal de janela: grade ANSI, linha local e `sh --stdio` (U1) — ACEITO

**Contexto.** O terminal do Core é uma janela do kernel (grade 80×25 por processo, `term`), que só serve a programas
`term`. O `sh` e as ferramentas da Trilha U falam `wasi:cli`; precisam de uma janela comum, igual nas duas edições.

**Decisão.** `terminal` é um app de janela (appkit) que roda `sh --stdio` com `proc.spawn-io` e três canais
(entrada, saída, erro). Três peças: (1) `libs/term` (`sora-term`, `no_std`): grade de células com atributos, cursor,
histórico e interpretador de `\n \r \b \t` e CSI (cursor, apagar, SGR 16/256 cores, `?25`); `\n` vale CR+LF. (2) A disciplina de
linha é do terminal, como num tty canônico: eco na grade, Backspace, Ctrl+U/C/D/L, histórico ↑/↓; só Enter envia a linha. (3) `Host`
ganha `pty_open/write/read/alive/close_input` (canais do IPC; o glue implementa com o SDK). O `sh --stdio` lê linhas da entrada
padrão e escreve prompt e saída na padrão. Programas de tela cheia que usam `sora:app/term` direto (`edit`) não aparecem no
terminal de janela até ganharem um caminho por `wasi:cli` + ANSI.

**Gate.** `TERM app`: `terminal --selftest` segura as teclas até o primeiro prompt, executa um pipeline e registra a grade.

**Consequências.** Mesma janela nas duas edições sem ABI nova; a fonte é a Inter centrada em células de 9 px (não há fonte
monoespaçada embutida). O terminal do kernel (`shell`) continua até a troca do lançador.

## ADR-031 — Arquivos e compressão: `flate`, `archive` e extração segura (U3) — ACEITO

**Contexto.** `gzip`, `tar` e `unzip` leem arquivos de origem não confiável e escrevem na pasta pessoal; os erros clássicos são
fuga de diretório (`../`, caminho absoluto, link simbólico apontando para fora), bombas de compressão e arquivo meio escrito.

**Decisão.** (1) `libs/flate` (inflate com **limite de saída**, deflate LZ77 + Huffman fixo, gzip multimembro, CRC-32) e `libs/archive`
(tar ustar/pax/GNU, zip/zip64) são `no_std` e trabalham sobre bytes em memória; quem chama escolhe o teto (256 MiB por arquivo ou
entrada). (2) Todo nome vindo do arquivo passa por `safe::clean`: recusa `..`, caminho absoluto, letra de unidade, `\` e NUL; links
simbólicos, físicos e arquivos especiais **nunca** são criados (aviso e saída 2 no `tar`, 1 no `unzip`), logo não existe caminho que
atravesse um link. (3) Cada arquivo é gravado num temporário vizinho (`.nome.sora-tmp`) e renomeado; sem `rename` no host, grava
direto. O `rename` do app vem do `sora:app/sysinfo` (`sora_sdk::fs::rename`), por isso `tar` e `unzip` pedem a capability `sysinfo`.
(4) O CRC (e o tamanho) é conferido antes de gravar; uma entrada ruim não grava nada e as outras seguem. (5) Fuzz: alvos `flate`,
`tar` e `zip` em `sora-fuzz`, com a propriedade "nenhum nome aceito escapa da pasta" e "a saída respeita o limite".

**Alternativas.** Extrair em fluxo (menos memória, mas exige `read` incremental no fs). Criar links dentro da pasta de destino
(mais fiel ao GNU, mas abre a porta para fuga por link intermediário). Pedir `fs.rename` na ABI (mudança maior) em vez de usar
`sysinfo`.

**Consequências.** Sem `-z` de nível, sem `bzip2`/`xz`, sem zip cifrado, sem datas no `tar -c` (o fs do app não dá `mtime`);
arquivos acima do teto de memória não são suportados até haver leitura incremental.

## ADR-032 — Rede para apps: `sora:app/net` própria no lugar de `wasi:sockets` (U4) — ACEITO

**Contexto.** A D4 previa `wasi:sockets`. Ele depende de `resource`, `pollable` e fluxos assíncronos (`subscribe`,
`input-stream`), e o runtime do Core liga as interfaces à mão (canonical ABI sem `resource`). Os apps de linha de comando
(`nc`, `curl`, `ping`, `host`) só precisam de chamadas bloqueantes com prazo.

**Decisão.** (1) Interface própria `sora:app/net`, capability `net`, **síncrona e com prazo** (`timeout-ms`): `link`, `resolve`,
`ping`, `tcp-connect/listen/accept/send/recv`, `udp-bind/send-to/recv-from`, `close`. Sockets são `u32` do app (como `handle`),
fechados por `close` ou ao fim do app. Só IPv4. `tcp-recv` com lista vazia = fim do fluxo; prazo vencido = erro
`tempo esgotado`. (2) Contrato comum em `host-common::net` (trait `Net`, `Loop` em memória para testes e `Headless`); o Core liga
a pilha smoltcp (U4b) e a Linux Edition usa `std::net` (`ping` mede uma conexão TCP, pois ICMP exige privilégio). (3) Uma
capability futura `net-admin` cobrirá configuração (`ifconfig` que altera); a U4 só lê. (4) `wasi:sockets` pode vir depois como
camada sobre esta, se um dia o runtime passar a suportar `resource`.

**Alternativas.** `wasi:sockets` completo (muito mais superfície, `poll` em tudo). Sockets como `resource` WIT próprios (o mundo
deixaria de ser "plano").

**Consequências.** Servidor com vários clientes usa `tcp-accept` com prazo curto em laço (sem `select`); aceitável para as
ferramentas da U4/U6. Mudança de nome do campo: `datagram.source` (`from` é palavra reservada do WIT).

## ADR-033 — TLS 1.3 de cliente: rustls (API unbuffered) com provedor próprio fino (U5) — ACEITO

**Contexto.** A D5 previa `rustls` ou TLS próprio. O `rustls` com `std` não compila para `wasm32-unknown-unknown` (`UnixTime::now` não existe lá) e
o provedor de terceiros `rustls-rustcrypto` (0.0.2-alpha) usa `OsRng`/`getrandom`, que cairia em um aleatório sem a política de falha fechada da D6.

**Decisão.** (1) `libs/tls` (`sora-tls`, `no_std` + `alloc`) usa o `rustls` **sem `std`**, pela API *unbuffered* (`UnbufferedClientConnection`), encapsulada
em `Stream<T: Transport>`; relógio (`fn() -> u64`) e raízes (DER) são injetados. (2) Provedor de criptografia **próprio e fino**, derivado do código do
`rustls-rustcrypto` (MIT OR Apache-2.0, licenças copiadas): só TLS 1.3, só cliente (sem chaves privadas, sem QUIC, sem TLS 1.2); AES-128/256-GCM,
ChaCha20-Poly1305; X25519, P-256, P-384; verificação ECDSA, Ed25519 e RSA (PKCS#1 e PSS). (3) O aleatório vem de `entropy::set_source` e **falha fechado**:
sem fonte, ou com a fonte falhando (a syscall `random` sem hardware, U5a), nenhuma chave efêmera é gerada e o handshake nem começa. (4) Os crates RustCrypto
(`p256`, `p384`, `x25519-dalek`, `aes-gcm`, `chacha20poly1305`, `rsa`...) entram sem `getrandom` e com versões travadas no `Cargo.lock`.

**Alternativas.** `rustls-rustcrypto` como dependência (alpha, `OsRng`); implementar TLS do zero (muito código de segurança para manter); `rustls` com `std`
e patch no `rustls-pki-types` (patch a manter).

**Consequências.** Só TLS 1.3 (servidores só com 1.2 são recusados). Um app com TLS pesa ~1,5 MB (`curl`/`wget`). A verificação de certificados é a do
`rustls-webpki`; as raízes entram por `/etc/ssl/roots.bin` gerado pelo `xtask` (U5c), nunca commitadas. Testes de host contra um servidor rustls/ring (`libs/tls/tests`).

**Adendo (U5c).** As raízes chegam ao app por `sora:app/net.trust-roots` (e não por arquivo): o `fs` dos apps só enxerga a pasta pessoal, e `/etc/ssl/roots.bin`
vive na sysimg assinada (atualizada com o sistema). O xtask gera o arquivo a partir do `webpki-roots` (âncoras Mozilla, versão travada no `Cargo.lock`) e só
inclui a CA de teste em imagens assinadas com a chave de teste do repositório.

## ADR-034 — Identidade visual própria por tema, sem alterar as libs do vibeOS (I1) — ACEITO (parcial)

**Contexto.** O desktop usa `gfx`, `wm` e `ui` importados do vibeOS (ADR-021, MIT) e há dois toolkits (`libs/ui` e `vendor/vibeos/ui`) que a U8 pretende fundir. O pedido é que o SoraOS tenha identidade visual própria, distinta do vibeOS.

**Decisão (proposta).** (1) A identidade é um **tema**: tokens de paleta, tipografia, raios, espaçamentos e ícones num módulo único do `libs/ui`, lidos pelo `apps/desktop`, pelo `kernel/src/gui.rs` (bordas e barra de título) e pelo `libs/appkit`. (2) `vendor/vibeos/` continua importado inteiro e sem fork (ADR-021); se uma lib não aceitar parâmetro, a mudança entra como patch pequeno, listado em `vendor/vibeos/PATCHES` (a criar) e revisado a cada importação. (3) O tema só é aplicado depois da fusão dos toolkits da U8, ou junto dela, para não pintar duas vezes.

**Alternativas.** Substituir as libs vendored (descartada: perde os testes importados e a ADR-021); tema por arquivo em `/data` em tempo de execução (adiada: o tema fixo na imagem basta no começo).

**Consequências.** Sem mudança de ABI. A regressão visual é coberta pelo `E2E desktop`; um gate de captura do tema é proposta. Fica a decidir a paleta, a tipografia e os ícones.
**Atualização (I1, 2026-12-15).** Decidido: paleta "azul-noite" (fundo da animação de boot, acento ciano orbital) e a clara "alvorada"; tokens `radius`, `space` e `type_scale` em `libs/ui`. O `libs/ui` já era o toolkit do SORAOS (o "lagoon" verde-petróleo foi substituído), então os apps do `appkit` herdam o tema. A moldura das janelas vem do `vibe-wm` (vendor) e continua como estava; mudá-la pede o patch listado em `vendor/vibeos/PATCHES`, junto da U8.

## ADR-035 — `proc.kill` e `proc.kill-pid` com a capability `proc-admin` (I0) — ACEITO

**Contexto.** O `monitor` (U8) e um futuro `htop` precisam encerrar processos. As métricas por processo já existem (`sysinfo.procs`: pid, estado, CPU, memória), mas a ABI não
tinha como encerrar nada. Os identificadores são de dois espaços: `spawn` devolve o id do job (o de `wait`), e `sysinfo.procs` mostra o pid da tarefa no Core ou do host na Linux Edition.

**Decisão.** (1) `proc.kill(job)` encerra um filho do próprio app, pelo id de `wait`, e só pede `proc`. (2) `proc.kill-pid(pid)` encerra qualquer app pelo pid de `sysinfo.procs` e exige a nova
capability `proc-admin` (do monitor e de ferramentas do sistema); recusa o próprio chamador, o `compd`, o `init` e tarefas do kernel. (3) Um app encerrado termina com o resultado `o app foi encerrado` (código 1), igual
nas duas edições. (4) Core: `process::kill` da tarefa do app (syscalls 77 e 78). Linux Edition: interrupção por época do wasmtime, com uma bandeira por filho conferida a cada 5 ms; `kill-pid` não existe lá
(o pid é do host, e matar processos do Linux por um app WASM fora do modelo de capabilities), e devolve um erro explicativo.

**Alternativas.** Uma só função com `kill(pid)` (descartada: os dois espaços de id se confundiriam); matar pelo pid do host no `sorad` (descartada: sai do isolamento).

**Consequências.** ABI aditiva em 0.2.x; conformance `CONF i0`. Uma chamada bloqueada no host só vê o `kill` ao voltar (as esperas têm prazo). Sem `proc-admin` a chamada é capability negada.

## ADR-036 — Pacotes `.sorapkg` e índice assinado (I4a) — PROPOSTO
**Contexto.** O usuário quer baixar comandos que não fazem parte do Core (um `btop`, um `htop`), como no Redox. O Core só roda componentes WASM com um `app.toml`, e o sistema já confia em assinaturas ed25519 (sysimg, C9). Faltava o formato do que se baixa, e a regra de quem pode instalar o quê.
**Decisão.** (1) Um pacote é **um arquivo** `.sorapkg`: cabeçalho fixo de 192 bytes (magic, tamanhos, SHA-256 do `app.toml` e do componente, chave pública do editor e assinatura ed25519 sobre os 128 primeiros bytes), seguido do `app.toml` e do componente. Tamanho exato conferido; campos reservados zerados; limites de 4 KiB (manifesto) e 32 MiB (componente). (2) O repositório é um **índice assinado** (texto: canal, `generation` e uma linha por pacote com versão, tamanho, SHA-256 do arquivo e nome do arquivo) ao lado dos pacotes; assinatura sobre todo o texto, `generation` só cresce (anti-rollback). (3) **Confiança por chave**: só vale assinatura de chave presente na lista de editores confiáveis (a chave do sistema + as que o usuário adicionar em `/data/etc/pkg-keys`; a chave de teste fica só no repositório, como na sysimg). O índice e o pacote não precisam de TLS para serem seguros, mas o `pkg` usa `https://` quando houver (U5). (4) **Política de capabilities**: pacote nenhum recebe `update`, `proc-admin`, `storage` nem `wm`; a verificação recusa o pacote, e o nome do manifesto tem que ser o do índice (`[a-z0-9-]`, até 32, vira pasta). (5) Instalação em `/data/apps/<nome>/{app.toml,<nome>.wasm}` (mesmo formato de `/sys/apps`), sem sobrescrever app do sistema, só versão mais nova (`is_newer`), e confere tudo **antes** de gravar. O crate `libs/pkg` (no_std, sem rede nem disco) faz só a verificação; baixar e gravar é do app `pkg` (I4b, com a interface `sora:app/pkg` e a capability própria, ADR próprio quando entrar).
**Alternativas.** Um tar/zip com assinatura separada (descartado: duas peças que podem divergir, e o leitor de arquivos é mais código no caminho de confiança); confiar só no TLS (descartado: não protege contra espelho comprometido); uma assinatura por índice só, sem assinar cada pacote (descartado: o pacote avulso, baixado de outro lugar, ficaria sem prova).
**Consequências.** I4a entrega só o formato e a verificação, com 7 testes de host (todo byte alterado é rejeitado, chave desconhecida, política de capabilities, rollback do índice, pacote que não é o do índice). Ainda não há `pkg`, interface nova nem gate: isso é I4b. O Core roda os pacotes no wasmi; um `btop` de verdade precisa ser portado para `wasm32-unknown-unknown` e para o `sora:app/sysinfo`, o que é trabalho à parte.

## ADR-037 — `sora:app/pkg`: o app baixa, o host confia (I4b) — ACEITO
**Contexto.** O ADR-036 definiu o formato. Falta quem instala. Os apps não escrevem fora da pasta pessoal, e o kernel só tem cliente `http://` sem TLS (o `https://` vive nos apps, U5c).
**Decisão.** (1) Interface `sora:app/pkg` com a capability `pkg` (só o app `pkg`; pacote nenhum pode pedi-la): `index(bytes)`, `install(nome, bytes)`, `installed()`, `remove(nome)`, tudo em texto. **O app entrega bytes; o host confere e grava.** Assim o transporte (`http://` ou `https://`, pelo `net` que o app já tem) fica fora do caminho de confiança, e a Linux Edition e o Core usam o **mesmo** `sora_pkg::store::Repo`, que só enxerga o disco pelo trait `PkgFs`. (2) `install` só vale para um pacote do **último índice conferido** (hash do arquivo, tamanho, nome e versão batem); o índice guarda a maior `generation` já vista por canal em `/data/etc/pkg-state` (anti-rollback que sobrevive ao reinício). (3) Chaves de editor: a da sysimg mais as de `/data/etc/pkg-keys` no Core; só `<pkg>/etc/pkg-keys` na Linux Edition (ela não embute chave). (4) Instala em `/data/apps/<nome>/{app.toml,<nome>.wasm}`, o `app.toml` por último; falha de gravação apaga o que foi escrito. Nunca substitui app do sistema; só versão mais nova. (5) Core: syscall 79 (`pkg`, uma por operação, dados ≤ 16 MiB); `apps::app_dir(nome)` resolve `/sys/apps` antes de `/data/apps`, usado por `proc.run`, `proc.spawn` e `proc.list-apps`; o `.cwasm` nativo continua só em `/sys` (regra 8). Linux: `<pkg_dir>/apps` entra em `apps_dirs`. (6) Conformance `p1` (erros e leitura, iguais nas duas edições) + gates do Core `PKG install`, `PKG signature`, `PKG run` + testes de `sorad`.
**Alternativas.** O kernel baixar (descartado: duplicaria o TLS num lugar sem `std` e sem o repositório de raízes); a capability `fs` ganhar `/data/apps` (descartado: qualquer app poderia plantar código); uma syscall por função (descartado: uma com `op` basta, como `fs`).
**Consequências.** O Core aceita pacotes de até 16 MiB (o formato admite 32). Falta o app `pkg` de linha de comando (I4c): `pkg update/install/remove/list` com o `net`, e um gate `CLI pkg` contra um repositório de teste no xtask.

## ADR-038 — Atualização do sistema por canais e `https://` (I6) — ACEITO
**Contexto.** A C9b só baixava a imagem por `http://`, pelo kernel (sem TLS). O TLS vive nos apps (U5c), e a imagem do sistema (~49 MiB) não cabe no limite de memória de um app (64 MiB) se for baixada de uma vez.
**Decisão.** (1) Mesmo princípio do ADR-037: **o app baixa, o host confia.** A `sora:app/update` ganha, de forma aditiva (0.2.0), `check(canal, índice)`, `image-begin(tamanho)`, `image-write(pedaço)` e `image-commit()` (syscall 80 no Core). (2) Canais `stable` e `testing`: um índice assinado por canal, `os-<canal>`, no formato do ADR-036 com um item `sysimg`; a geração do índice é a da imagem. O kernel confere a assinatura com as chaves da sysimg (`SYSIMG_KEYS`), exige que o canal do índice seja o pedido e diz se a geração é maior que a em uso e a pendente. (3) O `check` guarda tamanho e SHA-256 do índice; se a imagem recebida tiver esse tamanho, o `commit` exige o mesmo SHA-256, antes de `sysimg::install` (assinatura, hashes, geração) — o índice amarra a imagem. (4) O cliente HTTP do coreutils passou a entregar o corpo em pedaços (sem juntar tudo), então o app mantém só ~256 KiB na memória; o kernel junta a imagem (até 64 MiB). (5) O app `update` virou uma ferramenta do coreutils: `update`, `update channel`, `update check`, `update upgrade [--channel c] [URL]` e `update URL` (`http://` pelo kernel, `https://` em partes). (6) `pkg upgrade` atualiza os pacotes instalados com versão mais nova no índice.
**Alternativas.** TLS no kernel (descartado: o mesmo motivo do ADR-037); baixar a imagem inteira no app (descartado: estoura o limite de memória).
**Consequências.** Vale no próximo boot, como antes; a geração só sobe (rollback é recusado pela sysimg). A Linux Edition responde que a atualização é do Core. Ficam para depois (precisam do `init`, U6): página em Configurações, aviso na barra e agendamento. Gates `UPD channel` (índice adulterado, de outro canal, imagem que não confere, instalação por http) e `UPD https` (instalação por TLS; CA desconhecida e nome errado são recusados).

## ADR-039 — Instalador do Core: layout GPT, escrita em disco e boot instalado (I5) — ACEITO (a verificar em PC real)
**Contexto.** Hoje o Core roda de um pendrive (bootloader + kernel + ramdisk com a sysimg) ou, nos gates, de um disco A/B virtio sem tabela de partições. Instalar num PC pede uma tabela GPT, uma ESP que o firmware enxergue, os slots A/B, o `/data` e escrita em disco: só o virtio escreve; NVMe e AHCI do kernel são só leitura.
**Decisão (proposta).** (1) Layout fixo, planejado por `sora_parts::layout::plan`: GPT com `SORA-ESP` (FAT32, 128 MiB), `SORABOOT` (1 MiB, bloco de controle), `SORA-SLOT-A` e `SORA-SLOT-B` (o dobro da imagem, mínimo 16 MiB) e `SORA-DATA` (o resto, vibe-fs, mínimo 64 MiB); alinhamento de 1 MiB; GUIDs de tipo próprios para controle, slot e dados. (2) `gpt_blocks` monta MBR protetora, GPT primária e reserva sem montar o disco na memória. (3) Fases seguintes: FAT32 com nomes longos (o `kernel-x86_64` da ESP não é 8.3); interface de escrita em disco com capability própria e trava que recusa o disco de boot; escrita em NVMe e AHCI; o kernel achar o A/B dentro das partições; app `installer` com idioma, teclado e fuso (grava `/data/etc/locale.conf` e as preferências).
**Alternativas.** Instalar sem GPT (descartada: o firmware UEFI exige ESP numa GPT); um slot só (descartada: perde o rollback do ADR-018).
**Consequências.** I5a (planejamento e GPT) e I5b (FAT32 com nomes longos) estão prontas, com testes de host. **I5c (escrita para apps):** `storage.write(disk, lba, data)` é aditivo em `sora:app/storage@0.2.0` e exige a capability nova `disk-write` junto com `storage` (proibida a pacotes; só o instalador a terá). O kernel recusa antes de qualquer E/S: tamanho que não é múltiplo de 512, mais de 256 setores, fora do disco e **disco protegido** — vale `scratch` e discos sem marcador (`vdN`, e na I5d `sdN`/`nvN`); ficam protegidos `sys` (disco A/B em uso), `upd`, `data`, os discos de teste e **todo** USB (o pendrive de boot é USB). `disks` passa a informar `read-only` de verdade. Syscall 81; Linux Edition: `--disk-rw IMG`. Gates `DISK guard` e `CONF i5c`. **I5e:** o kernel monta o sistema do disco instalado (partição `SORABOOT` na GPT; slots em setores absolutos) quando **não** há ramdisk; com ramdisk (pendrive de instalação/live) o disco instalado é ignorado, então a ESP instalada não leva ramdisk. **I5d:** AHCI e NVMe ganharam escrita com flush. Sem uma identidade do disco de boot, a trava protege todo disco que já tem o layout SORAOS (partição `SORA-*` ou `SORABOOT`), exceto o reivindicado pelo primeiro `write` desta execução (o instalador grava a GPT e depois o conteúdo); reinstalar sobre uma instalação antiga exige apagá-la antes por outra ferramenta. Escrever em NVMe/AHCI real é o maior risco e só tem gate no QEMU; antes de uma versão estável, testar num PC de verdade. **I5f-2/3 (instalação):** a biblioteca `sora-install` grava GPT, ESP, slot A em streaming, `/data` e o controle **por último**; o app `install` baixa o repositório (índice `os-<canal>` assinado, agora com `kernel`, `bootloader` e `boot-json`; `update.files` devolve a lista conferida) e confere cada arquivo por SHA-256 antes de gravar. O teto de tamanho por item do índice passou a ser parâmetro (`verify_index_max`): o de pacote (32 MiB) recusaria a imagem real do sistema. Gate `INSTALL write` (200/200). **I5f-4:** `cargo xtask install-test` sobe o QEMU/OVMF só com o disco instalado (sem ramdisk) e o kernel monta `/sys` e `/data` pelo layout GPT: gate `INSTALL boot`. **I5g (tela):** o app `installer` (`libs/appkit/src/installer.rs`) é só a interface: repositório e canal, disco (só os graváveis, com ↑/↓), idioma, teclado, fuso, confirmação explícita de que o disco será apagado e barra de progresso. Quem instala continua sendo o programa `install`, que a janela roda como filho (`pty`, como o Terminal) e acompanha pela saída (`conferindo o canal`, `baixando …`, `progresso N%`, `instalado no disco …`, `install: <erro>`), então a gravação, os hashes e o controle por último têm um dono só. Idioma, teclado e fuso valem já na sessão (como nas Configurações). Durante a gravação a janela não fecha. Gate `INSTALL gui` (201/201): cliques e teclas reais instalam em `sd2` e o kernel confere o disco. **Pendente:** um teste em PC de verdade (hardware real); até lá o ADR vale como aceito para o desenho, não para o hardware.

## ADR-040 — Layout do workspace: `libs/*` único, `sora-*` e `sora_ui::kit` — ACEITO (a verificar em PC real)
**Contexto.** O usuário definiu o `Cargo.toml` raiz e a arquitetura do projeto: tudo que é biblioteca em `libs/<nome>` com crate `sora-<nome>`, `boot/efi`, `kernel`, `xtask` e `user/*`, perfis `dev`/`release` únicos e `default-members = ["xtask"]`. O repositório tinha as bibliotecas do vibeOS em `vendor/vibeos/` (`vibe-*`), dois toolkits de interface (`libs/ui` dos apps e `vibe-ui` dos widgets) e as fontes em `vendor/assets`.
**Decisão.** (1) `vendor/vibeos/{fs,gfx,proto,wm}` viram `libs/*` e os crates passam de `vibe-*` a `sora-*`; `vendor/` deixa de existir. (2) `vibe-ui` vira o `libs/ui` (`sora-ui`, `no_std`); o toolkit antigo dos apps WASM mora em `sora_ui::kit`, atrás da feature `kit` (traz `fontdue` e `std`; os apps `desktop` e o `sora-appkit` a ligam). Os nomes de tipo não se fundem (`Icon`, `Fonts`, `Theme` existem nos dois): cada toolkit fica no seu módulo até a U8. (3) `vendor/assets/{fonts,etc}` vão para `assets/`, de modo que os caminhos relativos dos `include_bytes!` (`../../../assets/…`) continuam valendo depois da mudança. (4) Crates novos e vazios, para fixar o layout: `libs/{abi,fdt,http,html,json,agent,net,crypto,ssh,rt,app}` e `boot/efi` (`Cargo.toml` + `lib.rs` `no_std`; regra 3: não entram no kernel sem gate). (5) O `Cargo.toml` raiz segue a lista do usuário e acrescenta os membros que já existiam (`host-common`, `sorad`, `fat32`, `appvm`, `parts`, `ext4`, `ntfs`, `gpu`, `sysimg`, `pkg`, `splash`, `install`, `compositor`, `coreutils`, `sh`, `fuzz`) e as dependências do workspace (`anyhow`, `wasmtime`, `wit-component`, `wat`). `user/*` é membro, mas `user/appvm`, `user/compositor` e `user/aot` continuam em `exclude` (alvo `x86_64-unknown-none`, compilados pelo `xtask`).
**Alternativas.** Só criar as pastas e manter `vendor/vibeos` (descartada: o layout pedido não teria os crates reais); fundir os tipos dos dois toolkits (descartada: reescreve todos os apps e os 202 gates numa só mudança).
**Consequências.** Perfil `release` com `lto = "fat"` e `codegen-units = 1`: a primeira compilação demora mais. O cargo ignora `panic = "abort"` no perfil de teste, então os testes de host não mudam. O `kernel` passa a usar o `Cargo.lock` da raiz. O perfil `[profile.release.package.web]` ainda não casa com nenhum pacote (aviso do cargo; o app `web` não existe). Os 5 crates vindos do vibeOS mantêm o `README.md` e o `LICENSE` de origem.


## ADR-041 — Redimensionar janelas e rolagem da roda (ABI 0.2.0, aditivo)

**Contexto.** Maximizar ou arrastar a borda de uma janela mudava só o quadro do compositor: o app seguia desenhando no tamanho antigo (conteúdo no canto superior esquerdo). Também não havia rolagem por roda do mouse nem PageUp/PageDown no terminal.
**Decisão.** (1) Novo evento `resize` (`EventKind::Resize = 6`, x=largura, y=altura) e nova função `surface.resize(surface, w, h)` no WIT; syscall 82 (`SYS_GFX_RESIZE`) no Core. O WM manda `Configure`, o `compd` avisa o kernel (`FromComp::Resize`), o app chama `surface.resize` e apresenta um quadro do tamanho novo; o kernel aloca 2 buffers novos e manda `ToComp::Resize`. Recusado para superfícies com swapchain ou emprestadas. (2) `ToComp::Create` ganha `resizable`: só apps que tratam `resize` (hoje o `terminal`, ver `resizable_app` em `kernel/src/gui.rs`) têm botão de maximizar e bordas. (3) Novo evento `scroll` (`EventKind::Scroll = 7`, x/y em pixels, positivo = para o fim): virtio-input `REL_WHEEL`/`REL_HWHEEL` e `BTN_GEAR_UP/DOWN` (roda do tablet do QEMU), 48 px por clique, até `Input::Scroll` do appkit. (4) O lançador mostra só os 6 apps principais (Terminal, Arquivos, Editor, Calculadora, Monitor, Configurações) e um ícone "Other apps" com os demais (`AppEntry::other`).
**Alternativas.** Redimensionar por escalonamento do quadro (descartada: borra e não muda a grade do terminal); tornar todos os apps redimensionáveis já (descartada: seus layouts são constantes).
**Consequências.** ABI segue 0.2.0 (só acrescenta). Os demais apps do appkit ficam de tamanho fixo até ganharem layout elástico. Gate `TERM resize` (regra 3). O mapeamento da roda do tablet do QEMU para `BTN_GEAR_*` ainda não foi confirmado numa máquina real.


## ADR-042 — Capability `power` e `power.off`: o app `poweroff` (ABI 0.2.0, aditivo)

**Contexto.** Só o menu "Desligar" do desktop desligava o computador. Faltava o comando `poweroff` de um shell (item do plano v4, paridade com o vibeOS).
**Decisão.** (1) Capability nova `power` e interface WIT `power` com `off: func() -> result<_, string>`; syscall 83 (`SYS_POWER_OFF`) no Core. O kernel confere a capability e levanta o mesmo pedido do menu (`gui::request_power_off`, atendido pelo laço de entrada, que sai do QEMU/desliga). (2) Só o app `poweroff` tem a capability; ela está em `FORBIDDEN` de `libs/pkg`, então pacote instalado nunca a recebe, e o `sh` não a tem (ele só roda o app). (3) Na Linux Edition o `off` devolve o erro "a Linux Edition não desliga o computador: use o desligar do Linux": ela roda como programa dentro de um Linux. (4) Sem `reboot` por ora (hoje o menu trata os dois como desligar).
**Alternativas.** Embutir `poweroff` no `sh` (descartada: daria `power` ao shell, que roda scripts); capability "genérica" de sistema (descartada: poder demais num nome só).
**Consequências.** ABI segue 0.2.0 (só acrescenta). Gate `POWER off` (modo de teste `gui::set_power_dry_run`, que conta o pedido sem desligar). Teste da Linux Edition: `poweroff_is_refused_on_linux_edition`. Um app com `power` desliga a máquina sem confirmação: por isso só o do sistema a tem.

## ADR-043 — `sora-crypto`, `sora-http` e `sora-abi` saem da reserva (ADR-040)

**Contexto.** O ADR-040 deixou `libs/crypto`, `libs/http`, `libs/abi` e `libs/tls` como crates reservados. O `libs/tls` já tem código próprio (cliente TLS 1.3 sobre rustls, ADR-033, usado por `curl`/`wget`/`xtask`/`fuzz`). O vibeOS (projeto do mesmo autor) tem `sora-crypto`, `sora-http` e `sora-tls` próprios, já testados.
**Decisão.**
1. `sora-crypto` e `sora-http` vêm do vibeOS, sem mudança de código: `no_std`, sem `alloc` no crypto (SHA-2, HMAC, HKDF, ChaCha20-Poly1305, AES-GCM, X25519, Ed25519, verificação ECDSA P-256/P-384 e RSA, CSPRNG, `zeroize`); URL, DNS, `net.conf`, cliente HTTP/1.1, push e SSE no http. Só o `Cargo.toml` mudou (licença do workspace, descrição).
2. `sora-abi` foi escrito do zero para o x86_64 do SORAOS (o do vibeOS descreve a ABI do aarch64, que não serve aqui). Reúne os números das 84 syscalls, os erros, os direitos de handle, os limites e os formatos. O kernel (`process/syscall.rs`) e o `user/appvm` passam a usar essas constantes em vez de ter cópias; mudar um número agora é mudar um lugar só.
3. `libs/tls` **fica como está** (rustls). O `sora-tls` do vibeOS (X.509 próprio, 12,9 mil linhas) não entra por enquanto; trocar exigiria reescrever `curl`, `wget`, `xtask` e `fuzz`.
**Gate / testes (regra 3).** `sora-abi` está ligado ao kernel: gate `ABI table` (tabela sem buracos e limites/direitos iguais aos do kernel). `sora-crypto` e `sora-http` ainda **não** estão ligados a nada no Core nem em app: entram só com testes no host (crypto: unitários, RFCs 4231/5869/8032/8439, Wycheproof de hash/MAC/KDF/ChaCha/X25519/Ed25519, speccheck, estruturais; http: URL, DNS, netconf, HTTP, streams).
**Limites conhecidos.** (a) Os comentários e a documentação dessas duas libs seguem em inglês (código importado; a regra de português vale para o código novo). (b) A inspeção de tempo constante do assembly que o vibeOS documenta foi feita em **aarch64**; no x86_64 do SORAOS **não foi refeita**. (c) Ficaram no vibeOS os vetores grandes (NIST CAVP, Wycheproof de AES-GCM/ECDSA/RSA, oráculos, ~28 MB) e os testes que dependem deles; os testes de pilha (`stack_residue`) são só aarch64.
**Consequências.** `docs/abi.md` ganha a seção "Syscalls". Antes de ligar `sora-crypto` a algo (ex.: sshd, TLS próprio), trazer os vetores restantes e refazer a inspeção de tempo constante no x86_64.

## ADR-044 — `sora-rt` sai da reserva: runtime dos processos nativos de ring 3

**Contexto.** `libs/rt` era um crate reservado (ADR-040). O `user/compositor` e o `user/appvm` têm cada um suas cópias de syscalls e de heap. O `vibe-rt` do vibeOS é um runtime completo, mas para aarch64 (`svc #0`) e uma ABI (canais com handles, VMO, futex, threads, sockets, registro de serviços, segredos) que o Core não tem.
**Decisão.** `sora-rt` é escrito sobre a ABI x86_64 atual (`int 0x80`, `sora-abi`): syscalls, `Error`, heap global, `entry!` e pânico, processo, E/S, canais, handles e mapeamentos, arquivos, relógio, aleatório, framebuffer e entrada. Do `vibe-rt` vêm o `lineedit` e o codificador `msg` (sem handles). Não entram os módulos que dependem de syscalls inexistentes (`thread`, `sync`, `service`, `vmo`, `net`, `tls`, `secret`, `initctl`, `session`, `tty`, `env`, `cli`, `sysinfo`). Heap e pânico só existem com `target_os = "none"`.
**Gate / testes (regra 3).** Só testes no host, com um kernel simulado, como no ADR-043. **Nenhum binário usa a lib ainda**: o primeiro consumidor natural é o `compd`, e a troca entra com os gates `COMPD *`.
**Consequências.** `sora-abi` ganha `fs_op::RENAME` (o kernel já aceitava) e a documentação passa a dizer `int 0x80` (dizia `syscall`, que o kernel não usa).

## ADR-045 — `sora-app` importado do vibeOS, só a parte pura ligada

**Contexto.** O `libs/app` era reservado. O `sora-app` do vibeOS é a cola de **programas nativos** com o compositor (conecta pelo registro de serviços, buffer em VMO, laço com `wait_many`, timers, diálogos). Não é o mesmo que o `sora-appkit`: este roda apps **WASM** sobre a ABI `sora:app` e o toolkit `kit`; aquele serve programas nativos sobre `sora-proto` + `sora-ui` (retido). Hoje o Core não tem apps nativos de janela (só o `compd`, que é o compositor).
**Decisão.** Os 7 arquivos entram em `libs/app`. `convert` (eventos proto↔ui) e `format` (tamanhos e datas) compilam e têm teste no host. `conn`, `context`, `run` e `dialogs` ficam na feature `native` (desligada), porque exigem no `sora-rt` serviços, VMO, `wait_many`, timers e futex, que o Core não tem (cada um é syscall nova).
**Gate / testes (regra 3).** Sem gate: nada usa a lib. Testes do host só em `format`.
**Consequências.** `sora-appkit` não muda. Decidir depois se o `kit` e o `ui` retido viram um toolkit só (plano v4, `ui`). Mudanças locais: nome do sistema nos comentários.
