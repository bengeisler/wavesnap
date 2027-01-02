// What the bits of a number mean, in a box next to it while the mouse is there.

const MOST_BITS = 16; // more of them get a second column

/** There is one box at most. */
const bitBox = {
  node: null, // the number it belongs to
  box: null,
  key: "",

  /** `parts`: what its bits mean, see `bitRows`. `old` and `now`: the number as decimal text, or nothing if it isn't there. */
  show(node, parts, old, now) {
    const key = `${old} ${now}`;
    if (node === this.node && key === this.key) return;
    this.hide();
    const [first, second] = [old ?? now, now ?? old];
    if (first === undefined || first === null) return;
    const [rows, width] = bitRows(parts, BigInt(first), BigInt(second));
    this.box = document.createElement("div");
    this.box.className = "bits";
    this.box.innerHTML = rows.join("");
    const lines = rows.length > MOST_BITS ? Math.ceil(rows.length / 2) : rows.length;
    this.box.style.setProperty("--lines", lines);
    this.box.style.setProperty("--width", `${width}ch`);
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

/**
 * The parts of a register: its states `[name, [[mask, value, state]], digits]`, then `[bit, name]` and `[first, last, name]`. Bits
 * that are in none of them only if they are 1 or differ. Also how wide the column with the bits is.
 */
function bitRows(parts, old, now) {
  const rows = [];
  let width = 0;
  const add = (bits, name, before, after, isOn) => {
    width = Math.max(width, `${bits}`.length);
    const differs = before !== after;
    // What stands out: what differs, or if the number is the same, what is on.
    const isStrong = old === now ? isOn : differs;
    const value = differs ? `<del>${before}</del> <ins>${after}</ins>` : after;
    rows.push(`<div class="${isStrong ? "" : "muted"}"><span>${bits}</span><span>${name}</span><span>${value}</span></div>`);
  };
  // What a state tells in both numbers needs no name.
  let told = 0n;
  for (const [name, states, digits] of parts.filter((part) => Array.isArray(part[1]))) {
    const [before, after] = [old, now].map((number) => states.find(([mask, value]) => (number & BigInt(mask)) === BigInt(value)));
    const text = (state, number) => escaped(state?.[2] ?? `0x${number.toString(16).padStart(digits, "0")}`);
    add("", escaped(name), text(before, old), text(after, now), true);
    if (before && after) told |= BigInt(before[0]) & BigInt(after[0]);
  }
  const others = parts.filter((part) => !Array.isArray(part[1]));
  const fields = others.map((part) => (part.length === 3 ? part : [part[0], ...part]));
  const valueOf = (number, first, last) => (number >> BigInt(first)) & ((1n << BigInt(last - first + 1)) - 1n);
  const isNamed = (bit) => fields.some(([first, last]) => first <= bit && bit <= last);
  for (let bit = 0; bit < (old | now).toString(2).length; bit++) {
    if (valueOf(old | now, bit, bit) && !valueOf(told, bit, bit) && !isNamed(bit)) fields.push([bit, bit, null]);
  }
  for (const [first, last, name] of fields.sort((a, b) => a[0] - b[0] || a[1] - b[1])) {
    const [before, after] = [old, now].map((number) => valueOf(number, first, last));
    const bits = first === last ? first : `${first}–${last}`;
    add(bits, name === null ? "<i>no name</i>" : escaped(name), before, after, after > 0n);
  }
  return [rows, width];
}

/** Shows the bits of the numbers in a diagram or a table. */
function listenForBits(holder, registers) {
  if (!Object.keys(registers ?? {}).length) return;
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
