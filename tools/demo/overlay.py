#!/usr/bin/env python3
"""Composite crisp keystroke keycaps and feature captions onto raw.mkv,
then encode README-ready MP4 and animated WebP deliverables.
"""

import argparse
import json
import os
import subprocess
import sys
from PIL import Image, ImageDraw, ImageFont

FONT_SANS_BOLD = "/usr/share/fonts/opentype/inter/Inter-Bold.otf"
FONT_SANS_REG = "/usr/share/fonts/opentype/inter/Inter-Regular.otf"
FONT_MONO_BOLD = "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Bold.ttf"
FONT_MONO_REG = "/usr/share/fonts/truetype/jetbrains-mono/JetBrainsMono-Regular.ttf"


def load_font(preferred: str, size: int) -> ImageFont.FreeTypeFont:
    fallbacks = [
        preferred,
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSansMono.ttf",
    ]
    for path in fallbacks:
        if os.path.exists(path):
            return ImageFont.truetype(path, size)
    return ImageFont.load_default()


def clamp(v: float, lo: float = 0.0, hi: float = 1.0) -> float:
    return max(lo, min(hi, v))


def ease_out(t: float) -> float:
    t = clamp(t)
    return 1.0 - (1.0 - t) ** 3


def scale_alpha(img: Image.Image, alpha: float) -> Image.Image:
    if alpha >= 0.999:
        return img
    out = img.copy()
    a = out.getchannel("A")
    a = a.point(lambda p: int(p * alpha))
    out.putalpha(a)
    return out


