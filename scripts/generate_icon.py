#!/usr/bin/env python3
"""Generates the multi-resolution ClipIsland Windows .ico and visual preview sheet."""

import math
import os
from PIL import Image, ImageDraw, ImageFilter


def render_clipisland_icon(size: int = 1024) -> Image.Image:
    s = size
    img = Image.new("RGBA", (s, s), (0, 0, 0, 0))

    # 1. Outer squircle mask (generous macOS-style corner radius ~23.5% with slight inset margin)
    pad = int(s * 0.045)
    box = (pad, pad, s - pad, s - pad)
    rad = int((s - 2 * pad) * 0.24)

    mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(mask).rounded_rectangle(box, radius=rad, fill=255)

    # 2. Obsidian vertical gradient background with subtle cool-indigo top sheen
    bg = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    bg_px = bg.load()
    for y in range(pad, s - pad):
        t = (y - pad) / max(1, (s - 2 * pad - 1))
        # Deep obsidian slate top (#1F2430) -> pure obsidian bottom (#0A0C10)
        r = int(31 * (1 - t) + 10 * t)
        g = int(36 * (1 - t) + 12 * t)
        b = int(48 * (1 - t) + 16 * t)
        for x in range(pad, s - pad):
            bg_px[x, y] = (r, g, b, 255)

    # Subtle radial top-center ambient blue glow (macOS Dynamic Island aura)
    glow = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    gd = ImageDraw.Draw(glow)
    gd.ellipse(
        (int(s * 0.16), int(s * -0.02), int(s * 0.84), int(s * 0.52)),
        fill=(61, 145, 255, 62),
    )
    glow = glow.filter(ImageFilter.GaussianBlur(radius=s * 0.12))
    bg = Image.alpha_composite(bg, glow)
    img.paste(bg, (0, 0), mask)

    # 3. Layered back clipboard sheet (subtle depth card behind main card)
    back_layer = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    bd = ImageDraw.Draw(back_layer)
    bd.rounded_rectangle(
        (int(s * 0.26), int(s * 0.29), int(s * 0.74), int(s * 0.80)),
        radius=int(s * 0.085),
        fill=(255, 255, 255, 26),
        outline=(255, 255, 255, 36),
        width=max(2, int(s * 0.008)),
    )
    img = Image.alpha_composite(img, back_layer)

    # 4. Primary floating clipboard card (crisp bright frosted glass card)
    card_shadow = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    ImageDraw.Draw(card_shadow).rounded_rectangle(
        (int(s * 0.22), int(s * 0.35), int(s * 0.78), int(s * 0.84)),
        radius=int(s * 0.095),
        fill=(0, 0, 0, 145),
    )
    card_shadow = card_shadow.filter(ImageFilter.GaussianBlur(radius=s * 0.032))
    img = Image.alpha_composite(img, card_shadow)

    card_box = (int(s * 0.22), int(s * 0.33), int(s * 0.78), int(s * 0.82))
    card_rad = int(s * 0.095)
    card_mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(card_mask).rounded_rectangle(card_box, radius=card_rad, fill=255)

    card_grad = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    cpx = card_grad.load()
    cy0, cy1 = card_box[1], card_box[3]
    for y in range(cy0, cy1):
        t = (y - cy0) / max(1, (cy1 - cy0 - 1))
        # Crisp pearl-white top (#F7F9FC) -> soft cool silver bottom (#DCE3EE)
        r = int(247 * (1 - t) + 220 * t)
        g = int(249 * (1 - t) + 227 * t)
        b = int(252 * (1 - t) + 238 * t)
        for x in range(card_box[0], card_box[2]):
            cpx[x, y] = (r, g, b, 255)
    card_layer = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    card_layer.paste(card_grad, (0, 0), card_mask)
    img = Image.alpha_composite(img, card_layer)

    # 5. Clean minimalist content lines inside the floating card (reads great even at 16px)
    lines = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    ld = ImageDraw.Draw(lines)
    # Primary content bar
    ld.rounded_rectangle(
        (int(s * 0.31), int(s * 0.50), int(s * 0.69), int(s * 0.57)),
        radius=int(s * 0.035),
        fill=(24, 30, 42, 205),
    )
    # Secondary shorter content bar
    ld.rounded_rectangle(
        (int(s * 0.31), int(s * 0.63), int(s * 0.57), int(s * 0.70)),
        radius=int(s * 0.035),
        fill=(24, 30, 42, 115),
    )
    img = Image.alpha_composite(img, lines)

    # 6. Signature Dynamic Island Capsule Clasp at top (electric blue gradient pill + emerald live dot)
    pill_shadow = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    ImageDraw.Draw(pill_shadow).rounded_rectangle(
        (int(s * 0.29), int(s * 0.195), int(s * 0.71), int(s * 0.375)),
        radius=int(s * 0.09),
        fill=(0, 0, 0, 150),
    )
    pill_shadow = pill_shadow.filter(ImageFilter.GaussianBlur(radius=s * 0.025))
    img = Image.alpha_composite(img, pill_shadow)

    pill_box = (int(s * 0.29), int(s * 0.175), int(s * 0.71), int(s * 0.355))
    pill_rad = int((pill_box[3] - pill_box[1]) * 0.5)
    pill_mask = Image.new("L", (s, s), 0)
    ImageDraw.Draw(pill_mask).rounded_rectangle(pill_box, radius=pill_rad, fill=255)

    pill_grad = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    ppx = pill_grad.load()
    px0, px1 = pill_box[0], pill_box[2]
    for y in range(pill_box[1], pill_box[3]):
        for x in range(px0, px1):
            t = (x - px0) / max(1, (px1 - px0 - 1))
            # Electric Apple Blue (#2563EB) -> Luminous Sky (#38BDF8)
            r = int(37 * (1 - t) + 56 * t)
            g = int(112 * (1 - t) + 189 * t)
            b = int(250 * (1 - t) + 248 * t)
            ppx[x, y] = (r, g, b, 255)
    pill_layer = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    pill_layer.paste(pill_grad, (0, 0), pill_mask)
    img = Image.alpha_composite(img, pill_layer)

    # Inner dark Dynamic Island sensor bar + emerald live indicator inside the blue clasp
    notch = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    nd = ImageDraw.Draw(notch)
    # Crisp white inner capsule dash on left + glowing emerald status dot on right
    nd.rounded_rectangle(
        (int(s * 0.365), int(s * 0.242), int(s * 0.545), int(s * 0.288)),
        radius=int(s * 0.023),
        fill=(255, 255, 255, 235),
    )
    dot_cx, dot_cy, dot_r = int(s * 0.618), int(s * 0.265), int(s * 0.032)
    nd.ellipse(
        (dot_cx - dot_r, dot_cy - dot_r, dot_cx + dot_r, dot_cy + dot_r),
        fill=(110, 255, 198, 255),
    )
    img = Image.alpha_composite(img, notch)

    # 7. Crisp outer specular glass rim on the squircle
    rim = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    ImageDraw.Draw(rim).rounded_rectangle(
        (pad + 3, pad + 3, s - pad - 3, s - pad - 3),
        radius=max(1, rad - 3),
        outline=(255, 255, 255, 52),
        width=max(2, int(s * 0.012)),
    )
    img = Image.alpha_composite(img, rim)

    # Clip cleanly to outer squircle mask
    out = Image.new("RGBA", (s, s), (0, 0, 0, 0))
    out.paste(img, (0, 0), mask)
    return out


