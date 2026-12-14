# Chaves da `sysimg` (C9)

| Arquivo | O quê |
|---|---|
| `test-sysimg.seed` | semente ed25519 (hex) da **chave de teste** — pública de propósito |
| `test-sysimg.pub` | chave pública correspondente (32 bytes), embutida no kernel |

A chave de teste é como as "test-keys" do Android: serve para o
desenvolvimento e os gates, e **qualquer um** pode assinar uma imagem que o
kernel aceita com ela. Para um build de verdade:

1. Gere uma semente fora do repositório (32 bytes aleatórios, em hex).
2. `SORA_SYSIMG_SEED=/caminho/da/semente cargo xtask ...` assina com ela;
   `cargo xtask sysimg-key /caminho/da/semente` grava a chave pública em
   `assets/keys/release-sysimg.pub`.
3. Com `release-sysimg.pub` presente, o kernel passa a aceitar **só** ela
   (a de teste sai da lista).

Nunca coloque a semente de release no repositório.
