"""Records a terminal session as an asciicast, for `agg`: python3 terminal.py DIR OUT.cast KEYS…

Each of the KEYS is typed after a pause. `wait=2` is a longer pause, `slow=text` is typed letter by letter.
"""

import fcntl, json, os, pty, select, struct, sys, termios, time

COLUMNS, ROWS = 120, 28
ENTER = {"Enter": "\r", "Tab": "\t", "Esc": "\x1b", "Right": "\x1b[C", "Left": "\x1b[D"}

folder, out, *keys = sys.argv[1:]
pid, terminal = pty.fork()
if pid == 0:
    os.chdir(folder)
    os.environ.update(PS1="$ ", TERM="xterm-256color", CARGO_TERM_PROGRESS_WHEN="never", BASH_SILENCE_DEPRECATION_WARNING="1")
    os.environ.pop("BASH_ENV", None)
    os.execvp("bash", ["bash", "--norc", "--noprofile"])
fcntl.ioctl(terminal, termios.TIOCSWINSZ, struct.pack("HHHH", ROWS, COLUMNS, 0, 0))

events, start = [], time.monotonic()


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


read(0.5)
for key in keys:
    name, _, value = key.partition("=")
    if name == "wait" and value:
        read(float(value))
    elif name == "slow" and value:
        for letter in value:
            os.write(terminal, letter.encode())
            read(0.05)
    else:
        os.write(terminal, ENTER.get(key, key).encode())
        read(0.9)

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
