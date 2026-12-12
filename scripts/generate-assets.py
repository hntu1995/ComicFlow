"""Generate crisp Windows 11 MSIX PNG assets matching ComicFlow's open comic book emblem."""

from pathlib import Path
import math
import struct
import zlib


def render_comic_asset(width: int, height: int, transparent_outside: bool = False) -> bytes:
    rows = bytearray()
    cx = width / 2.0
    cy = height / 2.0
    badge_half = min(width, height) * (0.44 if transparent_outside else 0.34)
    corner_r = badge_half * 0.42

    bg_r, bg_g, bg_b = 16, 17, 20  # #101114

    for y in range(height):
        rows.append(0)
        fy = y + 0.5
        for x in range(width):
            fx = x + 0.5

            # Signed distance to rounded-square badge
            dx = abs(fx - cx) - (badge_half - corner_r)
            dy = abs(fy - cy) - (badge_half - corner_r)
            outside = math.hypot(max(dx, 0.0), max(dy, 0.0)) + min(max(dx, dy), 0.0) - corner_r

            if outside > 0.75:
                if transparent_outside:
                    rows.extend((0, 0, 0, 0))
                else:
                    rows.extend((bg_r, bg_g, bg_b, 255))
                continue

            badge_alpha = max(0.0, min(1.0, 1.0 - (outside + 0.25)))
            # Dark indigo gradient base matching generate_app_icon_rgba
            grad = max(
                0.0,
                min(
                    1.0,
                    ((fx - (cx - badge_half)) + (fy - (cy - badge_half)))
                    / max(4.0 * badge_half, 1.0),
                ),
            )
            r = 22.0 + grad * 18.0
            g = 30.0 + grad * 24.0
            b = 54.0 + grad * 44.0

            # Normalized coordinates inside emblem (-1.0..1.0)
            nx = (fx - cx) / max(badge_half, 0.01)
            ny = (fy - cy) / max(badge_half, 0.01)

            in_left_page = (-0.625 <= nx <= -0.0625) and (-0.47 <= ny <= 0.47)
            in_right_page = (0.0625 <= nx <= 0.625) and (-0.47 <= ny <= 0.47)
            in_spine = (-0.047 <= nx <= 0.047) and (-0.40 <= ny <= 0.50)

            if in_left_page or in_right_page:
                r, g, b = 236.0, 242.0, 252.0
                panel_top = -0.34 <= ny <= -0.09
                panel_bot = 0.0 <= ny <= 0.31
                left_col = -0.53 <= nx <= -0.155
                right_col = 0.155 <= nx <= 0.53
                if (left_col or right_col) and (panel_top or panel_bot):
                    r, g, b = 96.0, 165.0, 250.0
            elif in_spine:
                r, g, b = 56.0, 189.0, 248.0

            if transparent_outside:
                rows.extend((round(r), round(g), round(b), round(badge_alpha * 255.0)))
            else:
                cr = round(bg_r * (1.0 - badge_alpha) + r * badge_alpha)
                cg = round(bg_g * (1.0 - badge_alpha) + g * badge_alpha)
                cb = round(bg_b * (1.0 - badge_alpha) + b * badge_alpha)
                rows.extend((cr, cg, cb, 255))

    return bytes(rows)


def write_png(path: Path, width: int, height: int, transparent_outside: bool = False) -> None:
    raw = render_comic_asset(width, height, transparent_outside=transparent_outside)

    def chunk(tag: bytes, data: bytes) -> bytes:
        crc = zlib.crc32(tag + data) & 0xFFFFFFFF
        return struct.pack(">I", len(data)) + tag + data + struct.pack(">I", crc)

    ihdr = struct.pack(">IIBBBBB", width, height, 8, 6, 0, 0, 0)
    idat = zlib.compress(raw, level=6)
    png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", ihdr) + chunk(b"IDAT", idat) + chunk(b"IEND", b"")
    path.write_bytes(png)


def main() -> None:
    root = Path(__file__).resolve().parent.parent
    assets_dir = root / "msix" / "Assets"
    assets_dir.mkdir(parents=True, exist_ok=True)

    specs = {
        "StoreLogo.png": (50, 50, True),
        "Square44x44Logo.png": (44, 44, True),
        "Square71x71Logo.png": (71, 71, False),
        "Square150x150Logo.png": (150, 150, False),
        "Wide310x150Logo.png": (310, 150, False),
        "Square310x310Logo.png": (310, 310, False),
        "SplashScreen.png": (620, 300, False),
        "StoreListingIcon300.png": (300, 300, False),
    }
    for name, (w, h, transp) in specs.items():
        write_png(assets_dir / name, w, h, transparent_outside=transp)
    print(f"Generated {len(specs)} MSIX assets in {assets_dir}")


if __name__ == "__main__":
    main()
