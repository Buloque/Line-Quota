"""Gera assets/provider-icons.bgra a partir de docs/images/provider-icons/*.png (logotipos originais, 256x256).

Formato: imagens de 64x64, uma após a outra na ordem de NAMES, em BGRA com alpha pré-multiplicado — o que o
AlphaBlend do Windows espera, então o widget não precisa de um decodificador de PNG. Requer Pillow.
A ordem tem que bater com `logo_index` em crates/ui/src/win/logos.rs.
"""

from pathlib import Path

from PIL import Image, ImageFilter

SIDE = 64
NAMES = ["claude", "codex", "opencode", "opencode-light", "cursor", "cursor-light", "antigravity"]
ROOT = Path(__file__).resolve().parent.parent

data = bytearray()
for name in NAMES:
    img = Image.open(ROOT / "docs/images/provider-icons" / f"{name}.png").convert("RGBA")
    if name == "claude":
        # Raios finos somem a 15 px: engrossa cerca de 1% do lado, sem mudar o desenho.
        alpha = img.getchannel("A").filter(ImageFilter.MaxFilter(7))
        img = Image.new("RGBA", img.size, (0xD9, 0x77, 0x57))
        img.putalpha(alpha)
    r, g, b, a = img.convert("RGBa").resize((SIDE, SIDE), Image.Resampling.BOX).split()
    # tobytes() não aceita "RGBa" com os canais trocados: remonta como RGBA só para ordenar os bytes.
    data += Image.merge("RGBA", (b, g, r, a)).tobytes()
(ROOT / "assets/provider-icons.bgra").write_bytes(data)
print(f"{len(NAMES)} logotipos, {len(data)} bytes")