class HudRenderer:
    def __init__(self, width: int, height: int):
        self.w = width
        self.h = height
        self.f_title = load_font(FONT_SANS_BOLD, 15)
        self.f_sub = load_font(FONT_SANS_REG, 13)
        self.f_key = load_font(FONT_MONO_BOLD, 15)
        self.f_key_sm = load_font(FONT_SANS_REG, 12)
        self._cap_cache: dict[tuple[str, str, str], Image.Image] = {}
        self._key_cache: dict[tuple[tuple[str, ...], str], Image.Image] = {}

    def render_caption(self, tag: str, title: str, subtitle: str) -> Image.Image:
        key = (tag, title, subtitle)
        if key in self._cap_cache:
            return self._cap_cache[key]

        dummy = ImageDraw.Draw(Image.new("RGBA", (1, 1)))
        pad_x, pad_y = 16, 11
        dot_w = 14
        t_box = dummy.textbbox((0, 0), title, font=self.f_title)
        t_w = t_box[2] - t_box[0]
        tag_w = 0
        if tag:
            gb = dummy.textbbox((0, 0), tag, font=self.f_key_sm)
            tag_w = (gb[2] - gb[0]) + 18
        s_w = 0
        if subtitle:
            sb = dummy.textbbox((0, 0), subtitle, font=self.f_sub)
            s_w = sb[2] - sb[0]

        line1_w = dot_w + t_w + (10 + tag_w if tag else 0)
        box_w = max(line1_w, s_w) + pad_x * 2
        box_h = (52 if subtitle else 34) + 2

        img = Image.new("RGBA", (box_w + 8, box_h + 8), (0, 0, 0, 0))
        d = ImageDraw.Draw(img)

        # Subtle drop shadow (alpha-composited cleanly)
        shadow = Image.new("RGBA", img.size, (0, 0, 0, 0))
        ImageDraw.Draw(shadow).rounded_rectangle(
            [4, 6, 4 + box_w, 6 + box_h],
            radius=10,
            fill=(0, 0, 0, 95),
        )
        pill = Image.new("RGBA", img.size, (0, 0, 0, 0))
        d = ImageDraw.Draw(pill)
        # Main dark pill matching web's #181818 + #78c8ff palette
        d.rounded_rectangle(
            [2, 2, 2 + box_w, 2 + box_h],
            radius=10,
            fill=(20, 23, 31, 240),
            outline=(120, 200, 255, 165),
            width=1,
        )

        # Accent dot
        dot_y = 2 + pad_y + 4
        d.ellipse([2 + pad_x, dot_y, 2 + pad_x + 8, dot_y + 8], fill=(120, 200, 255, 255))

        # Title
        tx = 2 + pad_x + dot_w
        ty = 2 + pad_y - 1
        d.text((tx, ty), title, font=self.f_title, fill=(244, 247, 252, 255))

        # Optional tag badge (e.g. "JS PLUGIN")
        if tag:
            gx = tx + t_w + 10
            gy = ty + 1
            d.rounded_rectangle(
                [gx, gy, gx + tag_w, gy + 18],
                radius=5,
                fill=(27, 47, 68, 255),
                outline=(120, 200, 255, 210),
                width=1,
            )
            d.text((gx + 9, gy + 2), tag, font=self.f_key_sm, fill=(138, 212, 255, 255))

        # Subtitle
        if subtitle:
            d.text((2 + pad_x, 2 + pad_y + 22), subtitle, font=self.f_sub, fill=(176, 189, 208, 255))

        img = Image.alpha_composite(shadow, pill)
        self._cap_cache[key] = img
        return img

    def render_keys(self, keys: list[str], note: str = "") -> Image.Image:
        cache_key = (tuple(keys), note)
        if cache_key in self._key_cache:
            return self._key_cache[cache_key]

        dummy = ImageDraw.Draw(Image.new("RGBA", (1, 1)))
        cap_h = 30
        gap = 6
        pad_x = 11
        caps = []
        total_w = 0

        special = {
            "Space", "Enter", "Esc", "Tab", "Ctrl-e", "Ctrl-n", "Ctrl-p",
            "Ctrl-d", "Ctrl-u", "Alt-p", "Shift-Tab", "Up", "Down", "Left", "Right",
        }
        glyph_map = {"↵": "Enter", "↓": "Down", "↑": "Up", "←": "Left", "→": "Right"}

        for raw_k in keys:
            k = glyph_map.get(raw_k, raw_k)
            bb = dummy.textbbox((0, 0), k, font=self.f_key)
            tw = bb[2] - bb[0]
            w = max(30, tw + pad_x * 2)
            is_spec = k in special or k.startswith("Ctrl-") or k.startswith("Alt-")
            caps.append((k, w, tw, is_spec))
            total_w += w
        if caps:
            total_w += gap * (len(caps) - 1)

        note_w = 0
        if note:
            nb = dummy.textbbox((0, 0), note, font=self.f_key_sm)
            note_w = (nb[2] - nb[0]) + 16

        tray_pad_x = 10
        tray_pad_y = 6
        tray_w = total_w + note_w + tray_pad_x * 2
        tray_h = cap_h + tray_pad_y * 2

        shadow = Image.new("RGBA", (tray_w + 8, tray_h + 8), (0, 0, 0, 0))
        ImageDraw.Draw(shadow).rounded_rectangle(
            [4, 6, 4 + tray_w, 6 + tray_h],
            radius=10,
            fill=(0, 0, 0, 100),
        )
        tray = Image.new("RGBA", (tray_w + 8, tray_h + 8), (0, 0, 0, 0))
        d = ImageDraw.Draw(tray)
        d.rounded_rectangle(
            [2, 2, 2 + tray_w, 2 + tray_h],
            radius=10,
            fill=(18, 20, 27, 238),
            outline=(78, 92, 118, 195),
            width=1,
        )

        x = 2 + tray_pad_x
        y = 2 + tray_pad_y
        for label, w, tw, is_spec in caps:
            # Keycap 3D bottom lip
            d.rounded_rectangle([x, y + 2, x + w, y + cap_h + 1], radius=6, fill=(10, 12, 17, 255))
            if is_spec:
                fill = (28, 44, 65, 255)
                outline = (120, 200, 255, 220)
                fg = (142, 214, 255, 255)
            else:
                fill = (35, 39, 50, 255)
                outline = (92, 104, 128, 235)
                fg = (242, 246, 252, 255)
            d.rounded_rectangle([x, y, x + w, y + cap_h - 1], radius=6, fill=fill, outline=outline, width=1)
            tx = x + (w - tw) // 2
            ty = y + 5
            d.text((tx, ty), label, font=self.f_key, fill=fg)
            x += w + gap

        if note:
            d.text((x + 6, y + 7), note, font=self.f_key_sm, fill=(182, 194, 214, 255))

        img = Image.alpha_composite(shadow, tray)
        self._key_cache[cache_key] = img
        return img


