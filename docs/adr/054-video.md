# ADR-054 — Vídeo: decodificador próprio de H.264 e um reprodutor

**Estado:** proposto (25/12/2026)

## Contexto
O SORAOS não tocava vídeo. O pedido de 25/12 foi olhar como os outros sistemas fazem e implementar.

- **Linux e Windows:** o reprodutor usa uma biblioteca grande (FFmpeg, GStreamer, Media Foundation), que entrega o trabalho à placa de vídeo quando ela sabe decodificar e faz na CPU quando não sabe.
- **Redox:** usa as mesmas bibliotecas, portadas para ele (FFmpeg e GStreamer).
- **RustPi:** decodifica no circuito próprio da placa (Raspberry Pi, Banana Pi). Não há isso nos PCs que o SORAOS alcança hoje, porque ele ainda não tem driver de GPU. De lá vieram o leitor de MP4 (`libs/mp4`) e as ideias do reprodutor.

Portar o FFmpeg traria milhões de linhas em C e uma libc, contra a regra de não usar crates nem código de terceiros sem um ADR.

## Decisão
- **Decodificar na CPU, com um decodificador próprio de H.264** (`libs/h264`), porque é o que celulares, câmeras e a maioria dos arquivos `.mp4` usam. Perfis Baseline, Main e High, 8 bits, 4:2:0, com todas as ferramentas deles, inclusive quadros B, CABAC, transformada 8 × 8 e listas de escala. É uma biblioteca pura, `no_std`, sem `unsafe` e sem crates.
- **O resultado tem de ser igual, bit a bit, ao do FFmpeg.** A norma do H.264 não deixa margem: qualquer diferença é defeito. Conferido em mais de 200 vídeos, entre eles os de teste da Cisco (OpenH264) e outros feitos com o x264 para usar cada ferramenta. Arquivos estragados de propósito (112 mil) nunca derrubam o programa.
- **`libs/film`** lê o MP4 e entrega as imagens na ordem e na hora em que aparecem. Vai para qualquer ponto do vídeo. Quando a máquina não acompanha, pula primeiro as imagens de que nenhuma outra depende e depois grupos inteiros; o que mostra está sempre certo.
- **`sora_media::Player` tem um relógio só: o som que está sendo ouvido** (ADR-053). Sem som, ou se ele estragar no meio do arquivo, vale o relógio do computador: a imagem continua e a janela diz o que houve. Uma thread decodifica até seis imagens adiantadas; a janela é acordada só na hora de cada uma. Parado, nada roda.
- **As cores** (BT.601 e BT.709, faixa limitada e completa) são convertidas ao pintar, no tamanho da janela, só com números inteiros. Vídeo de celular gravado de lado aparece em pé.
- **`/bin/player`**: janela com tocar e pausar, barra de posição, volume e tela cheia. Files abre com ele `mp4`, `m4v`, `mov`, `m4a`, `mp3`, `flac`, `wav` e `aac`. Um vídeo com som que não sabemos ler toca sem som, e a janela diz por quê.

## Consequências
- **Velocidade:** na máquina da nuvem, num só núcleo, 1080p sai a cerca de 40 imagens por segundo, com otimização. Serve para 1080p a 30; vídeo em 4K ou a 60 imagens por segundo vai pular imagens em muitas máquinas. A placa de vídeo só entra quando houver driver de GPU.
- Não toca: H.265 (o que o iPhone grava por padrão), VP9, AV1, vídeo entrelaçado, 10 bits, 4:2:2, HDR. Nem arquivos MKV, WebM e AVI, nem MP4 em fragmentos. Não há legenda nem escolha de faixa de áudio.
- H.264 e AAC são cobertos por patentes em alguns países. O código é nosso, mas quem distribuir uma imagem pronta do SORAOS precisa verificar se deve pedir licença.
- Uma imagem de 1080p ocupa 3 MiB; com as de referência e as adiantadas, um vídeo usa até uns 70 MiB.
