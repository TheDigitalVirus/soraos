# ABI de apps

## Estado: `sora:app@0.2.0` (marcos A0 + A1 + A1c + A2a + A2b + A2c + A3a + C6b + A4a + A4b-1 + A5)
Arquivo: `wit/sora-app/world.wit`. Mundos: `app` (mínimo) e `gui-app` (completo: `app` +
`surface` + `input` + `term` + `fs` + `proc` + `storage`). Objetos do host por identificador `u32` (ADR-009).

| Interface | Função | Capability |
|---|---|---|
| `log` | `log(level, message)` | `log` |
| `host` | `get-info() -> info { edition, abi-version, app-name }` | — |
| `surface` | `create(title, w, h) -> result<u32, string>` | `gfx` |
| `surface` | `present(id, pixels: list<u8>, damage: list<rect>) -> result<_, string>` | `gfx` |
| `surface` | `destroy(id)` | `gfx` |
| `surface` | `create-swapchain(id, count 2..=4)`, `acquire-next(id) -> option<u32>`, `write-buffer(id, buffer, offset, data)`, `commit(id, buffer, damage)` (ADR-024; aditivo) | `gfx` |
| `surface` | `commit-fenced(id, buffer, damage, acquire-fence)`, `poll-release(id) -> option<u32>`, `create-fence`, `signal-fence`, `fence-signaled`, `destroy-fence` (ADR-024, degrau 2; aditivo) | `gfx` |
| `input` | `poll() -> option<event { kind, surface, code, x, y }>`, `wait(timeout-ms) -> option<event>` (C6b); ponteiro: `code` 1 esquerdo, 2 direito, 3 meio | `input` |
| `term` | `write(text)`, `size() -> tuple<u32, u32>`, `read-line() -> option<string>`, `read-key() -> option<key>` | `term` |
| `fs` | `read`, `write`, `list-dir -> list<dir-entry>`, `mkdir`, `remove` (todos `result<_, string>`) | `fs` |
| `handle` (H1) | `open(path, rights, create) -> u32`, `read(h, offset, len)`, `write(h, offset, data) -> u32`, `size`, `dup(h, rights)`, `close`. Direitos `read`=1, `write`=2, `dup`=4, `transfer`=8; `dup` só diminui e exige `dup`; handle fechado nunca volta a valer; até 64 abertos. Regras em `libs/host-common/src/handle.rs` (iguais nas duas edições); no Core o arquivo é o da pasta pessoal pelo `fs` do kernel. SDK: `sora_sdk::file::File` | `fs` |
| `ipc` +`send-handle`/`recv-handle` (H1) | `send-handle(end, h, rights)` passa um handle de arquivo pela fila do canal (exige `transfer` em `h`; o destinatário fica com `h & rights`, nunca mais; o remetente mantém o seu); `recv-handle(end, timeout-ms) -> option<u32>`. Mensagem de handle é de outro tipo que bytes: `recv` com handle na frente e `recv-handle` com bytes na frente dão erro e a mensagem fica. Regras em `libs/host-common/src/{ipc,handle}.rs`; Core: syscalls 52–53 | `ipc` + `fs` |
| `ipc` +`send-surface`/`recv-surface` (H1) | `send-surface(end, surface, rights)` passa uma superfície; `rights` = `present` 1, `destroy` 2, `transfer` 4; o destinatário fica com `direitos & rights` (nunca mais) e recebe um id local emprestado (bit 31) que vale em `surface.present`/`destroy`; sem `destroy`, `destroy` só solta o id; a janela e a entrada continuam do dono. O dono passa qualquer superfície sua; quem recebeu só passa adiante com `transfer`. `recv-surface(end, timeout-ms) -> option<u32>`; até 16 emprestadas. **Só no Core** (Linux Edition: "indisponível nesta edição") | `ipc` + `gfx` |
| `proc` | `run(name, args: list<string>) -> result<_, string>`, `list-apps() -> list<string>` | `proc` |
| `storage` | `disks() -> list<disk-info>`, `read(disk, lba, count) -> result<list<u8>, string>`; `write(disk, lba, data) -> result<_, string>` (I5c, só discos não protegidos) | `storage`; `write` também `disk-write` |
| export | `run() -> result<_, string>` | — |

