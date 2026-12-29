# Status do SORAOS

Retrato de **29/12/2026, por volta das 17h**. Envelhece rápido: para o estado atual, rode
`python3 .claude/mesa/mesa.py estado`. O que vem a seguir está em [roadmap.md](roadmap.md).

## Resumo

- Branch `v5-native`; o código commitado é o de `df0a23a`. `main` está 74 commits atrás dele.
- Há um passo em andamento, **a tela de login**, ainda sem commit.
- Ele **não está liberado**: há portões vermelhos, falta o cético e, para o código como está
  agora, nenhum portão rodou.

## Em andamento: tela de login

No índice do git, sem commit (cerca de 1.800 linhas):

- Tela de criar a primeira conta, tela de login, bloquear (Logo+L ou menu rápido) e sair
  (`libs/wm/src/gate.rs`, `user/compositor/src/gate.rs`, `user/init`, `user/authd`).
- Fase nova no e2e (`xtask/src/e2e_login.rs`).
- x86_64: o bloco por CPU passa a ser lido por `gs:`, não por `rdmsr`, por uma falha vista no
  VirtualBox (`kernel/src/arch/x86_64/cpu.rs`).
- Ajuste no teste `a_busy_writer_does_not_starve_text_without_newlines`, que contava os
  despertares com uma escrita ainda em curso (`kernel/src/console/tests.rs`).

Fora do índice: `.claude/settings.json` (troca `python3` por `py`) e linhas novas em
`docs/mesa/rodadas.csv`.

## Portões

x86_64 em **KVM**, aarch64 em **TCG**, ambos em WSL2. Nada disto foi testado em hardware real.

**Os resultados abaixo são do código `f57eab7`, anterior ao commit de CI.** O código atual é
`52471dc`: a única diferença é `.github/`, que não está na lista `ignorar` de
`.claude/mesa/config.toml`. Para a mesa, é outro código, sem nenhuma rodada. Ficou decidido pôr `.github/` em `ignorar`; a
edição ainda não foi feita. Feita, o código atual volta a ser `f57eab7` e a tabela passa a valer
para ele.

| Portão | Última rodada em `f57eab7` | Detalhe |
|---|---|---|
| `x86_64` | vermelho | prazo de 180 s estourado sem veredito |
| `aarch64` | verde | 503 testes |
| `release-x86_64` | vermelho | prazo de 180 s estourado sem veredito |
| `release-aarch64` | verde | 503 testes |
| `e2e-x86_64` | vermelho | outra rodada em andamento às 17h, já com uma falha |
| `e2e-aarch64` | vermelho | três rodadas |
| `disco` | não exigido | a mudança não toca disco nem sistema de arquivos |
| cético | sem veredito | |

Depois de um vermelho, a mesa exige dois verdes seguidos no mesmo código.

### O que falhou

| Onde | Falha |
|---|---|
| `x86_64` e `release-x86_64` | prazo estourado; o log termina no teste `console-sync`, ainda escrevendo |
| `e2e-x86_64`, 15:05 | SSH (chave com permissão 0777 em `/mnt/c`), som `hda` (3 conferências), gráfico de CPU do Monitor |
| `e2e-aarch64`, 15:22 | SSH (a mesma), som `hda` (3), quadros da animação de boot, vídeo (3 quadros pulados) |
| `e2e-aarch64`, 16:12 | 1 de 664: `the two connections did not overlap` (instável já conhecido) |
| `e2e-aarch64`, 16:28 | tempo esgotado na fase de arquivos, esperando uma linha da serial |
| `e2e-x86_64`, 16:40 (em andamento) | `reducemotion: the kernel's part only was expected` |

A falha de SSH por permissão da chave não reapareceu na rodada das 16:12. Os logs estão em
`target/mesa/`, que não vai para o git.

## O que está commitado

Até os usuários, passo 4 (`6df685f`), mais o README e o CI. A descrição está no
[README](../README.md) e o contrato, no [CLAUDE.md](../CLAUDE.md). Em resumo:

- Kernel e userspace em x86_64 e aarch64, com desktop, linha de comando e agente.
- Drivers de PC: PS/2, NVMe, AHCI, xHCI (teclado, mouse, hubs, pendrive, Ethernet), HD Audio,
  RTL8111H, Wi-Fi MT7601U.
- Discos de outros sistemas (FAT, ext2/3/4, NTFS), só para leitura.
- Som, vídeo H.264, papéis de parede, animação de boot.
- Usuários, permissões de arquivo e contas. Sem tela de login.

### Ressalvas sobre a prova

- `docs/mesa/rodadas.csv` não tem rodada para o código exato de `6df685f` (`14dc5c7`) nem de
  `df0a23a` (`eea7ed3`). A assinatura do US4 registra "portoes verdes", e há sete portões verdes
  para uma versão anterior (`1c11eb3`); não foi possível comparar as duas, porque esse objeto
  não está neste repositório.
- O último veredito do cético é de 25/12, uma rejeição do leitor de discos. Os passos seguintes
  entraram por assinatura, sem ele.

## Nunca testado

- Hardware real, em geral.
- RTL8111H no chip (o QEMU não o emula) e USB Ethernet com um adaptador de verdade.

## Dívidas nos testes no host

Falhas anteriores, listadas em `.github/ci/known-failures.txt`:

- `sora-rt`, `sora-app`, `files` e `web` não linkam nos testes (`duplicate symbol: _start`).
- `sora-ssh` e `sora-tls`: dados de teste commitados com CRLF.
- **`sora-crypto stack_depth`: achado de segurança a investigar** (o que sobra na pilha depois de
  usar uma chave ed25519).

O estado dos checks no GitHub não foi consultado.

## Documentos desatualizados

- O topo do `CLAUDE.md` ainda diz "Estado (P0)".
- A seção *Users* do `CLAUDE.md` diz que tudo roda como root até haver contas; elas já existem.
- ADR-048 e 052 a 058 seguem como "proposto", apesar de haver código para eles.
- `.github/CONTRIBUTING.md` descreve as branches `develop` e `release`, que não existem no clone.
