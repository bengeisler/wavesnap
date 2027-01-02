// What the bits of a number mean, in a box next to it while the mouse is there.

const MOST_PARTS = 16; // more of them get a second column
const MOST_ROWS = 6; // below more of them, the box would be far away
const GROUPS = 8; // of four bits in a line
const NEAR = 12; // px around a number that still belong to it, as far as to the next row of a table

/** There is one box at most. It only changes what it says and where it is, as a new one would flicker. */
const bitBox = {
  node: null, // the number it belongs to
  group: null, // what stays the same if the number is there twice
  box: null,
  key: "",
  area: null, // the box stays while the mouse is in it

  /**
   * `old` and `now`: the number as decimal text, or nothing if it isn't there. `top` and `bottom`: the box is
   * outside of them. `group`: the same for the accepted and the new number, if the box stays where it is between them.
   */
  show(node, register, old, now, { top, bottom }, group = node) {
    const [first, second] = [old ?? now, now ?? old];
    if (first === undefined || first === null) return this.hide();
    const key = `${register.name} ${first} ${second}`;
    const isThere = this.box && group === this.group;
    const { left, right } = node.getBoundingClientRect();
    Object.assign(this, { node, area: { left, right, top, bottom } });
    if (isThere && key === this.key) return;
    if (!this.box) {
      this.box = document.createElement("div");
      this.box.className = "bits";
    }
    // In the section, it has the colors of the recordings.
    const parent = node.closest("section") ?? document.body;
    if (this.box.parentNode !== parent) parent.append(this.box);
    this.box.innerHTML = explainBits(register, BigInt(first), BigInt(second));
    Object.assign(this, { group, key });
    this.place();
  },

  /** Below the number, or above it if there is no room. */
  place() {
    const { left, top, bottom } = this.area;
    const { width, height } = this.box.getBoundingClientRect();
    const isBelow = bottom + 8 + height <= innerHeight || top - 8 - height < 0;
    this.box.style.left = `${Math.max(8, Math.min(left, document.documentElement.clientWidth - width - 8))}px`;
    this.box.style.top = `${isBelow ? bottom + 8 : top - 8 - height}px`;
  },

  /** The mouse isn't at a number. Between two of them, or at the edge of one, the box stays. */
  leave({ clientX: x, clientY: y }) {
    if (!this.node) return;
    const { left, right, top, bottom } = this.area;
    const isNear = this.node.isConnected && x >= left - NEAR && x <= right + NEAR && y >= top - NEAR && y <= bottom + NEAR;
    if (!isNear) this.hide();
  },

  hide() {
    this.box?.remove();
    Object.assign(this, { node: null, group: null, box: null, key: "", area: null });
  },
};

/** The whole number with all of its bits, and below it the parts that have a name. */
function explainBits(register, old, now) {
  const { bits, parts } = register;
  const hex = (number) => `0x${number.toString(16).padStart(Math.ceil(bits / 4), "0")}`;
  const isSame = old === now;
  const rows = parts.map((part) => {
    let [place, name, before, after] = ["", part[0]];
    if (Array.isArray(part[1])) {
      const state = (number) => part[1].find(([mask, value]) => (number & BigInt(mask)) === BigInt(value))?.[2] ?? hex(number);
      [before, after] = [old, now].map((number) => escaped(state(number)));
    } else {
      const [first, last] = part.length === 3 ? part : [part[0], part[0]];
      const mask = (1n << BigInt(last - first + 1)) - 1n;
      [before, after] = [old, now].map((number) => `${(number >> BigInt(first)) & mask}`);
      [place, name] = [first === last ? first : `${first}–${last}`, part.at(-1)];
    }
    // What stands out: what differs, or if the number is the same, what is on.
    const isQuiet = isSame ? after === "0" : before === after;
    const value = before === after ? after : `<del>${before}</del> <ins>${after}</ins>`;
    return `<div class="${isQuiet ? "muted" : ""}"><span>${place}</span><span>${escaped(name)}</span><span>${value}</span></div>`;
  });
  const lines = rows.length > MOST_PARTS ? Math.ceil(rows.length / 2) : rows.length;
  const width = Math.max(...parts.map((part) => (Array.isArray(part[1]) ? 0 : part.slice(0, -1).join("–").length)));
  const list = rows.length ? `<div class="parts" style="--lines: ${lines}; --width: ${width}ch">${rows.join("")}</div>` : "";
  return allBits(register, old, now, hex) + list;
}