### Subconjunto WASI 0.2.12 (A1c, ADR-010) — sem capability
| Interface | Funções | Observações |
|---|---|---|
| `wasi:cli/environment` | `get-arguments`, `get-environment`, `initial-cwd` | `args[0]` = nome do app; ambiente sempre com `SORA_EDITION` (`linux`/`core`); cwd = `none` |
| `wasi:cli/exit` | `exit`, `exit-with-code` | código 0 = sucesso; outro → erro "o app saiu com código N" |
| `wasi:clocks/monotonic-clock` | `now`, `resolution` | `subscribe-*` → trap ("pollables") |
| `wasi:clocks/wall-clock` | `now`, `resolution` | UTC |
| `wasi:random/random` | `get-random-bytes` (≤ 64 MiB), `get-random-u64` | Core: SHA-256 em modo contador semeado por RDRAND/virtio-rng; **sem entropia de hardware dá erro** (falha fechado, U5a) |

### Terminal e arquivos (A2a, ADR-011)
- `term.read-line` bloqueia até Enter; `none` = fim da entrada. Linux: stdin.
  Core: janela de terminal 80×25 no compositor (teclados US e ABNT2 com shift, AltGr e teclas mortas, pela preferência `layout`; idioma pela preferência `language`).
- `fs` vê só a pasta pessoal do usuário; `/` = raiz dela. Nomes 8.3 em
  minúsculas (`[a-z0-9_-]`, base ≤ 8, ext ≤ 3), profundidade ≤ 8, arquivos ≤ 16
  MiB, listagem em ordem alfabética. Mensagens de erro iguais nas duas edições
  (`não existe: X`, `caminho inválido: X`, `pasta não está vazia: X`, ...).

### Teclas cruas e ANSI (A2c, ADR-013)
`read-key` devolve `key { code: key-code, ch: char, ctrl: bool }` sem eco
(`key-code`: character, enter, backspace, delete, tab, escape, setas, home,
end, page-up, page-down; Ctrl+S = `{character, 's', true}`). `write` aceita o
subconjunto ANSI `ESC[2J`, `ESC[H`, `ESC[l;cH`, `ESC[K`, `ESC[7m`, `ESC[0m`,
`ESC[?25l/h` nas duas edições; o resto é ignorado.

### Executar apps (A2b, ADR-012)
`proc.run` executa o app até o fim, no mesmo terminal e pasta pessoal; o filho
usa as capabilities do próprio manifesto; até 4 níveis. Erros:
`app não encontrado: x`, `o app saiu com código N`, o `err` do próprio app,
`o app usou 'cap' sem a capability`, `trap: ...`, `apps aninhados demais`.

### Iniciar sem esperar e canais entre apps (A4a, ADR-015)
- `proc.spawn(nome, args, pontas) -> result<u32>`: inicia o app e volta na
  hora; o filho não herda o terminal (tem o próprio, se usar `term`). As
  pontas passadas mudam de dono e aparecem em `ipc.inherited()` do filho.
  Até 16 filhos não esperados por app.
- `proc.wait(id, prazo-ms) -> option<result>`: `none` = rodando; `some` =
  terminou (mesmas mensagens de `run`). Id que não é filho:
  `processo inexistente: N`.
- `proc.kill(job) -> result<_, string>` (I0, ADR-035): encerra um filho iniciado com `spawn`/`spawn-io` (mesmo id de `wait`); só pede `proc`. O filho para ao voltar
  ao código WASM; `wait` devolve `err("o app foi encerrado")` (código 1). Quem não é filho: `err("processo inexistente: N")`. Linux Edition: interrupção por época do wasmtime
  (uma chamada bloqueada no host termina antes, por prazo).
- `proc.kill-pid(pid) -> result<_, string>` (I0): encerra qualquer app pelo `pid` de `sysinfo.procs`; exige a capability **`proc-admin`**. Recusa o próprio chamador e
  serviços (`compd`, `init`): `não é possível encerrar o processo N`. **Só no Core**: na Linux Edition o `pid` é do host e a chamada devolve
  `encerrar por pid só existe no SORAOS Core`. SDK: `sora_sdk::proc::{kill, kill_pid}`. Conformance: `conformance/i0/`.
