#!/bin/sh
# Gera a imagem de teste do sora-ntfs (precisa de ntfs-3g e FUSE).
# A imagem fica versionada comprimida (ntfs.img.gz).
set -eu
cd "$(dirname "$0")"
M=$(mktemp -d)
rm -f ntfs.img
truncate -s 16M ntfs.img
mkntfs -q -F -f -c 4096 -L SORANTFS ntfs.img >/dev/null 2>&1
ntfs-3g ntfs.img "$M"
trap 'umount "$M" 2>/dev/null || true; rmdir "$M"' EXIT
mkdir -p "$M/Documentos Importantes" "$M/dados" "$M/muitos"
printf 'disco NTFS de teste do SORAOS\n' > "$M/leiame.txt"
printf 'ola do NTFS\n' > "$M/Documentos Importantes/nota.txt"
printf 'acentuação: ção\n' > "$M/Documentos Importantes/relatório.txt"
python3 -c "import sys; sys.stdout.buffer.write(bytes(i % 251 for i in range(300000)))" > "$M/dados/grande.bin"
# Esparso: 1 MiB de buraco e depois 6 bytes.
python3 -c "
f = open('$M/dados/esparso.bin', 'wb'); f.seek(1048576); f.write(b'fim!\n\n'); f.close()"
i=0; while [ $i -lt 300 ]; do printf 'arquivo %03d\n' $i > "$M/muitos/arq$(printf %03d $i).txt"; i=$((i+1)); done
# 30 hard links com nomes longos: os $FILE_NAME não cabem num registro de 1 KiB e
# o NTFS cria um $ATTRIBUTE_LIST com registros de extensão.
mkdir -p "$M/links"
printf 'muitos nomes\n' > "$M/links/original.txt"
for i in $(seq -w 1 30); do ln "$M/links/original.txt" "$M/links/um nome bem comprido numero $i para encher o registro.txt"; done
sync
umount "$M"
trap - EXIT
rmdir "$M"
gzip -9 -n -f ntfs.img
ls -l ntfs.img.gz
