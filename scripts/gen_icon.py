from PIL import Image, ImageDraw, ImageFilter
import os, math

SIZE = 1024
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
out = os.path.join(root, "src-tauri", "icons")
os.makedirs(out, exist_ok=True)

# Background: rounded square with vertical gradient (indigo -> violet)
bg = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
grad = Image.new("RGBA", (SIZE, SIZE))
gd = ImageDraw.Draw(grad)
top = (79, 70, 229)
bottom = (147, 51, 234)
for y in range(SIZE):
    t = y / (SIZE - 1)
    # ease
    c = tuple(int(top[i] + (bottom[i] - top[i]) * t) for i in range(3))
    gd.line([(0, y), (SIZE, y)], fill=c + (255,))
mask = Image.new("L", (SIZE, SIZE), 0)
md = ImageDraw.Draw(mask)
md.rounded_rectangle([40, 40, SIZE - 40, SIZE - 40], radius=220, fill=255)
bg.paste(grad, (0, 0), mask)

d = ImageDraw.Draw(bg)

# Sticker card (slightly rotated not needed) - white rounded square with yellow face
card = [212, 212, SIZE - 212, SIZE - 212]
shadow = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
sd = ImageDraw.Draw(shadow)
sd.rounded_rectangle([card[0] + 10, card[1] + 26, card[2] + 10, card[3] + 26], radius=150, fill=(20, 10, 60, 110))
shadow = shadow.filter(ImageFilter.GaussianBlur(26))
bg = Image.alpha_composite(bg, shadow)
d = ImageDraw.Draw(bg)
d.rounded_rectangle(card, radius=150, fill=(255, 255, 255, 255))

# Yellow face inside card
face = [282, 282, SIZE - 282, SIZE - 282]
d.rounded_rectangle(face, radius=120, fill=(255, 204, 51, 255))
d.rounded_rectangle(face, radius=120, outline=(230, 160, 20, 255), width=14)

# Winking left eye (arc) and right eye (dot)
d.arc([365, 400, 475, 480], start=200, end=340, fill=(60, 40, 20, 255), width=22)
d.ellipse([555, 405, 625, 475], fill=(60, 40, 20, 255))
# Smile
d.arc([400, 470, 630, 690], start=20, end=160, fill=(60, 40, 20, 255), width=26)
# Blush
blush = Image.new("RGBA", (SIZE, SIZE), (0, 0, 0, 0))
bd = ImageDraw.Draw(blush)
bd.ellipse([350, 540, 440, 590], fill=(255, 120, 120, 150))
bd.ellipse([590, 540, 680, 590], fill=(255, 120, 120, 150))
bg = Image.alpha_composite(bg, blush)
d = ImageDraw.Draw(bg)

# Little sparkle top-right of card
def star(cx, cy, r, color):
    pts = []
    for i in range(8):
        ang = math.pi / 4 * i - math.pi / 2
        rr = r if i % 2 == 0 else r * 0.32
        pts.append((cx + rr * math.cos(ang), cy + rr * math.sin(ang)))
    d.polygon(pts, fill=color)

star(790, 250, 86, (255, 255, 255, 255))
star(270, 760, 58, (253, 224, 71, 255))

bg.save(os.path.join(out, "source.png"))
print("wrote", os.path.join(out, "source.png"), bg.size, bg.mode)