/** The highest bit is on the left. Four bits are one hexadecimal digit, and above them is the number of the first one. */
function allBits({ name, bits, radix, isSigned }, old, now, hex) {
  const count = Math.max(bits, (old | now).toString(2).length);
  const size = Math.ceil(count / 4);
  const sign = (number) => (isSigned && number >> BigInt(bits - 1) ? number - (1n << BigInt(bits)) : number);
  const label = (number) => (radix === "dec" ? `${sign(number)}` : hex(number));
  const [before, after] = [old, now].map((number) => number.toString(2).padStart(count, "0").padStart(size * 4));
  const out = [];
  // From the right, so that the same bits of several lines are below each other.
  for (let end = ((size - 1) % GROUPS) + 1, start = 0; start < size; start = end, end += GROUPS) {
    const row = (of) => `${"<td></td>".repeat(Math.min(GROUPS, size) - (end - start))}${Array.from({ length: end - start }, (_, i) => `<td>${of((start + i) * 4)}</td>`).join("")}`;
    const digits = (text, other, tag) =>
      row((at) => [...text.slice(at, at + 4)].map((bit, i) => (bit === other[at + i] ? bit : `<${tag}>${bit}</${tag}>`)).join(""));
    const head = (text, color) => `<td class="${color}">${start ? "" : text}</td>`;
    out.push(`<tr class="places">${head(escaped(name), "")}${row((at) => Math.min(count, size * 4 - at) - 1)}</tr>`);
    if (old !== now) out.push(`<tr>${head(label(old), "old")}${digits(before, after, "del")}</tr>`);
    out.push(`<tr>${head(label(now), old === now ? "" : "new")}${digits(after, before, "ins")}</tr>`);
  }
  return `<table>${out.join("")}</table>`;
}

/** From where to where the box doesn't cover anything: in a table, all changed rows around a number, if there are only a few. */
function areaOf(node) {
  const isChanged = (row) => row?.matches(".gone, .fresh");
  const row = node.closest("tr");
  let [first, last, count] = [row, row, 1];
  if (isChanged(row)) {
    for (; isChanged(first.previousElementSibling); count++) first = first.previousElementSibling;
    for (; isChanged(last.nextElementSibling); count++) last = last.nextElementSibling;
  }
  const [top, bottom] = count > 1 && count <= MOST_ROWS ? [first, last] : [node, node];
  return { top: top.getBoundingClientRect().top, bottom: bottom.getBoundingClientRect().bottom };
}

/** Shows the bits of the numbers in a diagram or a table. */
function listenForBits(holder, registers) {
  if (!Object.keys(registers ?? {}).length) return;
  holder.addEventListener("pointermove", (event) => {
    const node = event.target.closest("[data-bits]");
    // Split and the slider hide numbers, but they are still there.
    const isVisible = node && [node, ...node.children].some((part) => part.checkVisibility({ opacityProperty: true }) && (part !== node || !node.children.length));
    if (!isVisible) return bitBox.leave(event);
    const [register, old, now] = node.dataset.bits.split(" ");
    bitBox.show(node, registers[register], old, now, areaOf(node));
  });
  holder.addEventListener("pointerleave", () => bitBox.hide());
}

// The number would move away from it.
for (const name of ["scroll", "keydown", "wheel", "resize", "pointerdown"]) addEventListener(name, () => bitBox.hide(), { passive: true, capture: true });
