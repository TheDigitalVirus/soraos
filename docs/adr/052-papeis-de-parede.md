# ADR-052 — Papéis de parede: vários, da pessoa e em apresentação

**Estado:** proposto (25/12/2026)

## Contexto
O SORAOS tinha um só papel de parede, desenhado pelo compositor dentro do laço de quadros. O pedido de 25/12 foi olhar como os outros sistemas fazem e ter vários.

O RustPi (mesmo autor e mesma licença MIT do vibeOS, nossa base) tem quatro papéis de parede desenhados, fotos numa pasta, troca com transição e troca automática por tempo; JPEG só no decodificador de vídeo do Raspberry Pi. No GNOME e no KDE os papéis de parede são arquivos de imagem, com uma versão clara e uma escura; no Windows, uma foto ou uma pasta em apresentação.

## Decisão
- **Seis embutidos, desenhados por código** (`libs/wallpaper`): Orbit (o de sempre, padrão), Horizon, Nebula, Atom, Aurora e Oxide. Cada um tem uma versão clara e uma escura, que seguem o tema, e serve para qualquer resolução. Não ocupam lugar na imagem do sistema e não há foto de terceiros.
- **Fotos da pessoa** em `/data/wallpapers`, em PNG ou JPEG. "Add picture…", em Settings, lê a foto inteira antes de aceitar e a copia para essa pasta; a original não é tocada. "Remove" pergunta antes.
- **Leitores próprios, em Rust, sem crates de terceiros:** `libs/png` veio do RustPi; `libs/jpeg` é novo (sequencial e progressivo, todas as subamostragens, cinza, RGB, YCbCr e CMYK). Funcionam nas duas arquiteturas, sem `unsafe`. O leitor de JPEG dá exatamente os mesmos pixels que a libjpeg, conferido pixel a pixel.
- **A foto cobre a tela:** escala pela maior das duas razões e corta a sobra por igual. Ela é reduzida enquanto é lida, linha a linha, e a foto inteira nunca fica na memória. A orientação da câmera (EXIF) é respeitada.
- **Quem faz é uma thread do compositor, nunca o laço de quadros.** O motor (`libs/wm`) só pede um papel de parede e recebe pronto; mexer janelas não espera por uma foto. Um pedido novo substitui o que ainda não começou.
- **Transição de 400 ms**, sem uma terceira cópia da tela na memória; com "Reduce motion", a troca é imediata.
- **Boot:** o compositor espera o papel de parede por até 250 ms, com a animação do kernel ainda tocando. Se não der tempo, a tela começa numa cor lisa e ele aparece com a transição.
- **Apresentação:** a cada 1, 5, 15, 30 ou 60 minutos o sistema passa para a próxima foto por ordem de nome (sem fotos, para o próximo embutido). A escolha da apresentação não é gravada.
- **Falhas:** foto que sumiu ou estragou dá lugar ao padrão, sem apagar a escolha gravada; na apresentação, ela é pulada. Uma foto grande demais para a memória livre é recusada, porque ficar sem memória ali derrubaria a área de trabalho, e de novo a cada boot.
- **Configuração:** `wallpaper` e `wallpaper_minutes` em `/data/etc/desktop.conf`; `wallpaper=NOME` na linha de boot vale só para aquele boot.

## Consequências
- Perfis de cor (ICC) são ignorados: uma foto em Display P3 aparece um pouco menos viva do que devia.
- Não lê: GIF, BMP, WebP, HEIC, AVIF, JPEG aritmético, JPEG de 12 bits.
- Um só papel de parede para tudo: não há um por monitor (só há um monitor) nem por área de trabalho (só há uma).
- Uma tela usa uma cópia do papel de parede na memória (8 MiB em 1920 × 1080), e duas durante a transição.
- Settings mostra até 24; as fotos além dessas entram na apresentação, mas não têm miniatura.