- `ipc` (capability `ipc`): `channel() -> (a, b)`, `send(ponta, bytes)`,
  `recv(ponta, prazo-ms) -> option<bytes>`, `close(ponta)`, `inherited()`.
  Pontas numeradas por app (1, 2, ...); até 64 por app; mensagens até 64 KiB,
  até 64 na fila de cada ponta. Quando um app termina, as pontas dele fecham:
  o outro lado recebe o que restou e depois `canal fechado`. Outros erros:
  `ponta inválida: N`, `fila cheia (máximo 64 mensagens)`,
  `mensagem grande demais (máximo 65536 bytes)`, `pontas demais (máximo 64)`.
  Regras em `libs/host-common/src/ipc.rs` (o mesmo código nas duas edições).

### Gerência de janelas (A4b, ADR-016)
`wm` (capability `wm`, só para o desktop shell): `windows()` lista as janelas
de todos os apps de trás para a frente (`id` global, `app`, `title`,
`focused` = a da frente); `focus(id)` traz para a frente (erro
`janela inexistente: N`); `screen-size()`; `desktop()` cria a área de trabalho
(superfície do tamanho da tela, sem moldura, atrás de tudo, recebe os cliques
fora das janelas e o teclado quando não há janelas; uma por vez:
`a área de trabalho já existe`). Regras em `libs/host-common/src/wm.rs`. Linux
(sem compositor até a L1): registro compartilhado, tela fixa de 1280×800.

### GPU (A5, ADR-017)
`webgpu` (capability `gpu`; `present` também pede `gfx`): subconjunto do
WebGPU com shaders **WGSL**. `request-device()` liga a GPU do app (as outras
funções antes dele: `sem device: chame request-device`);
`create-shader-module(wgsl)` (erro com a mensagem do compilador e a linha),
`create-buffer(size, usage)` (bits do WebGPU: copy-dst 8, index 16, vertex 32,
uniform 64, storage 128), `write-buffer`, `create-texture(w, h, format)`
(`rgba8unorm`, `bgra8unorm`, `depth32float`), `create-render-pipeline(shader,
vs, fs, buffers, state)`, `create-bind-group(pipeline, group, entries)`
(layout automático), `create-command-encoder`, `begin-render-pass` /
`set-pipeline` / `set-bind-group` / `set-vertex-buffer` / `set-index-buffer` /
`draw` / `draw-indexed` / `end-render-pass`, `submit` (erros de gravação
voltam aqui, como no WebGPU), `read-texture`, `present(texture, surface)` e
`destroy`. Implementação única em `libs/gpu` (naga + interpretador +
rasterizador), no runtime de ring 3 do Core e no `sorad`. Limites: textura
≤ 4096², buffer ≤ 16 MiB, 96 MiB por app, 2^20 vértices por draw, 200 mil
passos por invocação de shader. SDK: `sora_sdk::gpu` (com `RenderPass`).
Demo: `apps/cube`.

### Atualização do sistema (C9b, ADR-019)
`update` (capability `update`, só o app `update`; só no Core):
`status() -> result<boot-status>` (`slot` "A"/"B"/"ramdisk", `generation`,
`fell-back`, `staged` = geração à espera do próximo boot, 0 = nenhuma);
`install(url) -> result<installed>` baixa por `http://` (sem TLS: a imagem é
conferida pela assinatura), confere tudo e grava no slot inativo; bloqueia
até terminar. Erros com o motivo (`download: ...`, `hash não confere`,
`a atualização não é mais nova que o sistema atual`, ...). Na Linux Edition:
`atualização do sistema só existe no SORAOS Core`. SDK: `sora_sdk::update`.
I6 (ADR-038, aditivo): `check(canal, índice) -> string` (`canal geração tamanho sha256 arquivo novo|atual`), `image-begin(tamanho)`, `image-write(pedaço)`, `image-commit() -> installed`; o app baixa (http/https) e o host confere assinatura, SHA-256 do índice e geração.
I5f (ADR-039, aditivo): `files(canal, índice) -> string`, uma linha `nome tamanho sha256 arquivo` por item do índice assinado (`sysimg`, `kernel`, `bootloader`, `boot-json`); o instalador baixa cada arquivo e confere tamanho e SHA-256 contra elas. SDK: `sora_sdk::update::files`; `storage.write` em `sora_sdk::storage::write`.
`pkg` (capability `pkg`, só o app `pkg`; aditivo, 0.2.0; ADR-037): `index(bytes)`, `install(nome, bytes)`, `installed()`, `remove(nome)`, em texto. O app baixa
(`net`) e entrega os bytes; o host confere assinatura ed25519, hashes, política de capabilities (`update`, `proc-admin`, `storage`, `wm`, `pkg`, `disk-write` proibidas) e
anti-rollback, e grava em `/data/apps/<nome>/`. SDK: `sora_sdk::pkg`.

