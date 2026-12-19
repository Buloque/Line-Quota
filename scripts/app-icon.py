"""Gera assets/icon.ico a partir de assets/icon.png (256x256). Requer Pillow.

Só a imagem de 256 px vai em PNG; as menores vão no formato clássico (BMP de 32 bits com máscara), que todas as telas
do Windows leem. Até 48 px o desenho é ampliado e ganha uma borda clara, para não sumir em fundo escuro.
"""

import io
import struct
from pathlib import Path

from PIL import Image, ImageDraw

ROOT = Path(__file__).resolve().parent.parent
SOURCE = Image.open(ROOT / "assets/icon.png").convert("RGBA")
SIZES = [16, 20, 24, 32, 40, 48, 64, 96, 128, 256]


def picture(size: int) -> Image.Image:
    if size > 48:
        return SOURCE.resize((size, size), Image.Resampling.LANCZOS)
    n = 1024
    zoomed = SOURCE.convert("RGB").crop((30, 30, 226, 226)).resize((n, n), Image.Resampling.LANCZOS)
    radius, line = n * 22 // 100, n // size
    ImageDraw.Draw(zoomed).rounded_rectangle((0, 0, n - 1, n - 1), radius, outline=(92, 106, 140), width=line)
    mask = Image.new("L", (n, n))
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, n - 1, n - 1), radius, fill=255)
    zoomed.putalpha(mask)
    return zoomed.convert("RGBa").resize((size, size), Image.Resampling.BOX).convert("RGBA")


def encode(img: Image.Image) -> bytes:
    size = img.width
    if size == 256:
        out = io.BytesIO()
        img.save(out, "PNG", optimize=True)
        return out.getvalue()
    flipped = img.transpose(Image.Transpose.FLIP_TOP_BOTTOM)
    r, g, b, a = flipped.split()
    color = Image.merge("RGBA", (b, g, r, a)).tobytes()
    stride = (size + 31) // 32 * 4
    mask = bytearray(stride * size)
    for i, alpha in enumerate(a.tobytes()):
        if alpha == 0:
            mask[i // size * stride + i % size // 8] |= 0x80 >> (i % size % 8)
    header = struct.pack("<IiiHHIIiiII", 40, size, size * 2, 1, 32, 0, len(color) + len(mask), 0, 0, 0, 0)
    return header + color + bytes(mask)


images = [encode(picture(s)) for s in SIZES]
ico = bytearray(struct.pack("<HHH", 0, 1, len(SIZES)))
offset = 6 + 16 * len(SIZES)
for size, data in zip(SIZES, images):
    ico += struct.pack("<BBBBHHII", size % 256, size % 256, 0, 0, 1, 32, len(data), offset)
    offset += len(data)
(ROOT / "assets/icon.ico").write_bytes(bytes(ico) + b"".join(images))
print(f"{len(SIZES)} tamanhos, {offset} bytes")
