# Armazenamento

## Princípios
- **O kernel só escreve em discos explicitamente autorizados.** Hoje: o disco
  de rascunho marcado com `SORASCRT` no setor 0 (testes). Plataforma de resgate
  não pode arriscar o disco do usuário. Escrita em discos reais virá por
  capability `sora:storage` (A3) e confirmação explícita.
- Sistema **somente leitura e verificado** (`sysimg`); dados graváveis em
  partição separada (FAT32, C3b).

## sysimg v1
Gerada por `cargo xtask image` a partir de `core/rootfs/` → `target/soraos/sysimg.img`.
Montada pelo kernel do primeiro disco virtio com a magic `SORAIMG1`.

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

## Discos no QEMU (`xtask`)
| Disco | Dispositivo | Uso |
|---|---|---|
| boot (UEFI/BIOS) | `ide-hd`, `bootindex=0` | bootloader + kernel |
| `sysimg.img` | `virtio-blk-pci`, readonly | sistema |
| `scratch.img` (1 MiB, recriado a cada boot) | `virtio-blk-pci` | gate `BLK rw` |

## Próximo (C3b)
VFS mínimo (montagens `/sys` → sysimg, `/data` → FAT32) + FAT32 com escrita
(referência: KPIO `storage/src/fs/fat32.rs`) num terceiro disco de dados.
