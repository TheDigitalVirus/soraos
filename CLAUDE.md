# CLAUDE.md

@AGENTS.md

## Específico para Claude

**Economia de contexto — ordem de leitura:**
1. `docs/STATUS.md` (sempre).
2. O doc da área da tarefa (`docs/kernel.md`, `docs/drivers.md`, `docs/abi.md`…).
3. Só então o código, e só os arquivos necessários.
Não releia o plano completo nem os projetos de referência, a menos que a tarefa peça.

**Ao terminar uma tarefa:** atualizar `docs/STATUS.md` (fase, gates, próximo
passo) e `CHANGELOG.md`. Se a mudança alterou uma área, atualizar o doc dela.

**Ambientes:**
- Sessão em nuvem: costuma ter só Rust **stable**, sem QEMU e sem alvos extras.
  Para checar o kernel ali:
  `cd core/kernel && RUSTC_BOOTSTRAP=1 cargo clippy --target x86_64-unknown-linux-gnu`
  (valida tipos/APIs; **não** substitui `cargo xtask gates`).
  O `xtask` não compila em stable (o crate `bootloader` exige nightly);
  para checá-lo, copie o repo e substitua o crate por um stub.
  Crates `no_std` do Core (ex.: `core/fat32`) rodam `cargo test` normalmente.
- Nuvem com o pacote do nightly (V0): se `target/toolchain-nightly.tar.xz` existir, extraia em `~/.rustup/toolchains` 
  (`tar -C ~/.rustup/toolchains -xJf ...`); aí `cargo xtask test` roda inteiro. Sem rede para o OVMF, use 
  `SORA_OVMF_CODE=/usr/share/OVMF/OVMF_CODE_4M.fd SORA_OVMF_VARS=/usr/share/OVMF/OVMF_VARS_4M.fd`. 
  Marque em `docs/STATUS.md` como verificado na nuvem; a verificação em hardware/WSL continua sendo do usuário.
- Máquina do usuário: repositório em `Documents\GitHub\rust\soraos`, nightly +
  QEMU. Gates e `run-app` só são verificados lá — marque em `docs/STATUS.md`
  o que foi verificado e por quem.

**Comunicação:** responder ao usuário em português, direto, sem recapitular passos.
