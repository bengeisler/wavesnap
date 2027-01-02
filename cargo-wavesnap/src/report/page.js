// The page around the plots: the list, the head, diagrams and tables, and the keys.
"use strict";

const VIEWS = ["Overlay", "Stacked", "Split", "Data"];
const STATUS = { "≠": "two recordings that don't agree", M: "changed", A: "new", D: "no longer checked", R: "renamed" };

const $ = (selector, within = document) => within.querySelector(selector);

/** The data is JSON and not part of the program, as a browser reads it much faster then. */
const dataOf = (name) => JSON.parse($(`#${name}`).textContent);

function element(tag, name = "", ...children) {
  const out = document.createElement(tag);
  if (name) out.className = name;
  out.append(...children);
  return out;
}

/** What survives closing the page, for this report only. */
const memory = {
  key: `wavesnap ${dataOf("names").join("..")}`,
  get(name, otherwise) {
    try {
      return JSON.parse(localStorage.getItem(`${this.key} ${name}`)) ?? otherwise;
    } catch {
      return otherwise;
    }
  },
  set(name, value) {
    try {
      localStorage.setItem(`${this.key} ${name}`, JSON.stringify(value));
    } catch {
      // A page from a file may not store anything.
    }
  },
};

let view = VIEWS.includes(memory.get("view")) ? memory.get("view") : VIEWS[0];
let viewBefore = VIEWS[0];
let mix = 50; // Overlay: 0 shows only the accepted, 50 both, 100 only the new
const viewed = new Set(memory.get("viewed", []));

// --- one picture

/** One of the pictures of a snapshot, with everything that is below it. */
class Picture {
  /** `zoomed`: the button that shows all again. */
  constructor({ data = null, image = null }, { isNew, remarks }, zoomed) {
    Object.assign(this, { data, image, isNew, remarks, zoomed });
    this.plots = [];
    this.paths = [];
    this.rows = [];
    this.others = []; // plots of what isn't in the picture
    this.body = element("div", "body");
    zoomed.addEventListener("click", () => [this.plots[0], ...this.paths].forEach((plot) => plot?.showAll()));
  }

  draw() {
    if (!this.body.clientWidth) return;
    if (this.data?.kind === "curves") this.drawCurves();
    else if (!this.body.firstChild) this.fillStill();
    for (const rows of this.rows) rows.fit();
    for (const plot of this.others) plot.draw(this.body.clientWidth);
  }

  /** All plots, also those of what isn't in the picture. */
  get allPlots() {
    return [...this.paths, ...this.plots, ...this.others];
  }

  drawCurves() {
    if (!this.recording) {
      const { parts, ...data } = this.data;
      this.recording = new Recording({ ...data, parts_of_diagram: parts }, this.isNew);
      this.columns = Plot.columns(this.recording);
    }
    const width = this.body.clientWidth;
    if (width !== this.width) {
      this.width = width;
      this.fillCurves(width);
    }
    for (const plot of this.plots) plot.draw(width);
  }

  /** Whether there is a button to show all again. */
  showZoomed() {
    this.zoomed.hidden = ![this.plots[0], ...this.paths].some((plot) => plot?.isZoomed);
  }

  /** The whole recording, and below it what one couldn't see. */
  fillCurves(width) {
    const { recording } = this;
    const zoomedBefore = this.plots.map((plot) => [plot.from, plot.to, plot.isZoomed]);
    this.plots = [];
    this.body.replaceChildren();
    // They keep their size, and stay zoomed.
    this.pathPictures ??= (recording.paths ?? []).map((data) => {
      const path = new Path(data, recording, () => this.showZoomed());
      this.paths.push(path);
      return this.makeBoth(() => path.makePicture());
    });
    if (this.paths.length) {
      const paths = element("div", "paths");
      paths.append(...this.pathPictures);
      this.body.append(paths);
    }
    if (this.paths.length && !recording.tracks.length && !recording.log.length) {
      this.addPictureNotes();
      return;
    }
    const [all, ...closeUps] = recording.parts(Math.max(300, width - this.columns.plot - GAP));
    const add = (part, button, onZoom = () => {}) => {
      const show = (plot) => {
        button.hidden = !plot.isZoomed;
        onZoom(plot);
      };
      const plot = new Plot(recording, part, this.columns, () => view, show);
      const [from, to, isZoomed] = zoomedBefore[this.plots.length] ?? [];
      if (isZoomed && from >= part[0] && to <= part[1]) [plot.from, plot.to] = [from, to];
      this.plots.push(plot);
      this.body.append(plot.svg);
    };
    add(all, this.zoomed, () => this.showZoomed());
    for (const part of closeUps.slice(0, MOST_CLOSE_UPS)) {
      const label = element("span");
      const showAll = button("Show all", "0", () => plot.showAll());
      this.body.append(element("div", "close-up", label, showAll));
      add(part, showAll, (plot) => {
        label.textContent = `close-up ${recording.stretch(plot.from, plot.to)} ${recording.unit}`;
      });
      const plot = this.plots[this.plots.length - 1];
    }
    const more = closeUps.length - MOST_CLOSE_UPS;
    if (more > 0) this.body.append(element("p", "note", `${more} more places are too narrow to see. Data has all of them.`));
    for (const { title, content } of recording.parts_of_diagram ?? []) {
      this.body.append(element("div", "close-up", element("span", "", `close-up ${title}`)));
      this.body.append(this.makeStills(content));
    }
    this.addPictureNotes();
  }

