#!/bin/sh
# Makes the files of this folder. Needs ffmpeg with libmp3lame.
cd "$(dirname "$0")" || exit 1
tones='aevalsrc=0.5*sin(2*PI*440*t)|0.5*sin(2*PI*1000*t):s=44100:d=0.25'
make() {
    ffmpeg -v error -y -f lavfi -i "$tones" -fflags +bitexact -flags:a +bitexact -map_metadata -1 "$@"
}
# What ffmpeg makes of a file: every 37th frame of it.
some() {
    ffmpeg -v error -y $2 -i "$1" -af "asetnsamples=1,aselect='not(mod(n,37))'" -f f32le "$1.some"
}
make -c:a flac -sample_fmt s16 16.flac
make -t 0.1 -c:a flac -sample_fmt s32 -bits_per_raw_sample 24 24.flac
make -c:a libmp3lame -b:a 128k lame.mp3
make -ar 22050 -c:a libmp3lame -b:a 24k low.mp3
make -c:a mp2 -b:a 192k two.mp2
make -c:a aac -b:a 128k -aac_pns 0 aac.m4a
make -c:a aac -b:a 128k -aac_pns 0 -f adts aac.aac
some lame.mp3
some low.mp3
some two.mp2 '-f mp3 -c:a mp2float'
some aac.m4a
some aac.aac
