"""Records a terminal session as an asciicast for `agg`: python3 terminal.py DIR OUT.cast SUBTITLES.json STEPS…

A step is a key, such as `n`, `Enter` or `+ +`, or `type=TEXT`, or `wait`. After ` :: ` it can have a subtitle.
"""

import fcntl, json, os, pty, select, struct, sys, termios, time

from subtitles import before

COLUMNS, ROWS = 120, 28
KEYS = {"Enter": "\r", "Tab": "\t", "Esc": "\x1b", "→": "\x1b[C", "←": "\x1b[D"}

folder, out, subtitles_out, *steps = sys.argv[1:]
pid, terminal = pty.fork()
if pid == 0:
    os.chdir(folder)
    os.environ.update(PS1="$ ", TERM="xterm-256color", CARGO_TERM_PROGRESS_WHEN="never")
    os.environ.pop("BASH_ENV", None)
    os.execvp("bash", ["bash", "--norc", "--noprofile"])
fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLUMNS, 0, 0))

events, subtitles, start = [], [], time.monotonic()


def read(seconds):
    """Notes what the terminal shows in this time."""
    end = time.monotonic() + seconds
    while (left := end - time.monotonic()) > 0:
        if select.select([terminal], [], [], left)[0]:
            try:
                data = os.read(terminal, 65536)
            except OSError:
                return
            events.append([round(time.monotonic() - start, 3), "o", data])


read(0.3)
for step in steps:
    step, _, text = step.partition(" :: ")
    name, _, value = step.partition("=")
    is_typed = name == "type" and value
    keys = "" if is_typed or step == "wait" else step
    lead, hold = before(text, keys) if text else (0, 0.5)
    if text:
        # The first one is there from the beginning.
        subtitles.append([round(time.monotonic() - start, 3) if subtitles else 0, keys, text])
    read(lead)
    if is_typed:
        for letter in value:
            os.write(terminal, letter.encode())
            read(0.05)
    else:
        for key in keys.split():
            os.write(terminal, KEYS.get(key, key).encode())
            read(0.5)
    read(hold)

# Characters can be split between two reads.
rest = b""
with open(out, "w") as file:
    file.write(json.dumps({"version": 2, "width": COLUMNS, "height": ROWS}) + "\n")
    for at, kind, data in events:
        data = rest + data
        for cut in range(4):
            try:
                text = data[: len(data) - cut].decode()
                break
            except UnicodeDecodeError:
                continue
        else:
            text, cut = data.decode(errors="replace"), 0
        rest = data[len(data) - cut :] if cut else b""
        file.write(json.dumps([at, kind, text]) + "\n")
with open(subtitles_out, "w") as file:
    json.dump(subtitles, file)
