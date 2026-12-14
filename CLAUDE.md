# CLAUDE.md

@AGENTS.md

## Específico para Claude

**Ordem de leitura (economia de contexto):**
1. `docs/STATUS.md` (sempre).
2. O doc da área da tarefa (`docs/kernel.md`, `docs/abi.md`, `docs/gui.md`…).
3. Só então o código, e só os arquivos necessários.
Não releia o plano completo, os ADRs inteiros nem os projetos de referência, a menos que a tarefa peça.

**Ao terminar uma tarefa:** atualizar `docs/STATUS.md` e `CHANGELOG.md` (e o doc da área, se mudou),
dizendo o que foi verificado e onde.

**Ambientes:**
- Nuvem só com Rust stable (sem QEMU): para checar o kernel,
  `cd kernel && RUSTC_BOOTSTRAP=1 cargo clippy --target x86_64-unknown-linux-gnu`
  (valida tipos/APIs; **não** substitui os gates). O `xtask` não compila em stable; crates testáveis no host
  (ex.: `libs/fat32`, `libs/appkit`) rodam `cargo test` normalmente.
- Nuvem com nightly + QEMU: se `target/toolchain-nightly.tar.xz` existir, extraia em
  `~/.rustup/toolchains` (`tar -C ~/.rustup/toolchains -xJf …`); aí `cargo xtask test` roda inteiro. Sem
  rede para o OVMF: `SORA_OVMF_CODE=/usr/share/OVMF/OVMF_CODE_4M.fd SORA_OVMF_VARS=/usr/share/OVMF/OVMF_VARS_4M.fd`.
  Rode os gates e o `test` em segundo plano, com a saída em arquivo. Marque em `docs/STATUS.md` como
  "verificado na nuvem"; hardware/WSL continua sendo do usuário.
- Máquina do usuário (Windows): repositório em `Documents\GitHub\rust\soraos`, nightly + QEMU, arquivos
  de texto em CRLF. Gates, `run-app` e hardware real são verificados lá: marque em `docs/STATUS.md` o que
  foi verificado e por quem.

**Git:** commit e push só quando o usuário pedir.

**Comunicação:** responder em português, direto, sem recapitular passos.
