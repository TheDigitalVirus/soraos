# ADR-055 — Animação de boot em duas partes

**Estado:** proposto (27/12/2026). O desenho e a duração de 2 s foram aprovados pelo dono do projeto. Substitui da ADR-050 o desenho, a regra de não ter barra e a de só o kernel desenhar; o resto dela vale.

## Contexto
A animação da ADR-050 durava só o tempo do boot, 0,2 a 0,4 s: mal se via. O RustPi (mesmo autor e mesma licença MIT do vibeOS, nossa base) tem uma abertura que dá cara ao projeto: o kernel desenha um começo simples e o compositor continua dali, com texto e formas suavizadas, até o desktop.

## Decisão
- **Parte do kernel** (`libs/splash`, só inteiros): fundo em gradiente, estrelas e um satélite com rastro. Toca enquanto o boot trabalha, sem atrasá-lo.
- **Parte do compositor** (`libs/intro`, `sora-intro`, sobre o `sora-gfx`): satélites desenham as órbitas, átomos formam o planeta, o nome SORAOS sobe, vem "Stellar Orbital Rust Atomic" e a barra enche. Dura 2 s, contados pelo relógio e não por quadros: uma máquina lenta mostra menos quadros, não uma animação mais longa.
- **Passagem sem salto:** o fundo das duas partes é pintado pelo mesmo código, e a posição do satélite depende só do relógio desde o boot. O kernel não precisa avisar nada ao compositor.
- **A barra não mede o boot.** Quando ela aparece o desktop já está montado; é parte do desenho.
- **Quem não quer esperar:** qualquer tecla ou clique pula. `nosplash` tira as duas partes. "Reduzir movimento" nas configurações tira a do compositor.
- **Só no boot:** quando o desktop cai e o init o reinicia, ele volta sem animação.
- Do RustPi ficou a ideia (duas partes e a ordem das cenas). O desenho e o código são do SORAOS.

## Consequências
- O desktop aparece cerca de 2 s mais tarde. A meta de menos de 1 s até o desktop passa a valer sem a animação (`nosplash`).
- Medido no QEMU com CPU emulada (TCG), build de debug, do kernel ligado ao primeiro quadro do desktop: x86_64, 2382 ms (394 ms com `nosplash`); aarch64, 2217 ms (244 ms). A imagem do sistema cresceu 24 KiB.
- O papel de parede é preparado durante a animação: o desktop já aparece com ele.
- Com uma resolução salva diferente da do boot, a troca de modo encerra a parte do kernel antes, e a do compositor já começa na resolução nova.
- `cargo xtask e2e --only boot` compara o último quadro com o mesmo desenho feito no host, pixel a pixel, e testa a tecla, `nosplash` e "reduzir movimento".
