"""Records a page in Chromium as a GIF: python3 browser.py PAGE OUT.gif STEPS…

With OUT.png, it is a picture of the last step.

A step is one of these, where X and Y are pixels:

    wait=SECONDS    key=K    move=X,Y    drag=X1,Y1,X2,Y2    scroll=Y

Needs Pillow. The pointer and the keys are drawn into the page, as a headless browser shows neither.
"""

import base64, io, json, os, shutil, subprocess, sys, tempfile, time
from collections import Counter

from PIL import Image

WIDTH, HEIGHT = 1100, int(os.environ.get("HEIGHT", 620))
FRAME = 0.1  # seconds
POINTER = """
const pointer = document.createElement("div");
pointer.innerHTML = '<svg width="18" height="22"><path d="M1 1V17L5 13L8 20L11 19L8 12H14Z" fill="#000" stroke="#fff"/></svg>';
pointer.style = "position:fixed;left:-50px;top:0;z-index:99;pointer-events:none";
const key = document.createElement("kbd");
key.style = "position:fixed;right:24px;bottom:20px;z-index:99;padding:6px 14px;font:600 20px monospace;color:#fff;background:#1f2328;border-radius:6px;visibility:hidden";
document.body.append(pointer, key);
addEventListener("mousemove", (e) => { pointer.style.left = e.clientX + "px"; pointer.style.top = e.clientY + "px"; }, true);
window.showKey = (text) => { key.textContent = text; key.style.visibility = text ? "visible" : "hidden"; };
"""

page, out, *steps = sys.argv[1:]
profile = tempfile.mkdtemp()
# The browser reads commands from file 3 and answers on file 4.
to_browser, ours = os.pipe()
from_browser, theirs = os.pipe()
fds = [to_browser, theirs]
command = f'exec "$0" "$@" 3<&{fds[0]} 4>&{fds[1]}'
browser = subprocess.Popen(
    ["bash", "-c", command, shutil.which("chromium") or "google-chrome", "--headless", "--no-sandbox", "--disable-gpu",
     "--hide-scrollbars", "--remote-debugging-pipe", f"--user-data-dir={profile}", f"--window-size={WIDTH},{HEIGHT}"],
    pass_fds=fds, stderr=subprocess.DEVNULL)
answers, count, session = os.fdopen(from_browser, "rb"), 0, None


def call(method, **params):
    global count
    count += 1
    message = {"id": count, "method": method, "params": params} | ({"sessionId": session} if session else {})
    os.write(ours, json.dumps(message).encode() + b"\0")
    while True:
        text = b""
        while (byte := answers.read(1)) != b"\0":
            if not byte:
                sys.exit("the browser has stopped")
            text += byte
        answer = json.loads(text)
        if answer.get("id") == count:
            if "error" in answer:
                sys.exit(f"{method}: {answer['error']}")
            return answer["result"]


frames = []


def shoot(seconds=FRAME):
    image = Image.open(io.BytesIO(base64.b64decode(call("Page.captureScreenshot", format="png")["data"]))).convert("RGB")
    if frames and frames[-1][0].tobytes() == image.tobytes():
        frames[-1][1] += seconds
    else:
        frames.append([image, seconds])


at = [WIDTH / 2, HEIGHT - 60]


def move(x, y, held=False):
    steps = max(4, int(abs(x - at[0]) + abs(y - at[1])) // 45)
    start = list(at)
    for i in range(1, steps + 1):
        at[:] = [a + (b - a) * i / steps for a, b in zip(start, (x, y))]
        call("Input.dispatchMouseEvent", type="mouseMoved", x=at[0], y=at[1], button="left" if held else "none", buttons=int(held))
        shoot()


def press(kind):
    call("Input.dispatchMouseEvent", type=kind, x=at[0], y=at[1], button="left", buttons=int(kind == "mousePressed"), clickCount=1)


try:
    target = call("Target.createTarget", url="about:blank")["targetId"]
    session = call("Target.attachToTarget", targetId=target, flatten=True)["sessionId"]
    call("Emulation.setDeviceMetricsOverride", width=WIDTH, height=HEIGHT, deviceScaleFactor=1, mobile=False)
    call("Page.navigate", url=page)
    time.sleep(1.5)
    call("Runtime.evaluate", expression=POINTER)
    for step in steps:
        name, _, value = step.partition("=")
        if name == "wait":
            shoot(float(value))
        elif name == "key":
            call("Runtime.evaluate", expression=f"showKey({json.dumps(value)})")
            call("Input.dispatchKeyEvent", type="keyDown", key=value, text=value)
            call("Input.dispatchKeyEvent", type="keyUp", key=value)
            shoot(0.8)
            call("Runtime.evaluate", expression="showKey('')")
        elif name == "move":
            move(*map(float, value.split(",")))
        elif name == "drag":
            x1, y1, x2, y2 = map(float, value.split(","))
            move(x1, y1)
            press("mousePressed")
            move(x2, y2, held=True)
            press("mouseReleased")
            shoot()
        elif name == "scroll":
            call("Runtime.evaluate", expression=f"scrollTo({{top: {value}, behavior: 'instant'}})")
            shoot()
        else:
            sys.exit(f"unknown step {step}")
finally:
    browser.terminate()
    browser.wait()
    shutil.rmtree(profile, ignore_errors=True)

if out.endswith(".png"):
    frames[-1][0].quantize(128, dither=Image.Dither.NONE).save(out, optimize=True)
    sys.exit()

# The same exact colors in all frames, so that nothing flickers.
images = [image for image, _ in frames]
colors = Counter()
for image in images:
    colors.update({color: n for n, color in image.getcolors(WIDTH * HEIGHT)})
palette = Image.new("P", (1, 1))
palette.putpalette([value for color, _ in colors.most_common(128) for value in color])
reduced = [image.quantize(palette=palette, dither=Image.Dither.NONE) for image in images]
durations = [int(seconds * 1000) for _, seconds in frames]
reduced[0].save(out, save_all=True, append_images=reduced[1:], duration=durations, loop=0, optimize=True)
