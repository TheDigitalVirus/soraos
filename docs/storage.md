# Armazenamento

## Princípios
- **O kernel só escreve em discos explicitamente autorizados.** Hoje: o disco
  de rascunho marcado com `SORASCRT` no setor 0 (testes). Plataforma de resgate
  não pode arriscar o disco do usuário. Escrita em discos reais virá por
  capability `sora:storage` (A3) e confirmação explícita.
- Sistema **somente leitura e verificado** (`sysimg`); dados graváveis em
  partição separada (FAT32, C3b).

## Discos para apps (A3a, ADR-014)
- `sora:app/storage` (capability `storage`): `disks()` e `read(disco, lba, n)`,
  setores de 512 B, n ≤ 256. Leitura com `storage`; **escrita** (I5c/I5d) só com `disk-write` e em discos sem uso (`scratch`, `vdN`, `sdN`, `nvN` sem layout SORAOS; nunca USB, `sys`, `data`). Core: `kernel/src/storage.rs`
  (syscalls 25–26), pela camada `drivers/block.rs` (discos virtio, depois os
  SATA/AHCI desde a C10a, os NVMe desde a C10b e os pendrives USB desde a
  C10c-2; nomes `vdN`/`sdN`/`nvN`/`ubN`
  quando não há marcador conhecido);
  Linux: `sorad --disk IMG` (pode repetir).
- Partições: crate `libs/parts` (`sora-parts`, `no_std`): MBR, GPT com CRC32 do
  cabeçalho e das entradas, nomes de tipos comuns; `build_gpt` e
  `conformance_image()` (4 MiB, `SORACONF`, GPT `SORA-EFI` + `SORA-DADOS`).
- O xtask grava `target/soraos/conf.img` e o liga ao QEMU como disco NVMe
  (C10b; antes era virtio). App `disks` lista discos e partições.

## Resgate de arquivos (A3b)
- App `rescue` (`ls`, `cat`, `cp`): monta a partição com `sora-fat32` **dentro do
  app**, sobre um `BlockDevice` cuja escrita sempre falha, e copia para a pasta
  pessoal (`sora:app/fs`). ext2/3/4 e NTFS são detectados e recusados com aviso.
- `sora-fat32` lê nomes longos (LFN, com soma de verificação; órfãs ignoradas):
  `DirEntry::long_name`, e caminhos aceitam nome 8.3 ou longo (sem diferença de
  maiúsculas). Grava 8.3 com `write_file`/`mkdir`; `write_file_long` cria arquivos com nome
  longo (alias `~N` + LFN, usado pelo instalador); `set_long_name` existe para gerar
  imagens de teste. Um nome que não cabe em 8.3 agora dá "não existe" (pode ser
  um nome longo), não "nome inválido".
- Disco de teste `resc` (5º disco virtio, somente leitura), montado pelo xtask
  em `target/soraos/resc.img`: partição 1 FAT32 `SORARESC`
  (`sora_fat32::testimg::rescue_image`, nomes longos, arquivo de 70 KB),
  partição 2 ext4 (`libs/ext4/fixtures/ext4.img.gz`, tipo 0x83) e partição 3
  NTFS (`libs/ntfs/fixtures/ntfs.img.gz`, tipo 0x07). Total: 64 MiB.

## ext2/3/4 (A3c)
- Crate `libs/ext4` (`sora-ext4`, `no_std`, **somente leitura**): blocos de
  1–64 KiB, descritores de 32/64 bits, `flex_bg`, extents (inclusive não
  inicializados), blocos indiretos até o triplo, diretórios com htree (lidos
  linearmente), links simbólicos. Recusa `meta_bg`, `inline_data`, criptografia,
  compressão e journal externo. Não aplica o journal (avisa se precisava) e não
  confere checksums.
- Imagens de teste reais em `libs/ext4/fixtures/` (geradas por `make.sh` com
  `mke2fs -d` + `e2fsck -fD`): ext4 moderna (64bit, metadata_csum, pasta de 300
  arquivos com htree, link) e ext2 com blocos de 1 KiB (indireto duplo).
- `rescue` tenta FAT32, ext4 e NTFS automaticamente; `ls` mostra links como
  `nome -> destino`.

## NTFS (A3d)
- Crate `libs/ntfs` (`sora-ntfs`, `no_std`, **somente leitura**): MFT (inclusive
  fragmentada), fixups, atributos residentes/não residentes, runlists com
  buracos (esparsos), `$ATTRIBUTE_LIST` (atributos em registros de extensão),
  índices `$I30` em árvore B, nomes Win32/POSIX (DOS ignorados), hard links,
  rótulo. Recusa arquivos comprimidos e criptografados. Nomes sem diferença de
  maiúsculas (aproximação da `$UpCase`). Não lê o `$LogFile`; esconde os
  registros do sistema (0–23).
