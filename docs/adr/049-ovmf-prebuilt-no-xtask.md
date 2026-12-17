# ADR-049 — `ovmf-prebuilt` no xtask (opcional)

**Estado:** aceito (17/12/2026)

## Contexto
O gate `BOOT x86_64` (`cargo xtask boot-x86`) precisa do firmware OVMF para o QEMU x86_64. O ADR-047 já aceitou o crate `ovmf-prebuilt` só no `xtask`.

## Decisão
- `ovmf-prebuilt` `=0.2.10`, dependência **opcional** do `xtask`, atrás do feature `ovmf` (desligado por padrão). Só roda no host, nunca entra em kernel, loader ou imagem.
- Ordem de busca do firmware: variáveis `SORA_OVMF_CODE` + `SORA_OVMF_VARS`; caminhos usuais das distribuições (Ubuntu: `sudo apt install ovmf`); por fim o crate, que baixa e guarda em `target/ovmf` a versão `edk2-stable202611-r1` com SHA-256 conferido.
- Motivo do feature: o crate puxa `ureq` + `rustls` (que compila C) e inflaria o build de todos os gates. Quem não tem OVMF instalado liga o feature: `cargo xtask` com `--features ovmf` (`cargo run -p xtask --features ovmf -- boot-x86`).

## Consequências
`Cargo.lock` registra as dependências do crate mesmo com o feature desligado. O `xtask` continua compilando sem rede nem compilador C por padrão.
