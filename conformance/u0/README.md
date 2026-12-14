# Conformance U0 — fluxos padrão (ADR-028)

Componentes em WAT (ABI canônica à mão), mundo `gui-app`. Manifesto de teste: `name = "conf-u0"`.

| Arquivo | Capabilities | Entrada | Esperado (as duas edições) |
|---|---|---|---|
| `stdio.wat` | `term` | `["abc", "de"]` | ok; terminal `ola\nfalha\nabc\nde\nfim\n` |
| `stdio.wat` | `term` | nenhuma | ok; terminal `ola\nfalha\nfim\n` |
| `stdio.wat` | `log` | — | trap: capability `term` negada |

Testes: `libs/appvm/tests/conformance_u0.rs`, `linux/sorad/tests/conformance_u0.rs` e o gate `CONF u0` do Core.

## exitcode (`proc.wait-code`)

O pai (`exitcode.wat`, capabilities `log` e `proc`) inicia os apps `conf-ok0` (termina ok),
`conf-exit3` (`wasi:cli/exit.exit-with-code(3)`) e `conf-falha` (`run` devolve `err`) e confere o
código de `wait-code`. Esperado nas duas edições: logs `ok0=0`, `exit3=3`, `falha=1`.

## pipe (`proc.spawn-io`)

O pai (`pipe.wat`, capabilities `log`, `proc`, `ipc`) liga a entrada, a saída e o erro padrão de
`conf-stdio` (o `stdio.wat`, capability `term`) a três canais, manda "abc\n" e "de\n" e fecha a ponta
de entrada. Esperado nas duas edições: logs `stdout=ola\nabc\nde\nfim\n`, `stderr=falha\n`, `codigo=0`;
nada vaza para o terminal do pai.

## pipe_perf (`PERF pipe`)

`pipe_perf.wat` lança `conf-flood` (`flood.wat`, 256 escritas de 64 KiB na saída padrão) e esvazia o
canal: log `pipe=16777216`. Só nas edições com threads (`sorad` e Core); o `Headless` roda o filho
até o fim antes de o pai ler, então a fila de 64 mensagens não comporta 16 MiB.

## files (`wasi:filesystem`)

`files.wat` (capabilities `log`, `fs`) usa o pré-aberto `/data/home` (a pasta pessoal): cria `n.txt`,
grava por `write` e por `write-via-stream`, lê por `read-via-stream`, confere o `stat`, cria e lista
uma pasta, confere o `data-modification-timestamp` (`mtime=1`; `mtime=0` onde o volume não guarda hora), renomeia a pasta (`renomeou=e`), remove tudo e confere os erros `no-entry` e `not-permitted` (`../x`). Esperado nas duas
edições: logs `preopen=/data/home`, `arquivo=olamundo`, `tamanho=8`, `mtime=1`, `listagem=d`, `renomeou=e`, `sem-arquivo`,
`fora=proibido`; sem a capability `fs`, trap.