  fillStill() {
    if (this.data) this.body.append(this.makeStills(this.data.content));
    else if (this.image) this.body.append(element("div", "still del", makeImage(this.image)));
    this.addPictureNotes();
  }

  /** What differs, but isn't in the picture: a line that names it, and if one asks for it, curves and a diagram. */
  addElsewhere() {
    const { elsewhere } = this.data ?? {};
    if (!elsewhere) return;
    this.elsewhere ??= this.makeElsewhere(elsewhere);
    this.body.append(this.elsewhere);
  }

  makeElsewhere({ text, pictures }) {
    const line = element("div", "elsewhere", element("span", "", `⋯ ${text}`));
    const all = element("div", "", line);
    const showAll = button("Show all", "0", () => this.others.forEach((plot) => plot.showAll()));
    const onZoom = () => (showAll.hidden = !this.others.some((plot) => plot.isZoomed));
    const show = button("show", "show pictures of them", () => {
      show.replaceWith(showAll);
      showAll.hidden = true;
      for (const picture of pictures) {
        if (picture.kind !== "curves") {
          all.append(this.makeStills(picture.content));
          continue;
        }
        const { parts, ...data } = picture;
        // The log has its own place.
        const recording = new Recording({ ...data, log: [], parts_of_diagram: parts }, false);
        const plot = new Plot(recording, [0, recording.full], Plot.columns(recording), () => view, onZoom);
        this.others.push(plot);
        all.append(plot.svg, ...(parts ?? []).map(({ content }) => this.makeStills(content)));
      }
      this.draw();
    });
    line.append(show);
    return all;
  }

  addPictureNotes() {
    this.addElsewhere();
    // Long texts have numbers on the axis.
    const texts = (this.data?.tracks ?? []).flatMap((track) => track.axes.flatMap((axis) => axis.notes));
    for (const note of [...this.remarks, ...texts, ...(this.data?.notes ?? [])]) {
      this.body.append(element("p", "note", note));
    }
  }

  /** A diagram or a table, twice for Split: once without what is new, and once without what is gone. */
  makeStills(content) {
    const rows = new Rows(content);
    this.rows.push(rows);
    return this.makeBoth(() => rows.makePicture());
  }

  makeBoth(makePicture) {
    const sides = ["old", "new"].map((side) => element("div", `still ${side}`, makePicture()));
    const [old, now] = sides;
    old.addEventListener("scroll", () => (now.scrollLeft = old.scrollLeft));
    now.addEventListener("scroll", () => (old.scrollLeft = now.scrollLeft));
    return element("div", "stills", ...sides);
  }
}

// --- one snapshot

class Snapshot {
  constructor(entry, index) {
    Object.assign(this, entry);
    this.index = index;
    this.section = element("section");
    this.section.id = this.id;
    const [first] = this.pictures;
    this.names = first?.data.names ?? null;
    this.title = first?.data.title;
    this.legend = allTerms(this.pictures.map((picture) => picture.data.legend));
    if (this.names) this.section.classList.add("named");
    this.link = this.makeLink();
    this.wavePart = element("div", "wave");
    this.section.append(this.makeHead(), ...this.makeNotes(), ...this.makePictures(), this.wavePart);
  }

  makeLink() {
    const link = element("a", "", element("span", "", this.name));
    link.href = `#${this.id}`;
    if (this.tolerance.length) {
      const mark = element("i", "tolerance", "±");
      mark.title = "tolerance changed";
      link.append(mark);
    }
    const letter = element("i", this.status === "≠" ? "differs" : this.status, this.status);
    letter.title = STATUS[this.status];
    link.append(letter);
    return link;
  }

