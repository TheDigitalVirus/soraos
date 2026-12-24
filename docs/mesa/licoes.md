# Lições da mesa

A mesa lê este arquivo antes de cada passo. Uma linha por lição, com data e prova. As de dezembro de 2026 vêm do plano v5.

## Já recusado (não proponha de novo)

Reabrir qualquer um destes é decisão do dono do projeto, com ADR.

| O quê | Por quê | Quando |
|---|---|---|
| Crates `bootloader` e `bootloader_api` | O boot x86_64 é o `BOOTX64.EFI` próprio | 17/12 |
| BIOS legado | O boot próprio é só UEFI | 17/12 |
| `smoltcp` | `libs/net` já cobre IPv4, TCP, UDP e DHCP, com testes. Reavaliar só se faltar IPv6 | 17/12 |
| `rustls` e `wasmtime` no núcleo | `libs/tls` existe; WASM só como app opcional (P7) | 17/12 |
| Linux Edition, compatibilidade com Linux, Servo | Fora do plano | 17/12 |
| Vulkan e GPU | Fora do plano por enquanto; 2D por software | 17/12 |
| i586, i686 | Fora por ora; critérios na seção 7 do plano | 17/12 |
| Portar o `xtask` para Windows | Usa `std::os::unix`; roda no WSL2 | 17/12 |

## Testes instáveis conhecidos

Falham às vezes em TCG, por tempo. Constar aqui explica um vermelho, não o apaga: o portão continua pedindo verde.

| Teste | O que se mediu |
|---|---|
| `console::tests::a_busy_writer_does_not_starve_text_without_newlines` | 3 falhas em 8, antes e depois da mudança suspeita; 30-31 despertares, limite 28 |
| `sched::tests::second_woken_thread_preempts_once_due` | ~12 ms contra 8 na suíte completa; ~3 ms isolado |
| `periodic_sleeper_not_delayed_by_spinners` | Acima de 5 ms em duas rodadas, x86_64 |
| `timers_fire_on_time_for_moving_threads` | p99 de 15,5 ms contra 15, uma vez |
| `vmo_drop_keeps_interrupts_open` | Limite 0,5 ms: 1,6 e 2,8 ms em 2 de 3 rodadas no passo 5b, 0,9 ms em 24/12, sempre no x86_64 |
| `thread_join_exit_code` | Estouros esporádicos no passo 5a |
| `wake_preemption_runs_the_woken_thread` | Estouro de tempo no passo 1 da P5, 24/12 |
| `irqwatch` (interrupções mascaradas), em qualquer teste | 15,3 a 34 ms contra 15, muitas vezes; 56 ms em 24/12 (`mm/heap.rs:483`, arm64) |
| `console::tests::kernel_lines_from_every_cpu_during_a_full_ring`, `console::tests::flush_waits_for_a_live_holder` | Uma vez cada, arm64, 24/12 |
| `e2e` de SSH, "the two connections did not overlap" | Uma vez no x86_64, 24/12; passou sozinho em seguida |
| `console::tests::a_masked_synchronous_holder…` | Só com `--smp 2` no arm64: 93,7 ms contra 20 |

- No passo 5a, 14 rodadas de cada lado deram 3 falhas antes e 1 depois. Isso não mostra regressão, mas também não a descarta: Fisher dá p = 0,60. Para dizer mais, são precisas mais rodadas.
- O gate oficial do arm64 é com 1 CPU. `--smp 2` em TCG falha por tempo desde a P0.

## O primeiro passo medido (24/12)

O passo: tirar a corrida do teste `basic::wait_cancel_on_close`, 18 linhas num arquivo. Medido na nuvem, em TCG, com 2 CPUs.

| Etapa | Tempo | Resultado |
|---|---|---|
| Escrever e provar a correção | 10 min | Primeira versão |
| Portão antigo, as duas arquiteturas num comando só | 9 min, 2 rodadas | Nenhum verde: `vmo_drop_keeps_interrupts_open` e `irqwatch`, sem relação com a mudança |
| Cético na primeira versão | 19 min, 11 deles compilando a cópia | 2 defeitos reais do teste, 2 menores, nenhum alarme falso. Aceitou mesmo assim |
| Cético na versão final | 17 min, 7 deles presos num defeito do ambiente da nuvem | Aceitou, com 2 observações de diagnóstico |
| Portão novo, uma arquitetura por vez | 7 min, 2 rodadas | 2 verdes (459 e 458 testes) |

Houve ainda uma rodada do cético de 17 min, interrompida antes do veredito.

- **O cético fica.** Achou sozinho que a correção enfraquecia o teste (o implementador já desconfiava e não avisou, para ver se ele notava) e um furo do original que ninguém tinha visto: o teste aprovava um kernel que não acorda quem espera. A suíte inteira só notaria isso como travamento de um teste de rede.
- **`pesquisador`, `kernel`, `userland` e `treinador` saíram sem serem medidos.** A regra era simplificar se o passo demorasse, e eles só somariam tempo.
- **O portão mudou:** cada arquitetura conta sozinha, e ele roda depois do cético. Assim, código que ainda vai mudar não gasta portão, e um vermelho não joga fora o verde da outra arquitetura.
- **O cético mudou:** não repete o portão, tem ordem expressa de rejeitar teste enfraquecido e reaproveita a cópia compilada. Os 11 min de compilação só se pagam na primeira vez; depois, cada mutação leva de 1 a 2 min.

## Boot e x86_64

- `x86_64-unknown-none` gera ELF `ET_DYN` por padrão. O kernel usa `relocation-model=static` e `--no-pie` (21/12).
- O OVMF já ocupa a memória em 16 MiB; por isso o primeiro kernel x86_64 foi para 2 MiB (21/12).
- INIT deixa CR0.CD e CR0.NW ligados: o trampolim das CPUs secundárias precisa sobrescrever o CR0 (21/12).
- NMI usa pilha IST própria e não pode usar GS, por causa do `swapgs` (23/12).
- Os BARs do firmware são mantidos, nunca reatribuídos. O kernel não executa AML, então não roteia INTx no x86_64: use MSI-X ou MSI (23/12).
- Tomar a controladora xHCI do firmware acaba com a emulação de teclado PS/2: o estágio `usb` roda antes do `input` (23/12).
- Em x86_64, uma thread nova entra com `rsp + 8` alinhado em 16 (23/12).

## Testes e ferramentas

- Disco de teste tem número de série `sora-test*`, e o teste só escreve nesses: no x86_64 o disco de boot também aparece no sistema (23/12).
- O teclado USB do QEMU guarda só 16 eventos: o `e2e` digita mais devagar com `--input usb` (23/12).
- Os autotestes de boot do x86_64 só rodam com `archtest` na linha de comando (23/12).
- Em TCG só o caminho de timer one-shot é testado; TSC-deadline exige KVM (21/12).
- Duas suítes de QEMU ao mesmo tempo distorcem os testes de tempo. O `mesa.py` não deixa.
- Não use `sleep` para esperar que outra thread bloqueie: consulte `JoinHandle::info()` até `state::BLOCKED` (24/12, `basic::wait_cancel_on_close`).
- Repetir até dar certo esconde o defeito. A primeira correção daquele teste tolerava `BAD_HANDLE` e tentava de novo; o cético a fez passar com um kernel que errava uma vez sim, outra não (24/12).
- Teste de aviso entre threads precisa de limite de tempo menor que o prazo da própria espera. Sem o aviso, a espera acaba no prazo e devolve o mesmo resultado (24/12, mesmo teste).
