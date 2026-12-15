# Linha de comando e programas portáveis (Trilha U)

> **Fase:** U0–U1 (ADR-028, ADR-029)
> **Status:** parcial — U0a–U0d e cwd herdado ✅; U1a–U1e ✅; falta U0e (resto) e trocar o lançador para o `terminal`
> **Atualizado:** 2026-12-14

---

## Visão geral

O SORAOS roda **componentes WebAssembly** nas duas edições (Core e Linux Edition). Ferramentas de linha de comando usam
**WASI** (`wasi:cli`, `wasi:io`, `wasi:filesystem`) mais as interfaces `sora:*`; o mesmo `.wasm` roda nas duas edições com o
mesmo resultado (conformance e gates).

1. **Fluxos padrão** — `stdin`/`stdout`/`stderr` por `wasi:cli`; sem pipe ligado, saída e erro vão ao terminal.
2. **Arquivos** — `wasi:filesystem` sobre a pasta pessoal, pré-aberta como `/data/home`; caminhos relativos valem a partir do
   diretório de trabalho do processo.
3. **Processos** — `sora:app/proc` (`spawn-io`, `run`, `wait`) e canais `sora:app/ipc`; um pipe é um canal entre dois processos.
4. **Diretório de trabalho** — por processo, herdado do pai (ADR-029).

### Arquitetura

```
┌───────────────────────────────────────────────┐
│  sh  ──  ls | grep x | sort > saida.txt        │
│  (libs/sh: parser + interpretador, Host)       │
└───────────┬───────────────────────────────────┘
            │ proc.spawn-io + canais (pipes)
┌───────────┴───────────────────────────────────┐
│  Ferramentas (componente por ferramenta)       │
│  cat ls grep sort wc ...  → sora-coreutils     │
│  wasi:cli (stdio)  wasi:filesystem (arquivos)  │
├───────────────────────────────────────────────┤
│  Runtime: appvm (Core, ring 3) | sorad (Linux) │
│  cwd por processo · resolve de caminhos        │
├───────────────────────────────────────────────┤
│  Core: kernel Rust (syscalls)  |  Linux: host  │
└───────────────────────────────────────────────┘
```

---

## Ferramentas

| Ferramenta | Origem | Notas |
|---|---|---|
| `cat` `echo` `ls` `mkdir` `rm` `hexdump` `put` | `apps/*` (SDK) | `wasi:cli`; entram em pipes |
| `install` | `libs/coreutils` | instala o Core num disco pela rede (I5f, ADR-039): `install --list`, `install URL --disk nv1 [--language en --layout br-abnt2 --utc-offset -180] [--yes]`; apaga o disco, confere tudo contra o índice assinado e grava o controle por último; imprime as fases e `progresso N%` (a janela `installer` lê isso) |
| `pkg` `env` `date` `head` `tail` `wc` `cut` `tr` `uniq` `sort` `cksum` `true` `false` | `libs/coreutils` | `head`/`tail -n`, `sort -k -n -r`, `cksum` compatível com o do sistema; `date` respeita `utc-offset` e `language` (`-u`, `+FORMATO`); `pkg update/install/list/remove` baixa de um repositório assinado (ADR-036, ADR-037) |
| `grep` | `libs/coreutils` + `libs/text` | ERE (Pike VM, mais à esquerda e mais longa, tempo linear) |
| `find` | `libs/coreutils` | `-name` com glob, `-type` |
| `sh` | `libs/sh` + `apps/sh` | ver abaixo |
| `terminal` | `apps/terminal` + `libs/term` + `appkit::terminal` | janela com grade ANSI que roda `sh --stdio` (ADR-030) |
| `edit` | `apps/edit` | tela cheia, usa `term` direto (fora de pipes e do `terminal`) |
| `shell` (antigo) | `apps/shell` | continua até o `terminal` assumir o `sh` |

### `sh`

- Sintaxe: listas, `&&`/`||`, `!`, pipes, redirecionamentos (`< > >> n>&m`), `if`/`while`/`until`/`for`/`case`, `{ }`, `( )`,
  funções, `$var`, `${v:-w}` (`:- := :+`, `${#v}`), `$(..)`, crases, aspas, glob, comentários.
- Builtins: `: echo exit return break continue export local unset shift set read test [ eval . source cd pwd`.
- `cd` sem argumento vai para `$HOME` (ou `/`); `cd -` volta para `$OLDPWD`; `PWD` e `OLDPWD` são mantidos.
- Modos: interativo, `--stdio` (interativo sobre a entrada/saída padrão, usado pelo `terminal`), `-c "cmd"` e arquivo de roteiro.

---

## Interfaces usadas