def main() -> None:
    root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    assets_dir = os.path.join(root, "crates", "clipisland-app", "assets")
    os.makedirs(assets_dir, exist_ok=True)

    master = render_clipisland_icon(1024)
    png_256 = master.resize((256, 256), Image.Resampling.LANCZOS)
    png_256.save(os.path.join(assets_dir, "clipisland.png"))

    ico_path = os.path.join(assets_dir, "clipisland.ico")
    sizes = [(256, 256), (128, 128), (64, 64), (48, 48), (32, 32), (24, 24), (16, 16)]
    master.save(ico_path, format="ICO", sizes=sizes)

    # Preview contact sheet on both light & dark halves
    sheet = Image.new("RGBA", (620, 320), (244, 246, 250, 255))
    draw = ImageDraw.Draw(sheet)
    draw.rectangle((310, 0, 620, 320), fill=(18, 20, 26, 255))
    for half_x in (0, 310):
        s128 = master.resize((128, 128), Image.Resampling.LANCZOS)
        s64 = master.resize((64, 64), Image.Resampling.LANCZOS)
        s32 = master.resize((32, 32), Image.Resampling.LANCZOS)
        s16 = master.resize((16, 16), Image.Resampling.LANCZOS)
        sheet.alpha_composite(s128, (half_x + 36, 48))
        sheet.alpha_composite(s64, (half_x + 194, 64))
        sheet.alpha_composite(s32, (half_x + 194, 152))
        sheet.alpha_composite(s16, (half_x + 242, 160))

    scratch_dir = "/home/antigravity/.gemini/jetski/brain/v1/default/jetski_remote_agents_3p_devbox/941eb3ae-3f90-4e22-ab88-4d6baf4a3f67/scratch"
    os.makedirs(scratch_dir, exist_ok=True)
    preview_path = os.path.join(scratch_dir, "clipisland_icon_preview.png")
    sheet.save(preview_path)
    print(f"Generated {ico_path} and {preview_path}")


if __name__ == "__main__":
    main()
