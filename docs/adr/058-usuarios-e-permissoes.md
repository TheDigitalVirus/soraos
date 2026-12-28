# ADR-058 — Usuários e permissões: as regras e a senha guardada

**Estado:** proposto (28/12/2026). As decisões marcadas com (D) são do dono do projeto. O kernel ainda não usa nada disto: este é o primeiro passo (US1) do plano, só as bibliotecas.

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

## Como foi conferido
- A regra contra um Linux em execução (`libs/users/tests/linux.py`): os 512 modos, arquivo e pasta, seis identidades, os sete acessos; e `unlink` com *sticky bit*, `chown` e `chmod` de verdade.
- Argon2id contra o vetor do RFC e 59 casos da implementação de referência em C; BLAKE2b contra a `hashlib` do Python.

## Consequências
- Conferir uma senha leva cerca de 25 ms num Xeon de 2,3 GHz e usa 19 MiB durante a conta, apagados antes de devolver.
- O Argon2id lê a memória numa ordem que depende da senha depois da primeira metade da primeira passada. É da definição dele, e a única exceção à regra de tempo constante de `libs/crypto` para dados secretos.