| Interface | Estado | Notas |
|---|---|---|
| `wasi:cli` (stdin/stdout/stderr, args, env, exit) | ✅ | pipe ou terminal |
| `wasi:io/streams` | ✅ | divididos com os fluxos de arquivo |
| `wasi:filesystem/types` + `preopens` | ✅ parcial | `open-at`, leitura/escrita por deslocamento, `stat`, `read-directory`, `create-directory-at`, `remove-directory-at`, `unlink-file-at`, `rename-at` de arquivos, `set-size` |
| `sora:app/fs` | ✅ | inclui `chdir` e `getcwd` |
| `sora:app/proc` | ✅ | `spawn-io` liga entrada e saída do filho a canais |
| `sora:app/ipc` | ✅ | canais |

Links, tempos e hash de metadados respondem `unsupported`.

### Syscalls do Core relacionadas

| # | Syscall | Função |
|---|---------|--------|
| 73 | `stdio_write` | escreve no fluxo padrão ligado a um pipe |
| 74 | `stdio_read` | lê da entrada padrão ligada a um pipe |
| 75 | `cwd_set` | informa o diretório de trabalho; filhos herdam |

---

## Limitações conhecidas

1. Estágios de um pipeline rodam **em sequência** (a saída de um é guardada para o seguinte).
2. `sh` sem `&`, `$((..))`, heredoc e `${v#p}`.
3. `/sys` ainda não é pré-aberto (somente leitura, U0e).
4. Escrita por deslocamento lê e regrava o arquivo inteiro (O(n) por escrita).
5. `rename-at` de pastas e mtime no `stat` ainda não existem.
6. Só programas que usam `wasi:cli` entram em pipes; `edit` fala direto com o terminal.
7. `wasm32-wasip2` não é o alvo de build na nuvem: os apps usam `wasm32-unknown-unknown` via `sora-sdk` e são componentizados.

---

## Testes e gates

| Gate | O que cobre |
|---|---|
| `CONF u0` | fluxos, pipe, saída, arquivos por deslocamento |
| `CLI text` | ferramentas de texto da U1a/U1b |
| `ARC gzip` | `gzip -k`, `zcat`, `gunzip`, pipe `gzip \| gunzip` |
| `ARC tar` | `tar -czf`, `-tf`, `-xf` (passa pelo `rename` do sysinfo) |
| `ARC unzip` | `unzip -q -d`, `-p` sobre um zip real |
| `ARC unsafe` | tar com `../`, `/abs`, link: só o seguro é extraído, saída 2 |
| `NET sock tcp` | (kernel, via `wire`) eco TCP no host, porta fechada = recusada, servidor aceitando cliente do host, `close_all` |
| `NET sock udp` | eco UDP no host, porta duplicada, prazo, porta volta após `close` |
| `NET sock icmp` | ping no gateway do QEMU |
| `CLI host` | `host` por IP, `ifconfig` (endereço do DHCP do QEMU) |
| `CLI ping` | `ping -c 2` no gateway do QEMU |
| `CLI nc` | `nc` cliente TCP (eco) e UDP no host, porta fechada = saída 1; sem entrada por pipe o `nc` espera EOF |
| `CLI curl` | `curl -s`, `-f` (saída 22), `-o`, `wget -O -` no servidor HTTP do xtask |
| `TLS ok` | `curl`/`wget` em `https://` (TLS 1.3, CA de teste), `-f` com 404 = 22 |
| `TLS reject` | CA desconhecida e nome errado: `curl` 60, `wget` 5 |
| `CLI sed` | `sed`: `s` com grupos/`&`, endereços, `y`, `q`, `-n`, `-E` |
| `CLI diff-patch` | `diff` → `patch` → `patch -R`; bloco que não casa não grava nada |
| `SH pipe` | pipelines e redirecionamentos do `sh` |
| `SH script` | funções, laços, `case`, substituição de comandos, código de saída |
| `SH cd` | `cd`/`pwd` e herança do diretório pelos filhos |
| `TERM app` | `terminal` roda o `sh` por pipes e mostra o resultado na grade |
| `PERF pipe` | vazão do pipe entre processos de ring 3 |

Testes de unidade e conformance:

```bash
cargo test -p sora-coreutils -p sora-text -p sora-sh
cargo test -p sora-appvm --test conformance_u1
cargo test -p sorad --test conformance_u1
cargo xtask gates uefi
```

---

## Módulos

| Caminho | Função |
|---|---|
| `libs/coreutils` | ferramentas de texto (`Io`, `run`, macro `app!`) |
| `libs/text` | regex ERE e glob (`no_std`) |
| `libs/sh` | parser e interpretador do `sh` (trait `Host`) |
| `libs/term` | grade de terminal, histórico e ANSI (`no_std`) |
| `libs/host-common` | `fs::resolve`, `wasifs` (regras do `wasi:filesystem`), `ipc`, `proc` |
| `libs/appvm` | runtime e plataforma `Headless` de testes; ABI à mão do Core |
| `linux/sorad` | runtime da Linux Edition (wasmtime) |
| `user/appvm` | runtime de ring 3 do Core (`Syscalls`) |
| `kernel/src/process` | processos, syscalls, `cwd` herdado |

---

*Resumo da Trilha U (U0–U1). Decisões: ADR-028 e ADR-029. Plano: `roadmap.md`.*
