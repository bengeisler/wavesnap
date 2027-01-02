// What the bits of a number mean, in a box next to it while the mouse is there.

const MOST_BITS = 16; // more of them get a second column

/** There is one box at most. */
const bitBox = {
  node: null, // the number it belongs to
  box: null,
  key: "",

  /** `names`: `[bit, name]` in order. `old` and `now`: the number as decimal text, or nothing if it isn't there. */
  show(node, names, old, now) {
    const key = `${old} ${now}`;
    if (node === this.node && key === this.key) return;
    this.hide();
    const [first, second] = [old ?? now, now ?? old];
    if (first === undefined || first === null) return;
    const rows = bitRows(names, BigInt(first), BigInt(second));
    this.box = document.createElement("div");
    this.box.className = "bits";
    this.box.innerHTML = rows.join("");
    const lines = rows.length > MOST_BITS ? Math.ceil(rows.length / 2) : rows.length;
    this.box.style.setProperty("--lines", lines);
    // In the section, it has the colors of the recordings.
    (node.closest("section") ?? document.body).append(this.box);
    Object.assign(this, { node, key });
    this.place(node.getBoundingClientRect());
  },

  /** Below the number, or above it if there is no room. */
  place(number) {
    const { width, height } = this.box.getBoundingClientRect();
    const isBelow = number.bottom + 8 + height <= innerHeight || number.top - 8 - height < 0;
    this.box.style.left = `${Math.max(8, Math.min(number.left, document.documentElement.clientWidth - width - 8))}px`;
    this.box.style.top = `${isBelow ? number.bottom + 8 : number.top - 8 - height}px`;
  },

  hide() {
    this.box?.remove();
    Object.assign(this, { node: null, box: null, key: "" });
  },
};

/** All bits with a name, and others only if they are 1 in one of the numbers. */
function bitRows(names, old, now) {
  const known = new Map(names);
  const rows = [];
  const isOne = (number, bit) => Number((number >> BigInt(bit)) & 1n);
  const highest = Math.max((old | now).toString(2).length - 1, ...known.keys());
  for (let bit = 0; bit <= highest; bit++) {
    const [before, after] = [isOne(old, bit), isOne(now, bit)];
    if (!known.has(bit) && !before && !after) continue;
    const name = known.has(bit) ? escaped(known.get(bit)) : "<i>no name</i>";
    const differs = before !== after;
    // What stands out: the bits that differ, or if the number is the same, those that are 1.
    const isStrong = old === now ? after : differs;
    const value = differs ? `<del>${before}</del> <ins>${after}</ins>` : after;
    rows.push(`<div class="${isStrong ? "" : "muted"}"><span>${bit}</span><span>${name}</span><span>${value}</span></div>`);
  }
  return rows;
}

/** Shows the bits of the numbers in a diagram or a table. */
function listenForBits(holder, registers) {
  if (!registers?.length) return;
  holder.addEventListener("pointermove", ({ target }) => {
    const node = target.closest("[data-bits]");
    // Split and the slider hide numbers, but they are still there.
    const isVisible = node && [node, ...node.children].some((part) => part.checkVisibility({ opacityProperty: true }) && (part !== node || !node.children.length));
    if (!isVisible) return bitBox.hide();
    const [register, old, now] = node.dataset.bits.split(" ");
    bitBox.show(node, registers[register], old, now);
  });
  holder.addEventListener("pointerleave", () => bitBox.hide());
}

// The number would move away from it.
for (const name of ["scroll", "keydown", "wheel", "resize", "pointerdown"]) addEventListener(name, () => bitBox.hide(), { passive: true, capture: true });