### Rede (U4, ADR-032)
`net` (capability `net`; todo o resto é síncrono e com prazo `timeout-ms`, 0 = não esperar; só IPv4; sockets são `u32`):
`link() -> result<link-info>` (`up`, `address` com prefixo, `gateway`, `dns`, `mac`; vazios se não há);
`resolve(nome, prazo) -> result<string>` (endereço literal volta igual); `ping(host, prazo) -> result<u32>` (ms);
`tcp-connect(host, porta, prazo)`, `tcp-listen(porta)`, `tcp-accept(escuta, prazo)` → `result<u32>`;
`tcp-send(sock, dados) -> result<u32>` (bytes aceitos, pode ser menos); `tcp-recv(sock, max, prazo) -> result<list<u8>>`
(vazia = o outro lado fechou); `udp-bind(porta)`, `udp-send-to(sock, host, porta, dados)`,
`udp-recv-from(sock, max, prazo) -> result<datagram>` (`source`, `port`, `data`); `close(sock)`. `trust-roots() -> result<list<u8>>` (raízes de confiança do TLS, formato `roots.bin` do `sora-tls`; U5c). Erros em português
(`tempo esgotado`, `conexão recusada`, ...). Sem rede no host: `rede indisponível neste sistema`. SDK: `sora_sdk::net`
(`Stream`, `Listener`, `Udp`, fecham ao descartar). Conformance: `conformance/u4/net.wat`.

Apps continuam compilando para `wasm32-unknown-unknown` (wit-bindgen com
`generate_all`); o SDK expõe `env`, `time`, `random`, `process::exit`.
Regras de `surface` (iguais nas duas edições): dimensões 1..=8192, até 16
superfícies vivas, `present` com exatamente `w*h*4` bytes BGRA8, dano dentro
da superfície; violações são `err`, não trap. Sem capability = trap.

## Manifesto (`app.toml`)
```toml
name = "hello"
version = "0.1.0"
abi = "0.2.0"          # major.minor precisa bater com o host (fase 0.x)
capabilities = ["log", "gfx", "input"]   # conforme o que o app usa
capabilities = ["log"]
```
Parser em `libs/host-common/src/manifest.rs` (subconjunto de TOML, sem deps, `no_std`).
Campo desconhecido ou capability desconhecida = erro.

## Implementações da ABI
| Edição | Onde | Como |
|---|---|---|
| Linux | `linux/sorad` | wasmtime + `bindgen!` do mundo `gui-app`; gráficos headless (A1a) |
| Core | `libs/appvm` (crate `sora-appvm`, `no_std`) | wasmi; extrai o módulo principal do componente e implementa a ABI canônica à mão (ADR-008). `log`, `host`, `surface`, `input` e o subconjunto WASI (`wasi.rs`); gráficos, entrada, relógios e aleatório via trait `Platform` (`Syscalls` no ring 3, `Headless` nos testes) |

ABI canônica usada pelo `appvm` (A0):
- `log(level: i32, ptr: i32, len: i32)`
- `get-info(retptr: i32)` → record em `retptr`: `edition u8 @0`, `abi ptr/len @4/@8`,
  `app-name ptr/len @12/@16`; strings alocadas no app via `cabi_realloc(0,0,1,len)`.
- `run() -> i32` (ponteiro): `disc u8 @0` (0 ok, 1 err), `err ptr/len @4/@8`;
  depois chama `cabi_post_run` se existir.
- Limites: fuel por execução, memória linear ≤ 64 MiB, strings ≤ 64 KiB.
- No kernel, cada app roda num **processo de ring 3** que executa o runtime
  `/sys/bin/appvm` (C5d-2). Protocolo kernel ↔ runtime: `sora_appvm::wire`.