  makeHead() {
    this.box = element("input");
    this.box.type = "checkbox";
    this.box.addEventListener("change", () => {
      this.toggleViewed(this.section.getBoundingClientRect().top);
      this.box.blur();
    });
    const label = element("label", "", this.box, "Viewed");
    label.title = "v";
    const name = this.was ? `${this.was} → ${this.name}` : this.name;
    this.zoomed = makeShowAll();
    const head = element("h2", "", label, element("span", "", this.group + (this.line ? `:${this.line}` : "")), element("b", "", name));
    if (this.title) head.append(element("span", "title", this.title));
    const right = element("div", "right", this.zoomed);
    for (const command of this.commands) right.append(copyButton(command));
    head.append(right);
    return head;
  }

  makeNotes() {
    const out = [];
    if (this.error) out.push(element("pre", "error", this.error));
    for (const text of this.less) out.push(element("div", "line del", element("b", "", "!"), text));
    for (const [sign, text] of this.tolerance) out.push(diffLine(sign, text));
    const legend = this.legend.filter((part) => part.length).map(makeTerms);
    if (legend.length) out.push(element("div", "terms", ...legend));
    return out;
  }

  // --- the pictures

  /** They replace their data. The first one has no name, and its button is in the head. */
  makePictures() {
    if (this.status === "R") return [element("div", "body", element("p", "note", "Renamed without changes."))];
    const all = this.images.length ? this.images.map((image) => ({ image })) : this.pictures;
    const isNew = this.status === "A";
    const out = [];
    this.pictures = (all.length ? all : [{}]).map((picture, i) => {
      const zoomed = i ? makeShowAll() : this.zoomed;
      if (picture.name) out.push(element("div", "close-up name", element("span", "", picture.name), zoomed));
      const made = new Picture(picture, { isNew, remarks: i ? [] : this.remarks }, zoomed);
      out.push(made.body);
      return made;
    });
    return out;
  }

  draw() {
    for (const picture of this.pictures) picture.draw();
    // They have the same recording, so the cursor is in all of them.
    const all = this.pictures.filter((picture) => picture.recording);
    const plots = all.flatMap((picture) => [...picture.plots, ...picture.paths]);
    for (const { recording } of all) recording.pictures = plots;
  }

  /** All plots, also those of what isn't in the pictures. */
  get allPlots() {
    return this.pictures.flatMap((picture) => picture.allPlots);
  }

  // --- what is shown

  show() {
    const { classList } = this.section;
    classList.toggle("viewed", this.isViewed);
    classList.toggle("as-data", view === "Data" && this.wave.length > 0);
    classList.toggle("can-differ", this.status === "M" || Boolean(this.names));
    this.link.classList.toggle("viewed", this.isViewed);
    this.box.checked = this.isViewed;
    if (view === "Data" && !this.wavePart.firstChild) this.fillData();
    this.draw();
  }

  /** The lines of the file. Very many take a while, so they have to be asked for. */
  fillData(most = 3000) {
    const lines = this.wave.split("\n");
    this.wavePart.replaceChildren(...lines.slice(0, most).map(waveLine));
    const more = lines.length - most;
    if (more <= 0) return;
    const showRest = button(`Show ${more} more lines`, "", () => this.fillData(Infinity));
    this.wavePart.append(element("div", "close-up", showRest));
  }

  get isViewed() {
    return viewed.has(this.id);
  }

  /** `top`: where the next one goes, so that the mouse can stay where it is. */
  toggleViewed(top) {
    if (this.isViewed) viewed.delete(this.id);
    else viewed.add(this.id);
    memory.set("viewed", [...viewed]);
    this.show();
    showCount();
    const next = this.isViewed ? snapshots.find((s) => s.index > this.index && !s.isViewed) : this;
    if (next) scrollBy(0, next.section.getBoundingClientRect().top - top);
    markCurrent();
  }
}

/** The explanations of all pictures, each once. A picture has a list of abbreviations and one of other terms. */
function allTerms(legends) {
  const lists = legends[0]?.map((_, i) => legends.flatMap((legend) => legend[i])) ?? [];
  return lists.map((terms) => [...new Map(terms.map((term) => [JSON.stringify(term), term])).values()]);
}

function makeShowAll() {
  const out = button("Show all", "0", () => {});
  out.hidden = true;
  return out;
}

