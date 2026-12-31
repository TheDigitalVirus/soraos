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
| `console::tests::a_busy_writer_does_not_starve_text_without_newlines` | Só o prazo de 1,5 s ("starved"), em KVM x86_64: 1238 a 1452 ms com o console intacto (30/12) |
| `sched::tests::second_woken_thread_preempts_once_due` | ~12 ms contra 8 na suíte completa; ~3 ms isolado |
| `periodic_sleeper_not_delayed_by_spinners` | Acima de 5 ms em duas rodadas, x86_64 |
| `timers_fire_on_time_for_moving_threads` | p99 de 15,5 ms contra 15, uma vez |
| `vmo_drop_keeps_interrupts_open` | Limite 0,5 ms: 1,6 e 2,8 ms em 2 de 3 rodadas no passo 5b, 0,9 ms em 24/12, sempre no x86_64 |
| `thread_join_exit_code` | Estouros esporádicos no passo 5a |
| `wake_preemption_runs_the_woken_thread` | Estouro de tempo no passo 1 da P5, 24/12 |
| `irqwatch` (interrupções mascaradas), em qualquer teste | **Tratado em 31/12, não explica mais um vermelho.** Antes: 15,3 a 34 ms contra 15, muitas vezes; 56 ms em 24/12 (`mm/heap.rs:483`, arm64); 10,3 a 12,6 contra 10 em KVM. Ver a lição de 31/12 |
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
- A máquina na nuvem perde o processador por até 8 ms de cada vez, medido com um laço que só olha o relógio, sem nada mais rodando (24/12). Dois limites apertados falham às vezes por isso: `sched::tests::periodic_sleeper_not_delayed_by_spinners` (menos de 5 ms) e o teto de 15 ms do `irqwatch` nos testes de memória. Um vermelho desses só se explica com a medida feita na mesma hora.
- Quem desce pastas não pode seguir link para pasta: ele pode levar de volta para cima. Use `DirEntry::is_dir_link` (24/12, `tar` e `grep -r` com os discos de outros sistemas).
- Uma recusa sem teste é só texto. No leitor de outros discos, 36 de 50 quebras de propósito passavam em todos os testes. Agora cada uma tem um volume com uma coisa alterada que a prova, em `libs/foreign/tests/changed.rs` (24/12, cético).
- Verificação nova num leitor de disco também se testa com volumes certos: exigir que o trecho comprimido do NTFS cobrisse todo o arquivo recusava arquivos bons que tinham crescido depois. `libs/foreign/tests/compare.rs` compara um volume inteiro com o que o Linux lê (24/12).
- Limite não corta calado. Uma pasta acima de 64 MiB e um padrão do shell com mais de 4096 nomes devolviam o começo como se fosse tudo (24/12).
- Caminho de erro que nunca aconteceu costuma estar quebrado: depois de um erro, `fs::ReadDir` devolvia entradas velhas. Só um disco com pasta danificada mostrou (24/12).
- "Não entra em pânico" não prova que um leitor de disco está certo. Estrague uma coisa de cada vez em volumes de verdade e compare cada arquivo com o original: tudo o que falta ou muda sem erro aparece. De 1500 danos numa FAT12, 699 passavam calados; sobraram 259, quase todos letras trocadas em nomes (25/12, depois da segunda rodada do cético).
- Para saber se algo some sem aviso, troque cada byte que a listagem lê, um de cada vez, e conte os nomes: `no_name_vanishes_without_an_error`, em `libs/foreign/tests/corrupt.rs`. Em minutos achou mais casos do que duas rodadas de leitura do código (25/12, terceira rodada do cético).
- Verificação nova pede volume **usado**, não só recém-criado. Ao conferir os checksums do ext4, tudo passou nos volumes de teste, mas toda pasta grande que o Linux tinha convertido em índice acusava dano: o bloco guarda no fim o resto do que era antes. Apareceu com `tests/compare.rs` em volumes que passaram por milhares de criações, remoções e mudanças de nome (25/12).
- Ao reescrever uma função, confira os limites que ela tinha. A lista de partes do índice de uma pasta NTFS perdeu o teto, e um volume danificado em milhares rodava para sempre. Só o `corrupt` com muitas rodadas achou (25/12).
- Volume feito pelas ferramentas de hoje não cobre os antigos. O setor de boot de um disquete do primeiro DOS tem código onde os outros têm o rótulo e a marca de uso; uma FAT mínima escrita à mão num teste do kernel mostrou (25/12).
- Teste com muitos volumes na memória: limite com `ulimit -v`. Um deles passou de 11 GB e derrubou a máquina inteira (24/12).
- Volume NTFS feito no Linux não é volume do Windows. Depois de quatro rodadas do cético, a raiz de **todo** volume formatado pelo Windows ainda acusava dano: ele deixa 24 bytes vazios antes do primeiro nome, e o ntfs-3g não. Só imagens de Windows de verdade mostraram (`github.com/msuhanov/dfir_ntfs`, `github.com/log2timeline/dfvfs`); teste nelas cada regra nova de NTFS (25/12).
- Regra tirada do que se vê, e que o formato não exige, vira alarme falso: "nome curto não tem espaço" recusava `MINHA F.JPG`, e o erro levava embora o resto da pasta. Compare com outra cópia do mesmo dado (o registro do arquivo, a segunda tabela), não com o jeito que ele costuma ter (25/12, quarta rodada do cético).
- Teste de quebra precisa chegar à verificação que ele diz provar. O do nó que leva a si mesmo parava antes, em outra, e sem a verificação certa o programa rodava para sempre (25/12, quarta rodada do cético).
- Leia o comentário do teste como uma promessa. Um dizia "o nome só não basta, aqui é o de outra pasta" e usava dois nomes diferentes: a comparação da pasta podia sumir e tudo passava. Tire do código exatamente o que o comentário promete e veja o teste cair (25/12, quinta rodada do cético).
- Trocar um bit de cada vez não acha tudo: para os poucos bytes que mandam no resto (um setor de boot), tente todos os valores. São segundos (25/12, a raiz da FAT32 levada para outro cluster).
- Tentar todos os valores só acha o que o volume de teste tem. Todos os ext tinham um grupo só, e o total de setores da FAT16 era um número de um bit só: trocar "inodes por grupo" ou esse total não mostrava nada, e em volumes maiores um bit entregava outro arquivo. Antes de confiar na força bruta, veja se cada campo leva a algum lugar no volume: mais de um grupo, pasta de vários clusters, números com vários bits (25/12, sexta rodada do cético).
- O que o Linux recusa ao montar é uma lista pronta de verificações. As três que faltavam no ext estavam lá (25/12, sexta rodada do cético).
- Volume de teste escolhido à mão cobre o que se imaginou; sorteie os outros. A sétima rodada ainda achou dois campos em que um bit entregava outro arquivo calado: a revisão de um ext com inodes de 128 bytes, e o tamanho da tabela de uma FAT16 com centenas de arquivos de um cluster na raiz. Com 1.549 volumes sorteados (formatador, opções e conteúdo ao acaso), cada bit do primeiro setor em cada um, a mesma busca leva uma hora e ainda achou um terceiro (25/12).
- Ao trocar uma verificação por outra, veja o que a antiga pegava por acaso. A das pastas da FAT passou a pular os nomes `.` e `..`, e com isso um volume que antes avisava ficou calado (25/12, sétima rodada do cético).
- Pergunta aberta guarda sobre o que perguntou. "Remove" apagava o papel de parede do instante da resposta, e a apresentação já tinha trocado de foto (26/12, revisão dos papéis de parede).
- Estrague arquivos ao acaso com a memória limitada (`ulimit -v`). O teste que só procurava pânico não via um arquivo de 5 KB pedir 4 GB (26/12, revisão do som).
- Erro ignorado com `unwrap_or` esconde um estado sem saída: o som que falhava no meio parava o relógio, e o vídeo congelava sem explicação (26/12, revisão do vídeo).
- Interrupção que chega atrasada pode vir de novo, sem nada novo: "pelo menos um" fazia o driver de som escrever para sempre no trecho que estava tocando (26/12, revisão do som).
- Prazo que só mata sistema travado precisa de folga sobre a suíte inteira, e a suíte cresce. Com 240 s, a aarch64 em TCG (2 CPUs) levava de 217 a 224 s; numa máquina 10% mais lenta passou do prazo sem nenhum teste falhar, e o US3 já commitado também levou 243 s. O dono do projeto aprovou 360 s (29/12).
- Falha "por tempo" pode ser conta errada. `a_busy_writer_does_not_starve_text_without_newlines` contava como uma as cinco escritas de um escritor: em KVM falhava 5 de 5, sempre com 29 despertares contra 28. Ao corrigir a contagem, reveja também o limite: o fator 4 compensava o erro e, mantido, deixava passar um console que acorda 30% mais. Ficou 3 (30/12, cético).
- Carga de teste com ritmo fixo supõe a velocidade da máquina. Uma linha por interrupção a cada 300 us enchia a serial em KVM (2,6 ms por linha) e a thread que a esvaziava nunca terminava: 22 mil linhas da interrupção para 1 da thread em 60 s. Amarre a carga ao progresso de quem é testado; ficou em 2,3 s (30/12, `synchronous_lines_from_an_interrupt_handler_and_its_thread`).
- Relógio de parede não separa kernel lento de máquina parada. O `irqwatch` reprovava pelos dois motivos. Contando instruções (`-icount`), só `Vm::unmap` passava de 1 ms na suíte de userspace (11,7 ms, defeito de verdade: agora vai em etapas, e cortar uma região usa os totais das tabelas de página em vez de contar página por página); pelo relógio, trechos de poucas instruções chegavam a 15,4 ms com a CPU virtual parada. O aarch64 em TCG passou a contar instruções e manteve os 15 ms: 8 de 8 suítes verdes, quatro por vez, com os mesmos quatro trechos acima de 1 ms em todas (máximo 3,1 ms). Pelo relógio o limite é 100 ms, por decisão do dono do projeto: um atraso de 10 a 100 ms que só exista no código x86_64 aparece no log e não reprova (31/12).
- Soltar uma trava no meio de uma operação muda o que as outras threads podem fazer. O `unmap` em etapas cortava um mapeamento novo que começava na parte já liberada; o teste não via porque imitava o laço em vez de usar o de verdade. Agora cada região tem número de ordem, e só as anteriores ao `unmap` saem (31/12, cético).
- Em KVM, `review::page_tables_keep_the_reserve` segura `Vm::map` por 4 a 6 ms em toda rodada, também antes de 31/12: cada tabela nova é memória que o hospedeiro ainda não deu. Com outras suítes ao mesmo tempo já foi a 61 e a 126 ms, acima dos 100. Um vermelho ali pede rodar de novo com a máquina livre; `map` de um VMO físico ainda faz tudo sob uma trava só (31/12).
- Soma que fecha não prova as parcelas: o teste do corte de regiões comparava o total, e a página contada no pedaço errado não aparecia. Confira cada pedaço sem o outro (31/12, cético).
- `-icount` com `sleep=off` adianta o relógio enquanto o disco ainda trabalha e quebra teste de disco; use `sleep=on` (31/12).
- O `xtask` guarda a pasta em que foi compilado: uma cópia da árvore com o `target/` junto usa os discos de teste da original. Recompile-o na cópia (`touch xtask/src/*.rs`) (31/12).
- Espera de teste do mesmo tamanho do que ela espera é corrida: `video::pauses_and_places` dava 40 ms para acabar o som que o dispositivo segura, que são 40 ms, e falhou no CI por 0,3 ms. E esperar "até parar" não prova que parou: com a pausa sem efeito, o filme ia até o fim e o teste passava. Confira também quanto andou (31/12, cético).
- **Aberto, sem causa conhecida:** 2 de 42 partidas x86_64 em TCG falharam antes da suíte: uma no `driver test` com 2 CPUs (prazo de 90 s, provavelmente no primeiro NVMe) e uma com "the machine did not power off". Se voltar, guarde `target/boot-x86-*/serial.log` antes de rodar outra coisa: a partida seguinte o sobrescreve (31/12).
