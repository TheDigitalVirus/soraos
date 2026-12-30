# ADR-058 — Usuários e permissões: as regras e a senha guardada

**Estado:** proposto (28/12/2026). As decisões marcadas com (D) são do dono do projeto. US1 (as bibliotecas) e US2 (o kernel confere) estão feitos; tudo ainda roda como root.

## Contexto
O SORAOS não tem usuários: qualquer programa lê e troca qualquer arquivo de `/data`. O plano (`claude/SORAOS_plano_usuarios_permissoes.md`, no Projeto) leva a login, permissões de arquivo e `sudo` em sete passos.

## Decisão
- **Duas camadas.** Arquivos têm dono, grupo e modo, como no Unix. O resto (desligar, rede, tela, processos) continua por handles e direitos. Ser root não dá handle.
- **`libs/users` (`sora-users`)**, pura, sem `alloc` e sem `unsafe`, para o kernel e os programas usarem a mesma regra.
- **Vale uma classe só**, a primeira que casa: dono, grupo, outros. Root pode tudo, menos executar um arquivo que ninguém pode executar. `chown` é só de root.
- **Sem setuid e setgid:** `Mode` nem consegue guardar esses bits. Root só por `sudo` (D).
- **A identidade (`Cred`) não muda** depois de criada: uma só, em vez das quatro do Linux. Até 16 grupos além do principal.
- **Uid e Gid de 16 bits**, tipos diferentes: cabem nos 4 bytes livres do registro do `sora-fs`.
- **Senha com Argon2id** (RFC 9106), 19 MiB e 2 passadas, sal de 16 bytes, escrita no formato que outros sistemas usam (`$argon2id$v=19$...`). Implementação nossa em `libs/crypto`, sem crate. PBKDF2, que já existe para o WPA2, não serve: é barato de atacar com placa de vídeo.
- **Uma linha de senha estragada não derruba o login:** acima de 256 MiB, 16 passadas ou 4 lanes ela é recusada, e só vale a grafia que o próprio sistema escreve.
- Linux é GPL: serviu de gabarito em execução, nenhum código foi copiado.

## No kernel (US2)
- **Identidade por processo**, um `Arc<Cred>` fixado na criação. Trocar de usuário é só ao criar o processo (`PROCESS_SPAWN_AS`) e exige `rights::SET_USER`, que o `init` tem e a sessão não recebe.
- **O `sora-fs` guarda, o kernel confere.** A biblioteca não conhece política; o kernel confere e usa sob o mesmo lock do volume. As operações do `FileSystem` recebem `&Cred`, para que esquecer não compile.
- **Formato:** uid e gid nos 4 bytes livres do registro; o bit `RO_OWNERS` em `ro_compat` faz um SORAOS antigo abrir o volume só para leitura, em vez de apagar os donos ao regravar.
- **Recusa não informa:** sem `x` na pasta, a resposta é `ACCESS` exista o nome ou não.
- **`x` para executar** entrou no US3, junto do `chmod` de linha de comando.
- Medido em TCG, release: o kernel cresceu 8 KiB (arm64) e 12,5 KiB (x86_64); `stat`, `open` e listagem não mudaram acima do ruído.

## Nos programas (US3)
- **`x` vale para iniciar qualquer programa**, inclusive para root (basta um dos três). Na imagem do sistema, pastas e programas são 555 e o resto 444.
- **A listagem traz dono, grupo e modo** (`DirEntry` passou a 288 bytes), para o `ls -l` não fazer um `stat` por nome.
- **`chmod`, `chown`, `chgrp` e `id` são do shell.** A regra simbólica fica em `libs/users`, comparada com o `chmod` do GNU.
- **Salvar não troca o dono.** Quem grava um arquivo novo e renomeia por cima cria o novo já com o modo certo, antes de escrever. O `tar` guarda e devolve o modo, não o dono.
- **Scripts que o usuário já tinha** em `/data` ficam sem `x` até a migração do US4; `sh script.sh` continua rodando.

## Como foi conferido
- A regra contra um Linux em execução (`libs/users/tests/linux.py`): os 512 modos, arquivo e pasta, seis identidades, os sete acessos; e `unlink` com *sticky bit*, `chown` e `chmod` de verdade.
- No kernel: `user/tests/src/t_users.rs` (dois usuários, cada operação proibida recusada; falha se a conferência for desligada) e `fstest` (dono e modo depois de reiniciar e de cortar a energia).
- Argon2id contra o vetor do RFC e 59 casos da implementação de referência em C; BLAKE2b contra a `hashlib` do Python.

## Consequências
- Conferir uma senha leva cerca de 25 ms num Xeon de 2,3 GHz e usa 19 MiB durante a conta, apagados antes de devolver.
- O Argon2id lê a memória numa ordem que depende da senha depois da primeira metade da primeira passada. É da definição dele, e a única exceção à regra de tempo constante de `libs/crypto` para dados secretos.

## Contas (US4)

- Um só programa confere senha (`authd`), e o kernel diz quem chamou. As regras são puras, em `libs/users`.
- O cofre de segredos é um por usuário, escolhido pelo kernel pelo processo que chama.
- `POWER` é o direito de desligar; `MANAGE` num recurso ficou só com o volume da máquina.
- A sessão de uma pessoa não recebe `NET_ADMIN` nem o controle de serviços: até haver `sudo`, Rede e Acesso remoto são só leitura para ela (decisão do dono do projeto, 29/12).
- O compositor aceita só programas do próprio usuário.

## Tela de login

- **O compositor desenha, o `authd` confere, o `init` decide quem entra.** O compositor de login roda como root, sem aceitar programas e só com `MANAGE | POWER`, e termina quando alguém entra.
- **Só "senha certa" abre.** Sem `authd`, sem resposta em 60 s ou com espera por erros, nada abre.
- **O nome de serviço `auth` é só do root, no kernel.** Sem isso, com o `authd` morto, um programa comum respondia no lugar dele e destravava a tela (achado do cético, 30/12/2026). O kernel é o único que sabe quem registra, e assim a regra vale também para o `passwd`.
- **O `init` reinicia o `authd`** sempre que ele termina e nunca desiste: sem ele ninguém entra.
- **Conta sem senha** não tem como travar nem sair, porque não teria como voltar. Se o desktop dela cai, volta sozinho.
