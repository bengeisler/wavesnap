"""Adds a bar below the frames of a recording: the key that is pressed, and what it does.

As a program: python3 subtitles.py IN.gif SUBTITLES.json OUT.gif, where SUBTITLES.json has lists of [seconds, key, text].
"""

import json, sys
from collections import Counter

from PIL import Image, ImageDraw, ImageFont

BAR = 52
BACKGROUND, KEY, TEXT = "#1f2328", "#ffffff", "#ffffff"


def font(name, size):
    for file in (f"DejaVuSans{name}.ttf", f"/usr/share/fonts/truetype/dejavu/DejaVuSans{name}.ttf"):
        try:
            return ImageFont.truetype(file, size)
        except OSError:
            continue
    return ImageFont.load_default(size)


def before(text, key):
    """How many seconds a subtitle is there before something happens, and after it."""
    return 1.0 if key else 0.6, max(1.6, len(text) / 20)


def with_bar(image, key, text):
    out = Image.new("RGB", (image.width, image.height + BAR), BACKGROUND)
    out.paste(image, (0, 0))
    draw = ImageDraw.Draw(out)
    middle, x = image.height + BAR / 2, 20
    if key:
        bold = font("Mono-Bold", 20)
        width = max(34, draw.textlength(key, bold) + 22)
        draw.rounded_rectangle((x, middle - 17, x + width, middle + 17), 6, fill=KEY)
        draw.text((x + width / 2, middle), key, BACKGROUND, bold, anchor="mm")
        x += width + 16
    draw.text((x, middle), text, TEXT, font("", 19), anchor="lm")
    return out


def save(frames, out):
    """Writes frames of [image, seconds], with the same exact colors in all of them, so that nothing flickers."""
    images = [image for image, _ in frames]
    colors = Counter()
    for image in images:
        colors.update({color: count for count, color in image.getcolors(image.width * image.height)})
    palette = Image.new("P", (1, 1))
    palette.putpalette([value for color, _ in colors.most_common(128) for value in color])
    images = [image.quantize(palette=palette, dither=Image.Dither.NONE) for image in images]
    durations = [max(20, round(seconds * 1000)) for _, seconds in frames]
    images[0].save(out, save_all=True, append_images=images[1:], duration=durations, loop=0, optimize=True)


if __name__ == "__main__":
    recording, subtitles, out = sys.argv[1:]
    with open(subtitles) as file:
        subtitles = json.load(file)
    image, frames, now = Image.open(recording), [], 0.0
    for i in range(image.n_frames):
        image.seek(i)
        picture, end = image.convert("RGB"), now + image.info["duration"] / 1000
        # A frame can stay for longer than a subtitle.
        cuts = [now] + [at for at, *_ in subtitles if now < at < end] + [end]
        for start, stop in zip(cuts, cuts[1:]):
            key, text = next(((key, text) for at, key, text in reversed(subtitles) if at <= start + 0.001), ("", ""))
            frames.append([with_bar(picture, key, text), stop - start])
        now = end
    save(frames, out)