function button(text, title, onClick) {
  const out = element("button", "", text);
  out.title = title;
  out.addEventListener("click", () => {
    out.blur();
    onClick();
  });
  return out;
}

function copyButton({ name, command }) {
  const out = button(name, `copy: ${command}`, async () => {
    await navigator.clipboard.writeText(command);
    out.textContent = "copied";
    setTimeout(() => (out.textContent = name), 1500);
  });
  out.classList.add("copy");
  return out;
}

const AREA = { "+": "add", "-": "del" };
const diffLine = (sign, text) => element("div", `line ${AREA[sign] ?? ""}`, element("b", "", sign), text);

function waveLine(text) {
  return text.startsWith("@@") ? element("div", "line place", text) : diffLine(text[0], text.slice(1));
}

function makeTerms(terms) {
  const list = element("dl");
  const longest = (i) => `${Math.max(...terms.map((term) => [...term[i]].length))}ch`;
  list.style.setProperty("--term", longest(0));
  list.style.setProperty("--meaning", longest(1));
  for (const [term, meaning] of terms) {
    list.append(element("div", "", element("dt", "", term), element("dd", "", meaning)));
  }
  return list;
}

// --- diagrams and tables

function makeImage(content) {
  const holder = element("div");
  holder.innerHTML = content;
  return holder;
}

const STEP = 10; // how many rows one click shows
const LEAST_FOLDED = 3; // fewer rows are always shown

/** The rows of a diagram or a table. Long stretches without a change are left out at first, and one can open them in steps. */
class Rows {
  constructor(content) {
    Object.assign(this, content);
    this.folds = content.folds.map(([from, to, what]) => ({ from, to, what }));
    this.holders = [];
  }

  makePicture() {
    const holder = element("div");
    this.holders.push(holder);
    const open = (event) => {
      const step = event.target.closest(".step");
      if (step) this.open(this.folds[step.dataset.fold], step.dataset.way, holder, event.type === "keydown");
      return step;
    };
    holder.addEventListener("click", open);
    listenForBits(holder, this.registers);
    holder.addEventListener("keydown", (event) => {
      if (![" ", "Enter"].includes(event.key) || !open(event)) return;
      event.preventDefault();
      event.stopPropagation();
    });
    this.fill(holder);
    return holder;
  }

  /** Shows more rows, `up` before those below the gap, `down` after those above it. The gap stays under the mouse. */
  open(fold, way, holder, hasKeys) {
    const at = () => $(`[data-fold="${this.folds.indexOf(fold)}"]`, holder)?.getBoundingClientRect().top;
    const before = at();
    if (way === "up") fold.to -= STEP;
    if (way === "down") fold.from += STEP;
    if (way === "all") this.folds = this.folds.filter((other) => other !== fold);
    for (const each of this.holders) this.fill(each);
    this.fit();
    if (way !== "all") scrollBy(0, at() - before);
    if (hasKeys) $(`[data-fold="${this.folds.indexOf(fold)}"]`, holder)?.focus({ preventScroll: true });
  }

  /** Only what is too wide scrolls on its own, as nothing can stay at the top of the window then. */
  fit() {
    for (const { parentElement: still } of this.holders) still?.classList.toggle("wide", still.scrollWidth > still.clientWidth);
  }

  /** What one can do with a gap: `[way, text, explanation]`. */
  waysOf({ from, to }) {
    if (to - from < STEP + LEAST_FOLDED) return [["all", "show all", "show these rows"]];
    const up = ["up", `↑ ${STEP}`, `show the last ${STEP} of them`];
    const down = ["down", `↓ ${STEP}`, `show the first ${STEP} of them`];
    return [...(to < this.rows.length ? [up] : []), ...(from > 0 ? [down] : [])];
  }

  /** Calls `row` for each row that is shown, and `gap` for what is left out. */
  walk(row, gap) {
    let next = 0;
    for (const [i, fold] of [...this.folds, { from: this.rows.length, to: this.rows.length }].entries()) {
      for (; next < fold.from; next++) row(this.rows[next], next);
      if (fold.to > fold.from) gap(fold, i, `⋯ ${fold.to - fold.from} ${fold.what}`);
      next = fold.to;
    }
  }

  fill(holder) {
    if (this.headings) this.fillTable(holder);
    else this.fillDiagram(holder);
  }

