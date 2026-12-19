import struct
import zlib
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
OUT = ROOT / "src-tauri" / "icons"
SIZE = 512


def png_bytes(size):
    rows = []
    for y in range(size):
        row = bytearray()
        row.append(0)
        for x in range(size):
            edge = x < 6 or y < 6 or x >= size - 6 or y >= size - 6
            inner = 40 < x < size - 40 and 40 < y < size - 40
            if edge:
                row.extend((46, 160, 67, 255))
            elif inner:
                row.extend((230, 237, 243, 255))
            else:
                row.extend((16, 20, 24, 255))
        rows.append(bytes(row))
    raw = b"".join(rows)

    def chunk(kind, data):
        body = kind + data
        return struct.pack(">I", len(data)) + body + struct.pack(">I", zlib.crc32(body) & 0xFFFFFFFF)

    ihdr = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b"")


def ico_bytes(png):
    header = struct.pack("<HHH", 0, 1, 1)
    entry = struct.pack("<BBBBHHII", 0, 0, 0, 0, 1, 32, len(png), 6 + 16)
    return header + entry + png


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    png = png_bytes(SIZE)
    (OUT / "icon.png").write_bytes(png)
    (OUT / "icon.ico").write_bytes(ico_bytes(png_bytes(256)))
    print(f"icons written to {OUT}")


if __name__ == "__main__":
    main()
