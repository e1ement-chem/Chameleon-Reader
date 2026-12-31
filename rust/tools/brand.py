"""Render the Windows icon set from the supplied 变色龙 cover artwork."""
from pathlib import Path
import io
import struct

from PIL import Image, ImageDraw, ImageOps

ROOT = Path(__file__).resolve().parents[1]
SIZES = (16, 20, 24, 28, 32, 40, 48, 56, 64, 72, 80, 96, 128, 256)


def artwork():
    source = ROOT / "assets/brand-source.png"
    with Image.open(source) as raw:
        cover = ImageOps.exif_transpose(raw).convert("RGBA")
    assert cover.width == cover.height
    # Preserve the supplied artwork, trimming only the outer square corners.
    mask = Image.new("L", cover.size)
    ImageDraw.Draw(mask).rounded_rectangle((0, 0, cover.width-1, cover.height-1),
                                          radius=round(cover.width * .155), fill=255)
    cover.putalpha(mask)
    return cover


def write_ico(images):
    # Store each frame verbatim. Saving a single large image as ICO would
    # downsample the detailed artwork and lose our small-size adjustments.
    directory = bytearray(struct.pack("<HHH", 0, 1, len(images)))
    data = bytearray()
    base = 6 + 16 * len(images)
    for n, frame in images.items():
        buf = io.BytesIO()
        frame.save(buf, "PNG", optimize=True)
        payload = buf.getvalue()
        directory.extend(
            struct.pack("<BBBBHHII", n % 256, n % 256, 0, 0, 1, 32, len(payload), base + len(data))
        )
        data.extend(payload)
    dest = ROOT / "chameleon.ico"
    dest.write_bytes(directory + data)
    with Image.open(dest) as check:
        assert check.ico.sizes() == {(n, n) for n in images}
        for n, frame in images.items():
            assert check.ico.getimage((n, n)).tobytes() == frame.tobytes()


def preview(images):
    # Native ICO sizes and the app's 16-pixel reduction of the large PNG.
    report = Image.new("RGB", (872, 584), "#d9d9d9")
    pen = ImageDraw.Draw(report)
    for y, paper in [(0, "#fdfdfa"), (292, "#191e21")]:
        pen.rectangle((0, y, report.width, y + 291), paper)
        for x, n in [(149, 256), (395, 128), (551, 64), (642, 32), (707, 24), (761, 16)]:
            frame = images[n]
            report.paste(frame, (x - n // 2, y + 146 - n // 2), frame)
        tray = images[256].resize((16, 16), Image.Resampling.LANCZOS)
        report.paste(tray, (807, y + 138), tray)
    (ROOT / "reports").mkdir(exist_ok=True)
    report.save(ROOT / "reports" / "brand-icons.png", optimize=True)


if __name__ == "__main__":
    cover = artwork()
    icons = {n: cover.resize((n,n),Image.Resampling.LANCZOS) for n in SIZES}
    icons[256].save(ROOT / "chameleon.png", optimize=True)
    write_ico(icons)
    preview(icons)