  fillTable(holder) {
    const out = [this.headings];
    const places = new Map(); // where each row is, if it is shown
    let isAfterGap = false; // then nobody knows what is above it
    const gap = (fold, i, text) => {
      const buttons = this.waysOf(fold).map(
        ([way, label, title]) => `<button class="step" data-fold="${i}" data-way="${way}" title="${title}">${label}</button>`,
      );
      out.push(`<tr class="fold"><td colspan="${this.columns}">${text}${buttons.join("")}</td></tr>`);
      isAfterGap = true;
    };
    const row = (text, i) => {
      places.set(i, out.length);
      out.push(isAfterGap ? text.replace("<tr", "<tr data-full") : text);
      isAfterGap = false;
    };
    this.walk(row, gap);
    this.addBeside(out, places);
    holder.innerHTML = `<table>${out.join("")}</table>`;
    pairValues(holder);
    joinRepeated(holder);
  }

  /** Brackets and markers next to the table. A bracket is a cell that is as tall as all of its rows. */
  addBeside(out, places) {
    if (this.levels === 0) return;
    const cells = out.map(() => Array(this.levels).fill('<td class="beside"></td>'));
    for (const [first, last, level, html] of this.beside) {
      const [from, to] = [first, last].map((row) => places.get(row));
      // Both of its ends have to be there.
      if (from === undefined || to === undefined) continue;
      for (let i = from; i <= to; i++) cells[i][level] = "";
      cells[from][level] = html.replace("<td", `<td rowspan="${to - from + 1}"`);
    }
    for (let i = 1; i < out.length; i++) out[i] = out[i].trimEnd().replace(/<\/tr>$/, `${cells[i].join("")}</tr>`);
  }

  /** The arrow of a message that arrives in another row, or never. */
  flight({ from, to, x: [left, right], class: name }, bases, places, taken) {
    if (bases[from] === undefined && (to === null || bases[to] === undefined)) return "";
    const [start, end] = [from, to].map((row) => bases[row] ?? places[row]);
    const names = [`arrow ${name}`, `head ${name}`];
    const isLost = to === null;
    if (left !== right) {
      if (isLost) return lostAt(names, [left, start], [left + 0.55 * (right - left), start + 16], taken);
      return arrowTo(names, [left, start], [right, end], taken);
    }
    const x = left + 21.6;
    const hook = `<path class="${names[0]}" d="M${left} ${start}H${x}"/>`;
    if (isLost) return hook + lostAt(names, [x, start], [x, start + 16]);
    return `${hook}<path class="${names[0]}" d="${lineAround([x, start], [x, end], taken)}"/>${arrowTo(names, [x, end], [left, end])}`;
  }

  /** The same as the image, but with rows that can move. */
  fillDiagram(holder) {
    const out = [];
    const bases = [];
    const places = [];
    let y = this.top;
    const taken = []; // the texts that arrows from one row to another go around
    const row = ([height, base, svg, texts], i) => {
      taken.push(...texts.map(([left, right, top, bottom]) => [left, right, y + top, y + bottom]));
      out.push(`<g transform="translate(0 ${y})">${svg}</g>`);
      bases[i] = y + base;
      y += height;
    };
    const gap = (fold, i, text) => {
      const top = y + 12;
      // An arrow can start or end there.
      for (let hidden = fold.from; hidden < fold.to; hidden++) places[hidden] = top + 12;
      for (const x of this.lanes) out.push(`<path class="lane" d="M${x} ${y}V${top}"/>`);
      out.push(`<rect class="fold" x="4" y="${top}" width="${this.width - 8}" height="24"/>`);
      out.push(`<text class="muted" x="12" y="${top + 16}">${text}</text>`);
      let x = 12 + (text.length + 3) * 7.2;
      for (const [way, label, title] of this.waysOf(fold)) {
        const width = label.length * 7.2 + 12;
        out.push(`<g class="step" role="button" tabindex="0" data-fold="${i}" data-way="${way}"><title>${title}</title>`);
        out.push(`<rect x="${x}" y="${top + 3}" width="${width}" height="18" rx="4"/>`);
        out.push(`<text x="${x + 6}" y="${top + 16}">${label}</text></g>`);
        x += width + 6;
      }
      y = top + 24;
    };
    this.walk(row, gap);
    for (const flight of this.flights) out.push(this.flight(flight, bases, places, taken));
    for (const ruler of this.rulers) {
      // At a row, or if an event isn't a message, between two of them.
      const [from, to] = ruler.ends.map(([row, side]) => {
        const base = bases[row];
        if (base === undefined || side === 0) return base;
        if (side < 0) return base - 18;
        return bases[row + 1] === undefined ? base + 9 : (base + bases[row + 1]) / 2;
      });
      // Both of its ends have to be there.
      if (from === undefined || to === undefined) continue;
      if (ruler.isPoint) {
        out.push(`<g transform="translate(0 ${from})">${ruler.label}</g>`);
        continue;
      }
      const { x } = ruler;
      for (const [start, isStart] of ruler.reached) out.push(`<path class="reach ${ruler.class}" d="M${start} ${isStart ? from : to}H${x - 8}"/>`);
      const last = ruler.whole ? `H${x - 6}` : `M${x - 4} ${to - 7}L${x} ${to}L${x + 4} ${to - 7}`;
      out.push(`<path class="ruler ${ruler.class}" d="M${x - 6} ${from}H${x}V${to}${last}"/>`);
      out.push(`<g transform="translate(0 ${(from + to) / 2 + 4})">${ruler.label}</g>`);
    }
    holder.innerHTML = this.shell;
    const svg = $("svg", holder);
    svg.insertAdjacentHTML("beforeend", out.join(""));
    svg.setAttribute("height", y + 4);
    svg.setAttribute("viewBox", `-0.5 -0.5 ${this.width} ${y + 4}`);
    alignPairs(svg);
  }
}

