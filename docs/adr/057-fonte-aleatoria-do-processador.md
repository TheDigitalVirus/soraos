# ADR-057 — Fonte aleatória do processador (RDRAND)

**Estado:** proposto (28/12/2026).

## Contexto
A única fonte de entropia era o virtio-rng. Num PC real não há nenhuma, e o sistema falha fechado: sem HTTPS, sem SSH e sem WPA2.

## Decisão
- Sem virtio-rng, o kernel em x86_64 usa o RDRAND como fonte do CSPRNG. Havendo virtio-rng, nada muda.
- Valem só palavras marcadas como boas pelo processador (até dez tentativas); zero e tudo-um são recusados, porque alguns processadores já responderam assim depois de suspender. Sem duas palavras boas e diferentes, não há fonte: continua falhando fechado.
- O argumento de boot `norng` desliga também esta fonte (é o que `--no-rng` usa nos testes).

## Consequências
- Num PC sem virtio-rng a segurança passa a depender do gerador do fabricante, sem mistura com outra fonte. Misturar tempos de interrupção fica para depois.
- arm64 não muda (RNDR não é lido).