def probe_video(path: str) -> tuple[int, int, float]:
    out = subprocess.check_output(
        [
            "ffprobe",
            "-v", "error",
            "-select_streams", "v:0",
            "-show_entries", "stream=width,height,r_frame_rate",
            "-of", "json",
            path,
        ],
        text=True,
    )
    s = json.loads(out)["streams"][0]
    num, den = s["r_frame_rate"].split("/")
    fps = float(num) / float(den)
    return int(s["width"]), int(s["height"]), fps


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--raw", required=True, help="Raw lossless x11grab video")
    ap.add_argument("--events", required=True, help="Recorded timeline events JSON")
    ap.add_argument("--mp4", required=True, help="Output MP4 path")
    ap.add_argument("--webp", required=True, help="Output animated WebP path")
    ap.add_argument("--webp-width", type=int, default=1080)
    ap.add_argument("--webp-fps", type=int, default=15)
    args = ap.parse_args()

    with open(args.events, "r", encoding="utf-8") as f:
        timeline = json.load(f)

    trim_start = float(timeline.get("trim_start", 0.0))
    trim_end = timeline.get("trim_end")
    captions = timeline.get("captions", [])
    keystrokes = timeline.get("keystrokes", [])

    width, height, fps = probe_video(args.raw)
    hud = HudRenderer(width, height)

    # Decode raw frames starting at trim_start
    dec_cmd = ["ffmpeg", "-v", "error"]
    if trim_start > 0:
        dec_cmd += ["-ss", f"{trim_start:.3f}"]
    dec_cmd += ["-i", args.raw]
    if trim_end is not None and trim_end > trim_start:
        dec_cmd += ["-t", f"{trim_end - trim_start:.3f}"]
    dec_cmd += ["-f", "rawvideo", "-pix_fmt", "rgb24", "-"]

    # Encode high-quality MP4 from composited RGB24 stream
    os.makedirs(os.path.dirname(os.path.abspath(args.mp4)), exist_ok=True)
    enc_cmd = [
        "ffmpeg", "-v", "error", "-y",
        "-f", "rawvideo",
        "-pix_fmt", "rgb24",
        "-s", f"{width}x{height}",
        "-r", f"{fps:.6f}",
        "-i", "-",
        "-c:v", "libx264",
        "-preset", "slow",
        "-crf", "18",
        "-pix_fmt", "yuv420p",
        "-movflags", "+faststart",
        args.mp4,
    ]

    dec = subprocess.Popen(dec_cmd, stdout=subprocess.PIPE)
    enc = subprocess.Popen(enc_cmd, stdin=subprocess.PIPE)

    frame_bytes = width * height * 3
    frame_idx = 0
    fade_in = 0.16
    fade_out = 0.22

    while True:
        buf = dec.stdout.read(frame_bytes)
        if len(buf) < frame_bytes:
            break
        t = trim_start + (frame_idx / fps)

        # Find active caption
        active_cap = None
        for c in captions:
            if c["start"] <= t <= c["end"]:
                a_in = ease_out((t - c["start"]) / fade_in)
                a_out = ease_out((c["end"] - t) / fade_out)
                alpha = min(a_in, a_out)
                active_cap = (c, alpha)

        # Find latest active keystroke badge
        active_key = None
        for k in keystrokes:
            if k["start"] <= t <= k["end"]:
                a_in = ease_out((t - k["start"]) / 0.10)
                a_out = ease_out((k["end"] - t) / 0.24)
                alpha = min(a_in, a_out)
                active_key = (k, alpha)

        if active_cap is not None or active_key is not None:
            frame = Image.frombytes("RGB", (width, height), buf)
            if active_cap is not None:
                c, alpha = active_cap
                pill = hud.render_caption(c.get("tag", ""), c["title"], c.get("subtitle", ""))
                pill = scale_alpha(pill, alpha)
                px = width - pill.width - 14
                py = 12
                frame.paste(pill, (px, py), pill)
            if active_key is not None:
                k, alpha = active_key
                tray = hud.render_keys(k["keys"], k.get("note", ""))
                tray = scale_alpha(tray, alpha)
                kx = width - tray.width - 14
                # Sit cleanly above web's 24px bottom status bar
                ky = height - 24 - tray.height - 6
                frame.paste(tray, (kx, ky), tray)
            enc.stdin.write(frame.tobytes())
        else:
            enc.stdin.write(buf)

        frame_idx += 1

    dec.stdout.close()
    enc.stdin.close()
    dec.wait()
    if enc.wait() != 0:
        sys.exit("ffmpeg MP4 encode failed")

    # Convert crisp MP4 -> optimized animated WebP for README embedding
    os.makedirs(os.path.dirname(os.path.abspath(args.webp)), exist_ok=True)
    webp_cmd = [
        "ffmpeg", "-v", "error", "-y",
        "-i", args.mp4,
        "-vf", f"fps={args.webp_fps},scale={args.webp_width}:-2:flags=lanczos",
        "-c:v", "libwebp_anim",
        "-lossless", "0",
        "-compression_level", "6",
        "-q:v", "74",
        "-loop", "0",
        "-preset", "text",
        "-an",
        args.webp,
    ]
    subprocess.run(webp_cmd, check=True)
    mp4_mb = os.path.getsize(args.mp4) / (1024 * 1024)
    webp_mb = os.path.getsize(args.webp) / (1024 * 1024)
    print(f"Encoded {frame_idx} frames ({frame_idx / fps:.1f}s):")
    print(f"  MP4:  {args.mp4} ({mp4_mb:.2f} MB)")
    print(f"  WebP: {args.webp} ({webp_mb:.2f} MB)")


if __name__ == "__main__":
    main()