/** The old and the new value of a cell, which share a place if only one is shown. */
function pairValues(table) {
  for (const old of table.querySelectorAll("tr:not(.gone):not(.fresh) del")) {
    const now = old.nextElementSibling;
    if (now?.tagName !== "INS") continue;
    if (old.nextSibling !== now) old.nextSibling.remove();
    const pair = element("span", "pair");
    old.before(pair);
    pair.append(old, now);
  }
}

/** Cells that only repeat the value above become one tall cell, so that its value can stay in the window. */
function joinRepeated(table) {
  let above = [];
  for (const row of table.querySelectorAll("tr")) {
    if (row.classList.contains("fold")) above = [];
    const isFull = row.dataset.full !== undefined;
    for (const [i, cell] of [...row.cells].entries()) {
      const first = above[i];
      // Next to a value that changes within a row, there are also empty ones.
      const isSame = !isFull && cell.matches(".repeated") && cell.textContent && first?.textContent === cell.textContent;
      if (!isSame) {
        above[i] = cell;
        continue;
      }
      if (first.rowSpan === 1) {
        const value = element("div", "stays");
        value.append(...first.childNodes);
        first.append(value);
      }
      first.rowSpan++;
      cell.remove();
    }
  }
}

/** The same for an image: how far a new value is from the old one next to it. */
function alignPairs(svg) {
  const number = (node, name) => Number(node.getAttribute(name));
  for (const old of svg.querySelectorAll("text.struck")) {
    let now = old.nextElementSibling;
    while (now && !now.matches("text.fresh")) now = now.nextElementSibling;
    if (!now || now.getAttribute("y") !== old.getAttribute("y")) continue;
    const by = `${number(old, "x") - number(now, "x")}px`;
    const area = [...old.parentNode.querySelectorAll("rect.area.fresh")].find(
      (r) =>
        number(r, "height") <= 16 &&
        number(r, "x") <= number(now, "x") &&
        number(r, "x") + number(r, "width") > number(now, "x") &&
        Math.abs(number(r, "y") + 11 - number(now, "y")) < 5,
    );
    for (const node of [now, area].filter(Boolean)) node.style.setProperty("--back", by);
    // The unit is written once.
    const unit = now.matches(".explained") ? null : now.textContent.match(/^\S+( .+)$/)?.[1];
    if (unit && !old.textContent.endsWith(unit)) {
      const more = document.createElementNS(SVG, "tspan");
      more.setAttribute("class", "alone");
      more.textContent = unit;
      old.append(more);
    }
  }
  for (const text of svg.querySelectorAll("text")) {
    if (/^[-+]$/.test(text.textContent.trim())) text.classList.add("sign");
  }
}

// --- the page

const snapshots = dataOf("entries").map((entry, index) => new Snapshot(entry, index));
let current = 0; // the one at the top of the window

const headHeight = () => $(".top").offsetHeight;

/** Does something to the page, and keeps the current snapshot where it is. */
function inPlace(change) {
  const { section } = snapshots[current] ?? {};
  const before = section?.getBoundingClientRect().top;
  change();
  if (section) scrollBy(0, section.getBoundingClientRect().top - before);
  markCurrent();
}

function markCurrent() {
  const top = headHeight() + 16;
  current = Math.max(0, snapshots.findLastIndex((s) => s.section.getBoundingClientRect().top <= top));
  snapshots.forEach((s, i) => s.link.classList.toggle("current", i === current));
  nameLegend(snapshots[current]?.names ?? null);
}

