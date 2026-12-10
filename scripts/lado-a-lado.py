#!/usr/bin/env python3
"""Ferramenta de olho (nao e teste): captura e ouro lado a lado, ampliados, de um recorte.
Uso: scripts/lado-a-lado.py <captura.png> <ouro.png> <saida.png> [x y w h [zoom]]
Precisa de Pillow (so para ver; a comparacao dos testes e em Rust)."""
import sys
from PIL import Image

cap, gold, out = Image.open(sys.argv[1]).convert("RGBA"), Image.open(sys.argv[2]).convert("RGBA"), sys.argv[3]
x, y, w, h = (int(v) for v in sys.argv[4:8]) if len(sys.argv) >= 8 else (0, 0, gold.width, gold.height)
zoom = int(sys.argv[8]) if len(sys.argv) > 8 else 1
box = (x, y, x + w, y + h)
bg = Image.new("RGBA", cap.size, (0, 0, 0, 255))
bg.alpha_composite(cap)
bg2 = Image.new("RGBA", gold.size, (0, 0, 0, 255))
bg2.alpha_composite(gold)
a, b = bg.crop(box), bg2.crop(box)
a = a.resize((w * zoom, h * zoom), Image.NEAREST)
b = b.resize((w * zoom, h * zoom), Image.NEAREST)
sheet = Image.new("RGB", (a.width * 2 + 12, a.height), (255, 0, 255))
sheet.paste(a.convert("RGB"), (0, 0))
sheet.paste(b.convert("RGB"), (a.width + 12, 0))
sheet.save(out)
print(out, sheet.size, "esquerda: captura, direita: ouro")
