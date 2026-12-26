#!/usr/bin/env python3
"""Makes the test pictures of this folder: small ones in each form the encoders write, with the
sum of the pixels the reference decoder (djpeg) sees in them. Needs cjpeg, djpeg and python3 with
PIL; run it as `python3 -I make.py` in libs/jpeg/tests."""
import os
import subprocess

from PIL import Image

W, H = 45, 37


def scene():
    im = Image.new("RGB", (W, H))
    for y in range(H):
        for x in range(W):
            c = (x * 5 % 256, (x * y) % 256, 255 - y * 6)
            if (x - 28) ** 2 + (y - 15) ** 2 < 90:
                c = (250, 30, 20)
            if y == 20 or x == 11:
                c = (255, 255, 255)
            im.putpixel((x, y), c)
    return im


def fnv(b):
    h = 0xCBF29CE484222325
    for v in b:
        h = (h ^ v) * 0x100000001B3 % (1 << 64)
    return h


ORDER = """0,1,2: 0-0, 0, 1;
0: 1-9, 0, 2;
2: 1-63, 0, 1;
1: 1-63, 0, 1;
0: 10-63, 0, 2;
0: 1-63, 2, 1;
0,1,2: 0-0, 1, 0;
2: 1-63, 1, 0;
1: 1-63, 1, 0;
0: 1-63, 1, 0;
"""
os.makedirs("pictures", exist_ok=True)
os.chdir("pictures")
scene().save("t.ppm")
open("t.txt", "w").write(ORDER)
open("u.txt", "w").write("0;\n1;\n2;\n")
FORMS = {
    "444": ["-sample", "1x1"],
    "422": ["-sample", "2x1"],
    "420": ["-sample", "2x2"],
    "440": ["-sample", "1x2"],
    "411": ["-sample", "4x1"],
    "410": ["-sample", "4x2"],
    "grey": ["-grayscale"],
    "rgb": ["-rgb"],
    "restart": ["-sample", "2x2", "-restart", "2B"],
    "best": ["-quality", "100", "-sample", "1x1"],
    "worst": ["-quality", "1", "-sample", "2x2"],
    "progressive": ["-progressive", "-sample", "2x2"],
    "progressive-restart": ["-progressive", "-sample", "2x1", "-restart", "3B"],
    "progressive-grey": ["-progressive", "-grayscale"],
    "progressive-odd": ["-sample", "2x2", "-scans", "t.txt"],
    "one-by-one": ["-sample", "2x2", "-scans", "u.txt"],
}
sums = []
for name, args in FORMS.items():
    subprocess.run(["cjpeg", "-quality", "60", *args, "-outfile", name + ".jpg", "t.ppm"], check=True)
    ppm = subprocess.run(["djpeg", "-dct", "int", "-rgb", "-ppm", name + ".jpg"], check=True, capture_output=True).stdout
    head = b"P6\n%d %d\n255\n" % (W, H)
    assert ppm.startswith(head) and len(ppm) == len(head) + 3 * W * H
    sums.append(f"{name} {fnv(ppm[len(head):]):016x}\n")
# Four inks (Adobe's way: stored inverted) with the pixels PIL makes of them.
im = scene().convert("CMYK")
im.save("cmyk.jpg", quality=80)
# A photo taken with the camera on its side, by its EXIF tag.
exif = Image.Exif()
exif[0x0112] = 6
scene().save("turned.jpg", quality=60, exif=exif)
open("sums.txt", "w").writelines(sums)
for f in ("t.ppm", "t.txt", "u.txt"):
    os.remove(f)
