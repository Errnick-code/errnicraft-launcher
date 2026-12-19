from pathlib import Path
from PIL import Image, ImageDraw

SOURCE = Path(r"C:\Users\Errnick_\Desktop\EC\EC_ava.png")
OUT = Path(__file__).resolve().parent.parent / "src-tauri" / "icons"
SIZE = 512
RADIUS_RATIO = 0.22


def rounded(img):
    mask = Image.new("L", img.size, 0)
    draw = ImageDraw.Draw(mask)
    radius = int(img.size[0] * RADIUS_RATIO)
    draw.rounded_rectangle([0, 0, img.size[0] - 1, img.size[1] - 1], radius=radius, fill=255)
    out = img.convert("RGBA")
    out.putalpha(mask)
    return out


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    src = Image.open(SOURCE).convert("RGBA")
    base = src.resize((SIZE, SIZE), Image.LANCZOS)
    icon = rounded(base)
    icon.save(OUT / "icon.png")
    icon.save(
        OUT / "icon.ico",
        format="ICO",
        sizes=[(16, 16), (24, 24), (32, 32), (48, 48), (64, 64), (128, 128), (256, 256)],
    )
    print(f"icon written to {OUT} from {SOURCE}")


if __name__ == "__main__":
    main()
