"""Draws the NAIA Wake icons into src-tauri/icons/. Needs Pillow and the DejaVu font.

  uv run --with pillow apps/demo/make_icons.py
"""
import io
import struct
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

ICONS = Path(__file__).resolve().parent / 'src-tauri/icons'
FONT = '/usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf'
NAVY, TEAL, WHITE = '#0E1726', '#22D3EE', '#FFFFFF'
SCALE = 4  # drawn at 4x and scaled down for smooth edges
PNG = {'icon.png': 1024, '32x32.png': 32, '128x128.png': 128, '128x128@2x.png': 256}
ICNS = {'ic07': 128, 'ic08': 256, 'ic09': 512, 'ic10': 1024, 'ic11': 32, 'ic12': 64, 'ic13': 256, 'ic14': 512}


def draw():
    s = SCALE
    image = Image.new('RGBA', (1024 * s, 1024 * s), (0, 0, 0, 0))
    d = ImageDraw.Draw(image)
    # An 820 px square in the middle of a 1024 px canvas.
    d.rounded_rectangle([102 * s, 102 * s, 922 * s, 922 * s], radius=184 * s, fill=NAVY)
    width, gap, middle = 58, 34, 420
    heights = [130, 250, 370, 450, 330, 230, 120]
    x = 512 - (len(heights) * width + (len(heights) - 1) * gap) / 2
    for h in heights:
        bar = [x * s, (middle - h / 2) * s, (x + width) * s, (middle + h / 2) * s]
        d.rounded_rectangle(bar, radius=width / 2 * s, fill=TEAL)
        x += width + gap
    d.text((512 * s, 770 * s), 'NAIA', font=ImageFont.truetype(FONT, 180 * s), fill=WHITE, anchor='mm')
    return image


def png(image, size):
    out = io.BytesIO()
    image.resize((size, size), Image.LANCZOS).save(out, 'PNG', optimize=True)
    return out.getvalue()


def main():
    ICONS.mkdir(parents=True, exist_ok=True)
    image = draw()
    for name, size in PNG.items():
        (ICONS / name).write_bytes(png(image, size))
    chunks = b''
    for kind, size in ICNS.items():
        data = png(image, size)
        chunks += kind.encode() + struct.pack('>I', len(data) + 8) + data
    (ICONS / 'icon.icns').write_bytes(b'icns' + struct.pack('>I', len(chunks) + 8) + chunks)
    for path in sorted(ICONS.iterdir()):
        with Image.open(path) as icon:
            print(f'{path.name}: {icon.width}x{icon.height}, {path.stat().st_size} bytes')


if __name__ == '__main__':
    main()
