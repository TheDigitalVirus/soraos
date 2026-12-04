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
  setores de 512 B, n ≤ 256, **somente leitura**. Core: `core/kernel/src/storage.rs`
  (syscalls 25–26), pela camada `drivers/block.rs` (discos virtio, depois os
  SATA/AHCI desde a C10a, os NVMe desde a C10b e os pendrives USB desde a
  C10c-2; nomes `vdN`/`sdN`/`nvN`/`ubN`
  quando não há marcador conhecido);
  Linux: `sorad --disk IMG` (pode repetir).
- Partições: crate `core/parts` (`sora-parts`, `no_std`): MBR, GPT com CRC32 do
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
  maiúsculas). Continua **gravando** só 8.3; `set_long_name` existe para gerar
  imagens de teste. Um nome que não cabe em 8.3 agora dá "não existe" (pode ser
  um nome longo), não "nome inválido".
- Disco de teste `resc` (5º disco virtio, somente leitura), montado pelo xtask
  em `target/soraos/resc.img`: partição 1 FAT32 `SORARESC`
  (`sora_fat32::testimg::rescue_image`, nomes longos, arquivo de 70 KB),
  partição 2 ext4 (`core/ext4/fixtures/ext4.img.gz`, tipo 0x83) e partição 3
  NTFS (`core/ntfs/fixtures/ntfs.img.gz`, tipo 0x07). Total: 64 MiB.

## ext2/3/4 (A3c)
- Crate `core/ext4` (`sora-ext4`, `no_std`, **somente leitura**): blocos de
  1–64 KiB, descritores de 32/64 bits, `flex_bg`, extents (inclusive não
  inicializados), blocos indiretos até o triplo, diretórios com htree (lidos
  linearmente), links simbólicos. Recusa `meta_bg`, `inline_data`, criptografia,
  compressão e journal externo. Não aplica o journal (avisa se precisava) e não
  confere checksums.
- Imagens de teste reais em `core/ext4/fixtures/` (geradas por `make.sh` com
  `mke2fs -d` + `e2fsck -fD`): ext4 moderna (64bit, metadata_csum, pasta de 300
  arquivos com htree, link) e ext2 com blocos de 1 KiB (indireto duplo).
- `rescue` tenta FAT32, ext4 e NTFS automaticamente; `ls` mostra links como
  `nome -> destino`.

## NTFS (A3d)
- Crate `core/ntfs` (`sora-ntfs`, `no_std`, **somente leitura**): MFT (inclusive
  fragmentada), fixups, atributos residentes/não residentes, runlists com
  buracos (esparsos), `$ATTRIBUTE_LIST` (atributos em registros de extensão),
  índices `$I30` em árvore B, nomes Win32/POSIX (DOS ignorados), hard links,
  rótulo. Recusa arquivos comprimidos e criptografados. Nomes sem diferença de
  maiúsculas (aproximação da `$UpCase`). Não lê o `$LogFile`; esconde os
  registros do sistema (0–23).
- Imagem de teste real em `core/ntfs/fixtures/` (gerada por `make.sh` com
  `mkntfs` + `ntfs-3g` via FUSE): pasta de 300 arquivos (índice em árvore B),
  arquivo esparso de 1 MiB, acentos, e 30 hard links de nome longo que forçam um
  `$ATTRIBUTE_LIST`.

## sysimg v1
Gerada por `cargo xtask image` a partir de `core/rootfs/` → `target/soraos/sysimg.img`.
Montada pelo kernel do primeiro disco virtio com a magic `SORAIMG1`; sem esse
disco (PC de verdade, C11a), do **ramdisk** que o bootloader carrega do pendrive
de boot (as imagens UEFI/BIOS levam a sysimg como ramdisk). O gate `FS sysimg
ramdisk` confere que o ramdisk é idêntico ao disco. Sem disco `SORADATA`, o
`/data` é um FAT32 de 40 MiB na memória (`vfs::mount_ram_data`).

```
setor 0 (512 B)
  0   magic      "SORAIMG1"
  8   version    u32 = 1
  12  count      u32
  16  index_off  u64 (bytes)
  24  index_len  u64
  32  index_hash [u8; 32]   SHA-256 do índice
índice: count × { path_len u16, path utf-8 ("/etc/motd"), offset u64, len u64, sha256 [32] }
dados : cada arquivo alinhado a 512 B
```
- Índice verificado na montagem; cada arquivo verificado a cada leitura
  (`fs::sysimg::read`). Hash errado → `Error::HashMismatch`.
- Ainda não há assinatura: ela entra no A/B da fase C9 (ed25519 sobre o
  `index_hash`).
- Teste do gerador: `cargo test -p xtask` (relê com as regras do kernel).

## FAT32 (`core/fat32`, crate `sora-fat32`)
- `no_std` + `alloc`, `#![forbid(unsafe_code)]`, testado no host (`cargo test -p sora-fat32`).
- Trait `BlockDevice` (setores de 512 B): kernel usa `VirtioDisk`, xtask usa `FileDisk`.
- Suporta: montar, `read_file`, `write_file` (cria/substitui), `list`, `mkdir`,
  `remove` (arquivo ou diretório vazio), `exists`, `free_clusters`, `format`.
- **Só nomes 8.3** (sem LFN; entradas LFN alheias são ignoradas). Datas zeradas.
  FSInfo marcado como desconhecido. Sem cache.
- `write_file` grava os dados novos antes de trocar a entrada e só então libera
  a cadeia antiga; falta de espaço desfaz a alocação.

## VFS (`core/kernel/src/fs/vfs.rs`)
| Ponto | Sistema | Escrita |
|---|---|---|
| `/sys` | sysimg (diretórios implícitos pelos caminhos) | não (`ReadOnly`) |
| `/data` | FAT32 com rótulo `SORADATA` | sim |
Caminho fora das montagens → `NoMount`. API de arquivo inteiro: `read`, `write`,
`list`, `mkdir`, `remove`, `exists`. Ordem de locks: `DATA` → `BLK`.

## Discos no QEMU (`xtask`)
| Disco | Dispositivo | Uso |
|---|---|---|
| boot (UEFI/BIOS) | `ide-hd`, `bootindex=0` | bootloader + kernel |
| `sysimg.img` | `virtio-blk-pci`, readonly | `/sys` |
| `scratch.img` (1 MiB, recriado a cada boot) | `virtio-blk-pci` | gate `BLK rw` |
| `data.img` (64 MiB FAT32 `SORADATA`, **persistente**) | `virtio-blk-pci` | `/data` |
| `conf.img` (4 MiB GPT, `SORACONF`) | **NVMe** (`nvme,serial=SORANVME`), `snapshot=on` | gates A3a, `NVME *` (C10b) |
| `usb.img` (16 MiB, `SORAUSB0`; setor *n* começa com *n* e é preenchido com `n as u8`) | **USB** (`qemu-xhci` + `usb-storage`), `snapshot=on` | gates `XHCI init`, `USB enum` (C10c-1), `USB storage`, `USB read` (C10c-2); nome `usb` no `storage` |
| `resc.img` (64 MiB: FAT32, ext4, NTFS) | **SATA** (`ahci` + `ide-hd`), `snapshot=on` (o `ide-hd` não aceita readonly) | resgate (A3b–d), gates `AHCI *` (C10a) |

`cargo xtask reset-data` recria o disco de dados. `/data/boot.cnt` conta os boots.
