# Roadmap do SORAOS

Escrito em 29/12/2026 a partir do que está no repositório: commits, ADRs, `CLAUDE.md` e
`docs/mesa/`. Os planos (`SORAOS_plano_v5.md` e o de usuários e permissões) ficam no Projeto,
fora do git, e **não foram consultados**. Se discordarem deste arquivo, valem os planos.

Não há datas. A ordem de "Agora" em diante é uma proposta; quem decide é o dono do projeto.
O estado de hoje está em [status.md](status.md).

## Feito

| Etapa | O que entregou |
|---|---|
| P0 | Base a partir do vibeOS (ADR-046) |
| P1 | Camada `arch` e boot x86_64 por UEFI, com loader próprio (ADR-048) |
| P2 | Userspace x86_64 (ADR-047) |
| P3 | Drivers de PC: framebuffer UEFI, PS/2, NVMe, SATA, USB |
| P4 | Desktop em x86_64 |
| P5 (1 a 3) | Identidade SORAOS, animação de boot, discos de outros sistemas, papéis de parede, som e vídeo |
| Rede (1 a 5c) | Várias placas, RTL8111H, USB Ethernet, Wi-Fi MT7601U, RDRAND |
| Usuários (1 a 4) | Argon2id, donos e modos no kernel, `chmod`/`chown`, contas e `authd` (ADR-058) |

## Agora: fechar a tela de login

1. Fazer o x86_64 passar em KVM: descobrir por que a suíte não termina em 180 s
   (`console-sync`), nas versões debug e release.
2. Resolver as falhas de e2e: som `hda`, `reducemotion`, gráfico de CPU, vídeo e a fase de
   arquivos. Separar o que é regressão do que é tempo ou ambiente.
3. Pôr `.github/` em `ignorar` na `.claude/mesa/config.toml`: decidido em 29/12, falta o dono
   editar. Com isso, mudar o CI deixa de invalidar os portões, e também deixa de passar pelo
   cético: conferir se os rulesets do GitHub estão aplicados, para a PR ser a revisão.
4. Cético, depois o portão completo (dois verdes seguidos onde houve vermelho).
5. Conferir na tela, commitar e atualizar o README ("no login screen yet").

## Em seguida: terminar usuários e permissões

O ADR-058 fala em sete passos até login, permissões e `sudo`. Pendências que o repositório
registra:

- `sudo`. Até lá, a pessoa só vê, sem mudar, as telas de Rede e Acesso remoto.
- `userdel` deixa o cofre de segredos do usuário no disco.
- Segredos gravados antes da primeira conta continuam do root.
- Sem `/data`, ninguém ocupa o nome de serviço `auth`.

## Dívidas a pagar

- **Segurança:** investigar `sora-crypto stack_depth`.
- Consertar os testes no host de `.github/ci/known-failures.txt`.
- Testes instáveis em TCG (`docs/mesa/licoes.md`): `irqwatch`, limites do escalonador, console.
  O check `qemu-ok` do CI só vira obrigatório quando isso estiver medido.
- Criar as branches `develop` e `release` e aplicar os rulesets, ou ajustar o
  `CONTRIBUTING.md`.
- Atualizar o `CLAUDE.md` e o estado dos ADRs.
- Terminar a troca dos nomes `vibeOS`/`vibe` que restam em textos, caminhos e no `$USER`.

## Validar em hardware real

Nenhuma destas partes tem prova em máquina real; muitas só rodaram em TCG.

- Boot x86_64 num PC.
- RTL8111H e USB Ethernet.
- NVMe, SATA, USB, PS/2 e HD Audio.
- Wi-Fi com o stick MT7601U.

## Sem compromisso

Limites que hoje existem. Entrar no plano é decisão do dono, e alguns pedem ADR.

- WASM como app opcional (P7, ADR-046).
- IPv6; TLS 1.2; WPA3 e 802.11n.
- USB com hot-plug, hubs SuperSpeed e UAS.
- Gravação de áudio; som por HDMI, USB ou Bluetooth.
- Escrita em discos de outros sistemas (hoje proibida de propósito, ADR-051).

## Fora do plano

Recusados em `docs/mesa/licoes.md`: `bootloader`/`bootloader_api`, BIOS legado, `smoltcp`,
`rustls` e `wasmtime` no núcleo, Linux Edition e compatibilidade com Linux, Servo, Vulkan e GPU,
i586/i686, `xtask` no Windows. Reabrir qualquer um pede ADR.

## A preencher

- O que é a **P6**: não aparece no repositório.
- Os passos 5 a 7 do plano de usuários, com os nomes que o plano dá.
