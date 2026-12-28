# ADR-050 — Animação de boot no kernel

**Estado:** aceito (24/12/2026). A [ADR-055](055-animacao-de-boot-em-duas-partes.md) troca o desenho, põe uma barra e passa parte da animação para o compositor.

## Contexto
Entre o vídeo ligar e o primeiro quadro do desktop a tela ficava preta (cerca de 0,2 a 0,3 s no QEMU emulado; a maior parte é o compositor montando o desktop). O SORAOS anterior tinha uma animação (`libs/splash`, tag `legacy-wasm-x86`).

## Decisão
- Portar o desenho para `libs/splash` (`sora-splash`): biblioteca pura, só inteiros, testada no host. Planeta, satélite em órbita e o nome, sobre o gradiente do papel de parede escuro.
- **Sem barra de progresso:** o boot costuma acabar antes de ela encher. O satélite gira até alguém assumir a tela, no máximo cerca de 10 s; depois fica o último quadro.
- O kernel toca a animação numa thread própria, desenhando pelo `DisplayDevice` (igual nas duas arquiteturas). O boot nunca espera por ela.
- O primeiro mapeamento, `present` ou troca de modo feito pelo userspace encerra a animação; a chamada só volta depois do quadro em andamento, então os dois nunca desenham juntos.
- O estágio `display` passou para antes de `nvme`, `ahci` e `usb`, para a animação cobrir a sondagem desses dispositivos num PC real. O compositor passou a mapear a tela só depois de montar o desktop.
- `nosplash` desliga. Boots de `test`, `utest`, `gfxdemo` e `archtest` não têm animação.

## Consequências
- Custo medido no QEMU com um CPU emulado (release): perto de 10 ms a mais até o desktop no arm64; no x86_64 a diferença ficou dentro da variação das medidas.
- Quem usar a tela deve mapeá-la só quando for desenhar.
- Com uma resolução salva diferente da do boot, a troca de modo encerra a animação antes e a tela fica preta até o desktop, como antes.
