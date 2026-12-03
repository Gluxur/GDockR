"""Generate assets/gdockr.ico (and a 256 px PNG preview).

Design: a rounded dark tile holding a docked layout -- a tall accent pane on the
left, two stacked panes on the right -- echoing GDockR's Visual Studio-style frame.

Run: python assets/gen_icon.py   (requires Pillow)
"""

from pathlib import Path

from PIL import Image, ImageChops, ImageDraw

HERE = Path(__file__).resolve().parent
S = 1024  # master canvas; every size is downsampled from it

BG_TOP = (45, 48, 72)
BG_BOTTOM = (24, 26, 40)
ACCENT = (0, 122, 204)  # VS blue
ACCENT_HI = (64, 170, 255)
PANE = (210, 216, 232)
PANE_DIM = (150, 158, 182)


def vertical_gradient(size, top, bottom):
    grad = Image.new("RGB", (1, size))
    for y in range(size):
        t = y / (size - 1)
        grad.putpixel((0, y), tuple(round(a + (b - a) * t) for a, b in zip(top, bottom)))
    return grad.resize((size, size))


def rounded_mask(size, box, radius):
    m = Image.new("L", (size, size), 0)
    ImageDraw.Draw(m).rounded_rectangle(box, radius=radius, fill=255)
    return m


def master():
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))

    # Tile.
    margin = 40
    tile = (margin, margin, S - margin, S - margin)
    img.paste(vertical_gradient(S, BG_TOP, BG_BOTTOM), (0, 0), rounded_mask(S, tile, 200))

    d = ImageDraw.Draw(img)
    pad = 150
    gap = 48
    r = 56
    left, top, right, bottom = pad, pad, S - pad, S - pad
    split_x = left + (right - left) * 0.46

    # Left pane: accent, with a lighter "title bar" band.
    lp = (left, top, split_x - gap / 2, bottom)
    d.rounded_rectangle(lp, radius=r, fill=ACCENT)
    band = Image.new("L", (S, S), 0)
    ImageDraw.Draw(band).rectangle((left, top, split_x, top + 110), fill=255)
    img.paste(ACCENT_HI, (0, 0), ImageChops.multiply(band, rounded_mask(S, lp, r)))

    # Right panes: stacked.
    split_y = top + (bottom - top) * 0.52
    d.rounded_rectangle((split_x + gap / 2, top, right, split_y - gap / 2), radius=r, fill=PANE)
    d.rounded_rectangle((split_x + gap / 2, split_y + gap / 2, right, bottom), radius=r, fill=PANE_DIM)

    return img


def main():
    img = master()
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    frames = [img.resize((n, n), Image.LANCZOS) for n in sizes]
    frames[-1].save(HERE / "gdockr.png")
    frames[-1].save(HERE / "gdockr.ico", sizes=[(n, n) for n in sizes], append_images=frames[:-1])
    print("wrote", HERE / "gdockr.ico")


if __name__ == "__main__":
    main()