## Como adicionar uma interface/capability
1. WIT em `wit/` (nova interface ou nova versão do pacote).
2. Variante em `host-common::Capability` (+ `parse`/`as_str`).
3. Apps de teste em `conformance/<marco>/` + teste no `sorad`.
4. Implementar no `sorad` **e** no `libs/appvm` (ABI canônica à mão), com o
   mesmo caso de conformance nos testes dos dois e no gate `CONF <marco>`.
5. Wrappers no `sora-sdk`.

## Escrevendo um app
```rust
use sora_sdk::{App, log};
struct Hello;
impl App for Hello {
    fn run() -> Result<(), String> { log::info("olá"); Ok(()) }
}
sora_sdk::export_app!(Hello);
```
`Cargo.toml` com `crate-type = ["cdylib"]`. Build: `cargo xtask app <nome>`.

## Roadmap da ABI
| Marco | Conteúdo |
|---|---|
| A1a | `surface` + `input` (ABI 0.2.0), SDK, `apps/gradient`, conformance A1 no Linux ✅ |
| A1b | `surface`/`input` no Core (`appvm` + compositor C6), `CONF a1` — implementada |
| A1c | WASI cli/clocks/random (subconjunto plano, ADR-010) ✅ |
| A5 | `webgpu`: subconjunto do WebGPU com WGSL, GPU de software nas duas edições (ADR-017), demo `cube` — implementada |
| A2a | `term` + `fs` (ADR-011), utilitários ✅ |
| A2b | `proc` (um app inicia outro, ADR-012) + shell ✅ |
| A2c | `read-key` + ANSI (ADR-013) + editor ✅ |
| A3a | `storage` somente leitura (ADR-014) + `sora-parts` + app `disks` ✅ |
| A3b | app `rescue` (FAT32 com LFN) — sem mudança na ABI ✅ |
| A3c | `rescue` lê ext2/3/4 (`sora-ext4`) — sem mudança na ABI ✅ |
| A3d | `rescue` lê NTFS (`sora-ntfs`) — sem mudança na ABI ✅ |
| C6b | `input.wait` (aditivo, 0.2.0); ponteiro no Core; conformance `a1/pointer` ✅ |
| A4a | `ipc` + `proc.spawn`/`proc.wait` (aditivos, 0.2.0; ADR-015); conformance `a4a` — implementada |
| A4b-1 | `wm` (aditivo, 0.2.0; ADR-016); área de trabalho no compositor do Core; conformance `a4b` ✅ |
| C9b | `update` (aditivo, 0.2.0; ADR-019) + app `update` ✅ |
| A4b-2 | app `desktop` (fundo, barra de tarefas, lançador) — sem mudança na ABI; SDK: `wm::desktop()` devolve `Surface` — implementada |
| A2c | editor |
| A2 | shell/editor portados do MOROS |
| A3 | `sora:storage` (discos brutos, só com capability) + apps de resgate |
| A4 | `sora:ipc` + desktop shell em WASM |
| A5 | `wasi:webgpu` (subset) |


## Redimensionar e rolagem (ADR-041)

- Evento `resize` (`EventKind::Resize = 6`, x=largura, y=altura): o app deve chamar `surface.resize(surface, w, h)` e apresentar um quadro do tamanho novo. Função nova no WIT; syscall 82 (`SYS_GFX_RESIZE`). Recusada com swapchain ou superfície emprestada.
- Evento `scroll` (`EventKind::Scroll = 7`, x/y em pixels, positivo = para o fim do conteúdo).
- ABI continua 0.2.0 (mudança aditiva).


## Desligar (ADR-042)

- Interface `power` (`off: func() -> result<_, string>`), capability `power`, syscall 83 (`SYS_POWER_OFF`). Só o app `poweroff` a tem; pacote não pode pedi-la. A Linux Edition responde com um erro definido (não desliga a máquina).

## Syscalls (`sora-abi`)

- Os números das syscalls do Core (0..=83), os códigos de erro, os direitos de handle e os limites moram em `libs/abi` (crate `sora-abi`, ADR-043): o kernel e o `user/appvm` usam as mesmas constantes. A tabela com argumentos e retornos de cada chamada continua em `kernel/src/process/syscall.rs`. Número nunca muda nem é reaproveitado; chamada nova = próximo livre (o gate `ABI table` e os testes do crate conferem).