- Imagem de teste real em `libs/ntfs/fixtures/` (gerada por `make.sh` com
  `mkntfs` + `ntfs-3g` via FUSE): pasta de 300 arquivos (índice em árvore B),
  arquivo esparso de 1 MiB, acentos, e 30 hard links de nome longo que forçam um
  `$ATTRIBUTE_LIST`.

## sysimg v2: assinada, com boot A/B (C9, ADR-018)
Formato e regras em `libs/sysimg` (crate `sora-sysimg`, `no_std`, o mesmo no
kernel, no xtask e no fuzzer). Gerada pelo xtask a partir de `assets/rootfs/` +
apps + conformance + runtime de ring 3 → `target/soraos/sysimg.img`, assinada
com a chave de `assets/keys` (ver `assets/keys/README.md`) e com
`/etc/generation`.

```
setor 0 (512 B; os bytes 0..128 são assinados)
  0   magic       "SORAIMG2"
  8   version     u32 = 2
  12  count       u32
  16  index_off   u64 (bytes)
  24  index_len   u64
  32  index_hash  [u8; 32]   SHA-256 do índice
  64  generation  u64        versão do sistema (só cresce)
  72  image_len   u64
  80  key_id      [u8; 8]    SHA-256(chave pública)[..8]
  128 signature   [u8; 64]   ed25519
índice: count × { path_len u16, path utf-8, offset u64, len u64, sha256 [32] }
dados : cada arquivo alinhado a 512 B
```
- Cadeia de confiança: chave embutida no kernel (`build.rs`: a de release se
  `assets/keys/release-sysimg.pub` existir, senão a de teste) → assinatura do
  cabeçalho → hash do índice → hash de cada arquivo (a cada leitura).
  `SORAIMG1` (sem assinatura) é recusada.
- **Disco do sistema A/B** (`target/soraos/sys-ab.img`): setor 0 = bloco de
  controle `SORABOOT` (prioridade, tentativas, confirmado, inutilizável e
  geração de cada slot, com SHA-256); slot A a partir de 1 MiB; slot B logo
  depois (cada um ≥ 16 MiB e ≥ 2× a imagem).
- Boot: escolhe o slot usável de maior prioridade; slot não confirmado gasta
  uma tentativa **antes** de montar; imagem que não verifica marca o slot
  inutilizável e o kernel tenta o outro; o boot completo confirma o slot
  (`sysimg::mark_successful`, no fim dos gates). Três boots sem confirmar e o
  slot sai da escolha (rollback automático).
- Atualização (`sysimg::install`): imagem conferida inteira (assinatura,
  índice, todos os arquivos) e com `generation` maior que a atual e que a de qualquer slot ainda utilizável (uma atualização pendente conta); gravada no
  slot inativo (que fica inutilizável durante a escrita), relida e conferida
  de novo; o slot vira o próximo boot com 3 tentativas. A imagem pode vir de
  um disco à parte (C9) ou da rede (C9b: `update::install_url`, app
  `update`, interface `sora:app/update`; ADR-019). O kernel só grava no
  disco com `SORABOOT` (setor 0, ou a partição `SORABOOT` da GPT) e no slot inativo.
- Origem da atualização, por enquanto: um disco virtio com uma sysimg solta
  (`update.img`, nome `upd` no `storage`). Uma ABI para apps instalarem
  atualizações (e baixá-las pela rede) fica para depois.
- Sem disco A/B (PC de verdade, C11a): o **ramdisk** do pendrive de boot,
  verificado do mesmo jeito (sem A/B). O gate `FS sysimg ramdisk` confere que
  ele é idêntico ao slot montado. Sem disco de dados, o `/data` é um vibe-fs
  de 40 MiB na memória (`vfs::mount_ram_data`).
- **Disco instalado (I5e):** sem ramdisk, o kernel procura em qualquer disco não-USB uma GPT com a
  partição `SORABOOT` (tipo `SORA_CONTROL`) cujo primeiro setor seja um bloco de controle; os
  slots são setores absolutos do disco (as partições `SORA-SLOT-A/B`). Com ramdisk (pendrive de
  instalação ou live) o disco instalado é ignorado. A trava de escrita de apps protege esse disco
  (`SORA-*` na GPT). O `/data` do disco instalado é o vibe-fs da partição `SORA-DATA` (I5f-1), montado quando o sistema subiu pelo volume A/B da GPT.
