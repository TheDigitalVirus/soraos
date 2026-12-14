#!/bin/sh
# Gera as imagens de teste do sora-ext4 (precisa de e2fsprogs >= 1.43, sem root).
# As imagens ficam versionadas comprimidas (ext4.img.gz, ext2.img.gz).
set -eu
cd "$(dirname "$0")"
T=$(mktemp -d)
trap 'rm -rf "$T"' EXIT
export E2FSPROGS_FAKE_TIME=1767225600   # 2026-01-01, para datas fixas

# ext4 moderna: extents, 64 bits, metadata_csum, flex_bg, dir_index (htree).
mkdir -p "$T/e4/Documentos Importantes" "$T/e4/dados" "$T/e4/muitos"
printf 'disco ext4 de teste do SORAOS\n' > "$T/e4/leiame.txt"
printf 'ola do ext4\n' > "$T/e4/Documentos Importantes/nota.txt"
python3 -c "import sys; sys.stdout.buffer.write(bytes(i % 251 for i in range(300000)))" > "$T/e4/dados/grande.bin"
i=0; while [ $i -lt 300 ]; do printf 'arquivo %03d\n' $i > "$T/e4/muitos/arq$(printf %03d $i).txt"; i=$((i+1)); done
ln -s leiame.txt "$T/e4/link"
rm -f ext4.img
mke2fs -q -t ext4 -b 4096 -I 256 -L SORAEXT4 -U 50524153-4f45-5854-3400-000000000001 \
  -E hash_seed=50524153-4f45-5854-3400-000000000002 -d "$T/e4" ext4.img 8M
# Reindexa as pastas grandes (htree), como num disco usado de verdade.
e2fsck -fyD ext4.img >/dev/null 2>&1 || true

# ext2 com blocos de 1 KiB: grande.bin (300000 B) usa blocos indiretos duplos.
mkdir -p "$T/e2"
printf 'disco ext2 de teste do SORAOS\n' > "$T/e2/leiame.txt"
cp "$T/e4/dados/grande.bin" "$T/e2/grande.bin"
rm -f ext2.img
mke2fs -q -t ext2 -b 1024 -L SORAEXT2 -U 50524153-4f45-5854-3200-000000000001 -d "$T/e2" ext2.img 4M

gzip -9 -n -f ext4.img ext2.img
ls -l ext4.img.gz ext2.img.gz