/** The names in the head are those of the current snapshot. */
function nameLegend(names) {
  const [old, now] = names ?? ["accepted", "new"];
  $(".legend").classList.toggle("named", Boolean(names));
  $(".key-old .name").textContent = old;
  $(".key-new .name").textContent = now;
  $(".key-same .name").textContent = names ? "both agree" : "unchanged";
  $(".key-fails .name").textContent = names ? "outside" : "fails";
}

function goTo(index) {
  snapshots[Math.max(0, Math.min(snapshots.length - 1, index))]?.section.scrollIntoView();
  markCurrent();
}

/** To the next snapshot or close-up, or the one before. */
function goToNext(step) {
  const all = [...document.querySelectorAll("section:not(.viewed), section:not(.viewed) .close-up")];
  // The name of the snapshot stays above its close-ups.
  const by = (node) => node.getBoundingClientRect().top - headHeight() - (node.tagName === "SECTION" ? 0 : 40);
  const visible = all.filter((node) => node.offsetParent);
  const next = step > 0 ? visible.find((n) => by(n) > 2) : visible.findLast((n) => by(n) < -2);
  if (next) scrollBy(0, by(next));
  markCurrent();
}

function showCount() {
  $(".count").textContent = `✓ ${snapshots.filter((s) => s.isViewed).length}/${snapshots.length}`;
}

function setView(name) {
  if (name !== view) viewBefore = view;
  view = name;
  memory.set("view", name);
  inPlace(showAll);
}

const setMix = (value) => {
  // It is hard to hit the middle.
  mix = Math.abs(value - 50) < 2 ? 50 : Number(value);
  slider.value = mix;
  showMix();
};

/** How strong the accepted and the new ones are, and what is at the same place. */
function showMix() {
  const { classList, style } = document.documentElement;
  const isOverlay = view === "Overlay";
  const strong = [Math.min(1, (100 - mix) / 50), Math.min(1, mix / 50)];
  style.setProperty("--strong-old", strong[0]);
  style.setProperty("--strong-new", strong[1]);
  classList.toggle("one-side", isOverlay && mix !== 50);
  classList.toggle("mostly-old", isOverlay && mix < 50);
  slider.hidden = !isOverlay;
  [".key-old", ".key-new"].forEach((name, i) => {
    $(name).style.opacity = isOverlay ? 0.35 + 0.65 * strong[i] : 1;
    $(name).classList.toggle("alone", isOverlay && mix === i * 100);
  });
}

function showAll() {
  const { classList } = document.documentElement;
  for (const name of VIEWS) classList.toggle(name.toLowerCase(), name === view);
  for (const node of document.querySelectorAll(".views button")) {
    node.setAttribute("aria-pressed", node.textContent === view);
  }
  showMix();
  for (const snapshot of snapshots) snapshot.show();
}

function toggleList() {
  inPlace(() => {
    const isHidden = document.documentElement.classList.toggle("without-list");
    memory.set("without list", isHidden);
    for (const snapshot of snapshots) snapshot.draw();
  });
}

/** Moves the slider of the overlay. */
function setStrength(value) {
  if (view !== "Overlay") setView("Overlay");
  setMix(value);
}

// The plot under the mouse, or else the first one in sight.
function currentPlot() {
  const isShown = ({ svg }) => {
    const { top, bottom, height } = svg.getBoundingClientRect();
    return height > 0 && bottom > headHeight() + 80 && top < innerHeight;
  };
  if (Plot.underMouse && isShown(Plot.underMouse)) return Plot.underMouse;
  return snapshots.flatMap((s) => s.allPlots).find(isShown);
}

function showWholePlots() {
  const zoomed = snapshots.flatMap((s) => s.allPlots).filter((plot) => plot.isZoomed);
  for (const plot of Plot.underMouse?.isZoomed ? [Plot.underMouse] : zoomed) plot.showAll();
}

let firstG = 0; // when `g` was pressed, which is only half a key

function goToTop() {
  const now = Date.now();
  if (now - firstG < 600) scrollTo(0, 0);
  firstG = now;
}

const halfPage = () => (innerHeight - headHeight()) / 2;