- Testes: `cargo test -p sora-sysimg` (assinatura, adulterações, A/B e
  rollback), `cargo test -p xtask` (imagem e disco gerados verificam), gates
  `UPD *` e `cargo xtask update-test` (11 boots, `UPD rollback`).

## vibe-fs (`libs/fs`, crate `sora-fs`, F1; ADR-023)
Sistema de arquivos do `/data`: copy-on-write com dois superblocos, bitmap e CRC; cada commit é atômico (`sync()`: grava
os blocos, `flush`, depois o superbloco, `flush`). O kernel chama `sync()` depois de cada `write`/`mkdir`/`remove` do VFS,
então ao retornar o dado já está durável. Blocos de 4 KiB sobre setores de 512 bytes. `virtio::flush` envia
`VIRTIO_BLK_T_FLUSH` (bloqueante). NVMe e AHCI do kernel são só de leitura (sem escrita não há o que descarregar), então o
`flush` desses drivers entra junto com a escrita neles. Montagem: assinatura `VIBEFS` nos setores 0–8 (`sora_fs::probe`);
senão FAT32 `SORADATA`. Gate `FS powercut`: 40 cortes de energia sobre 39 gravações, `fsck` limpo e estado em um dos commits;
mais os testes do próprio vibe-fs no host (`cargo test -p sora-fs`, corte em cada fronteira de gravação).

## FAT32 (`libs/fat32`, crate `sora-fat32`)
- `no_std` + `alloc`, `#![forbid(unsafe_code)]`, testado no host (`cargo test -p sora-fat32`).
- Trait `BlockDevice` (setores de 512 B): kernel usa `VirtioDisk`, xtask usa `FileDisk`.
- Suporta: montar, `read_file`, `write_file` (cria/substitui), `list`, `mkdir`,
  `remove` (arquivo ou diretório vazio), `exists`, `free_clusters`, `format`.
- **Nome longo só em arquivos** (`write_file_long`; `mkdir` ainda 8.3). Datas zeradas.
  FSInfo marcado como desconhecido. Sem cache.
- `write_file` grava os dados novos antes de trocar a entrada e só então libera
  a cadeia antiga; falta de espaço desfaz a alocação.

## VFS (`kernel/src/fs/vfs.rs`)
| Ponto | Sistema | Escrita |
|---|---|---|
| `/sys` | sysimg (diretórios implícitos pelos caminhos) | não (`ReadOnly`) |
| `/data` | vibe-fs (F1; ou FAT32 `SORADATA` legado) | sim |
Caminho fora das montagens → `NoMount`. API de arquivo inteiro: `read`, `write`,
`list`, `mkdir`, `remove`, `exists`. Ordem de locks: `DATA` → `BLK`.

## Discos no QEMU (`xtask`)
| Disco | Dispositivo | Uso |
|---|---|---|
| boot (UEFI/BIOS) | `ide-hd`, `bootindex=0` | bootloader + kernel |
| `sys-ab.img` (disco A/B: controle + 2 slots) | `virtio-blk-pci`, `snapshot=on` (o kernel grava o controle e o slot B; some ao desligar) | `/sys`, gates `UPD *` |
| `update.img` (sysimg da geração seguinte) | `virtio-blk-pci`, readonly | gate `UPD install` (nome `upd` no `storage`) |
| `scratch.img` (1 MiB, recriado a cada boot) | `virtio-blk-pci` | gate `BLK rw` |
| `data-vibe.img` (64 MiB vibe-fs, **persistente**; o antigo `data.img` FAT32 ainda monta) | `virtio-blk-pci` | `/data` |
| `conf.img` (4 MiB GPT, `SORACONF`) | **NVMe** (`nvme,serial=SORANVME`), `snapshot=on` | gates A3a, `NVME *` (C10b) |
| `usb.img` (16 MiB, `SORAUSB0`; setor *n* começa com *n* e é preenchido com `n as u8`) | **USB** (`qemu-xhci` + `usb-storage`), `snapshot=on` | gates `XHCI init`, `USB enum` (C10c-1), `USB storage`, `USB read` (C10c-2); nome `usb` no `storage` |
| `resc.img` (64 MiB: FAT32, ext4, NTFS) | **SATA** (`ahci` + `ide-hd`), `snapshot=on` (o `ide-hd` não aceita readonly) | resgate (A3b–d), gates `AHCI *` (C10a) |

`cargo xtask reset-data` recria o disco de dados. `/data/boot.cnt` conta os boots.
