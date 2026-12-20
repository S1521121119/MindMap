"""產生 assets/app.ico：藍底圓角方塊，中央節點以曲線連到三個彩色子節點。"""
import sys
from pathlib import Path
from PIL import Image, ImageDraw

S = 1024


def bezier(p0, p1, p2, p3, n=64):
    pts = []
    for i in range(n + 1):
        t = i / n
        u = 1 - t
        x = u**3 * p0[0] + 3 * u * u * t * p1[0] + 3 * u * t * t * p2[0] + t**3 * p3[0]
        y = u**3 * p0[1] + 3 * u * u * t * p1[1] + 3 * u * t * t * p2[1] + t**3 * p3[1]
        pts.append((x, y))
    return pts


def draw() -> Image.Image:
    img = Image.new("RGBA", (S, S), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    d.rounded_rectangle((40, 40, S - 40, S - 40), radius=190, fill=(0, 103, 192, 255))
    d.rounded_rectangle((40, 40, S - 40, S - 70), radius=190, fill=(0, 120, 215, 255))
    root = (110, 430, 430, 594)
    kids = [
        ((600, 150, 920, 300), (246, 235, 223), (190, 140, 90)),
        ((600, 437, 920, 587), (223, 246, 223), (90, 170, 90)),
        ((600, 724, 920, 874), (236, 223, 246), (150, 100, 190)),
    ]
    start = (root[2], (root[1] + root[3]) / 2)
    for box, _, _ in kids:
        end = (box[0], (box[1] + box[3]) / 2)
        mid = (start[0] + end[0]) / 2
        for x, y in bezier(start, (mid, start[1]), (mid, end[1]), end, n=400):
            d.ellipse((x - 17, y - 17, x + 17, y + 17), fill=(255, 255, 255, 255))
    d.rounded_rectangle(root, radius=40, fill=(255, 255, 255, 255))
    for box, fill, edge in kids:
        d.rounded_rectangle(box, radius=34, fill=fill + (255,), outline=edge + (255,), width=18)
    for y in (500, 540):
        d.rounded_rectangle((165, y - 9, 375, y + 9), radius=9, fill=(0, 103, 192, 255))
    return img


def main() -> None:
    out = Path(sys.argv[1])
    big = draw()
    sizes = [16, 20, 24, 32, 40, 48, 64, 128, 256]
    big.resize((256, 256), Image.LANCZOS).save(out, sizes=[(s, s) for s in sizes])
    big.resize((256, 256), Image.LANCZOS).save(out.with_suffix(".png"))


if __name__ == "__main__":
    main()