const KEYS = {
  ArrowRight: () => goTo(current + 1),
  ArrowLeft: () => goTo(current - 1),
  l: () => goTo(current + 1),
  h: () => goTo(current - 1),
  v: () => snapshots[current]?.toggleViewed(headHeight()),
  b: toggleList,
  g: goToTop,
  G: () => goTo(snapshots.length - 1),
  j: () => scrollBy(0, 60),
  k: () => scrollBy(0, -60),
  "Ctrl d": () => scrollBy(0, halfPage()),
  "Ctrl u": () => scrollBy(0, -halfPage()),
  n: () => goToNext(1),
  N: () => goToNext(-1),
  1: () => setView(VIEWS[0]),
  2: () => setView(VIEWS[1]),
  3: () => setView(VIEWS[2]),
  4: () => setView(VIEWS[3]),
  w: () => setView(view === "Data" ? viewBefore : "Data"),
  a: () => setStrength(12.5),
  s: () => setStrength(50),
  d: () => setStrength(87.5),
  f: () => setStrength(mix > 0 ? 0 : 100),
  "+": () => currentPlot()?.scale(0.5),
  "=": () => currentPlot()?.scale(0.5),
  "-": () => currentPlot()?.scale(2),
  0: showWholePlots,
  Escape: showWholePlots,
  H: () => currentPlot()?.move(-0.25),
  L: () => currentPlot()?.move(0.25),
  "?": () => openHelp(),
};

const help = $("dialog");
function openHelp() {
  help.showModal();
  // Else the browser marks the first button.
  help.focus();
}

addEventListener("keydown", (event) => {
  const { key, shiftKey, target } = event;
  const isCtrl = event.ctrlKey && (key === "d" || key === "u");
  if (event.altKey || event.metaKey || (event.ctrlKey && !isCtrl)) return;
  if (help.open) {
    if (key !== "?" && key !== "Escape") return;
    event.preventDefault();
    help.close();
    return;
  }
  if (target === slider && /^(Arrow|Home|End|Page)/.test(key)) return;
  const moved = { ArrowRight: "L", ArrowLeft: "H" }[key];
  const action = KEYS[isCtrl ? `Ctrl ${key}` : (shiftKey && moved) || key];
  if (!action) return;
  event.preventDefault();
  action();
});

// --- putting it together

const slider = $(".legend input");
slider.addEventListener("input", () => setMix(slider.value));
$(".toggle-list").addEventListener("click", (event) => {
  event.currentTarget.blur();
  toggleList();
});
$(".help").addEventListener("click", (event) => {
  event.currentTarget.blur();
  openHelp();
});
help.addEventListener("click", (event) => {
  if (event.target === help) help.close();
});
VIEWS.forEach((name, i) => $(".views").append(button(name, i + 1, () => setView(name))));

for (const [status, meaning] of Object.entries(STATUS)) {
  const count = snapshots.filter((s) => s.status === status).length;
  if (!count) continue;
  const node = element("span", status === "≠" ? "differs" : status, `${status} ${count}`);
  node.title = `${count} ${meaning}`;
  $(".counts").append(node);
}
// Two recordings of a test aren't accepted or pending.
$(".left code").hidden = snapshots.length > 0 && snapshots.every((s) => s.names);
let group = null;
for (const snapshot of snapshots) {
  if (snapshot.group !== group) {
    group = snapshot.group;
    $("nav").append(element("div", "", group));
  }
  $("nav").append(snapshot.link);
  $("main").append(snapshot.section);
}
// Only what occurs is explained.
const allPictures = snapshots.flatMap((s) => s.pictures).flatMap(({ data }) => [data, ...(data?.elsewhere?.pictures ?? [])]);
const curves = allPictures.filter((picture) => picture?.kind === "curves");
$(".key-tolerance").hidden = !curves.some((picture) => picture.tracks.some((track) => track.band));
$(".key-log").hidden = !curves.some((picture) => picture.log.length);
$(".key-changed").hidden = !snapshots.some((s) => s.tolerance.length);

// Names stay below the head, however many lines that has.
new ResizeObserver(() => {
  document.documentElement.style.setProperty("--top", `${headHeight()}px`);
}).observe($(".top"));
document.documentElement.style.setProperty("--top", `${headHeight()}px`);
if (memory.get("without list", false)) document.documentElement.classList.add("without-list");
showAll();
showCount();
if (location.hash) document.getElementById(decodeURIComponent(location.hash.slice(1)))?.scrollIntoView();
markCurrent();
addEventListener("scroll", markCurrent, { passive: true });
let windowWidth = innerWidth;
addEventListener("resize", () => {
  if (innerWidth === windowWidth) return;
  windowWidth = innerWidth;
  for (const snapshot of snapshots) snapshot.draw();
});
