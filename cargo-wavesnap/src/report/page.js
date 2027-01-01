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

// --- one snapshot

class Snapshot {
  constructor(entry, index) {
    Object.assign(this, entry);
    this.index = index;
    this.plots = [];
    this.section = element("section");
    this.section.id = this.id;
    this.names = this.picture?.names ?? null;
    if (this.names) this.section.classList.add("named");
    this.link = this.makeLink();
    this.body = element("div", "body");
    this.data = element("div", "wave");
    this.section.append(this.makeHead(), ...this.makeNotes(), this.body, this.data);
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
    this.zoomed = button("Show all", "0", () => this.plots[0]?.showAll());
    this.zoomed.hidden = true;
    const head = element("h2", "", label, element("span", "", this.group + (this.line ? `:${this.line}` : "")), element("b", "", name));
    if (this.picture?.title) head.append(element("span", "title", this.picture.title));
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
    const legend = (this.picture?.legend ?? []).filter((part) => part.length).map(makeTerms);
    if (legend.length) out.push(element("div", "terms", ...legend));
    return out;
  }

  // --- the picture

  draw() {
    if (!this.body.clientWidth) return;
    if (this.picture?.kind === "curves") this.drawCurves();
    else if (!this.body.firstChild) this.fillStill();
  }

  drawCurves() {
    if (!this.recording) {
      const { parts, ...data } = this.picture;
      this.recording = new Recording({ ...data, parts_of_diagram: parts }, this.status === "A");
      this.columns = Plot.columns(this.recording);
    }
    const width = this.body.clientWidth;
    if (width !== this.width) {
      this.width = width;
      this.fillCurves(width);
    }
    for (const plot of this.plots) plot.draw(width);
  }

  /** The whole recording, and below it what one couldn't see. */
  fillCurves(width) {
    const { recording } = this;
    const zoomedBefore = this.plots.map((plot) => [plot.from, plot.to, plot.isZoomed]);
    this.plots = [];
    this.body.replaceChildren();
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
    add(all, this.zoomed);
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
    if (this.status === "R") this.body.append(element("p", "note", "Renamed without changes."));
    else if (this.picture) this.body.append(this.makeStills(this.picture.content));
    else if (this.image) this.body.append(element("div", "still del", makeStill(this.image)));
    this.addPictureNotes();
  }

  addPictureNotes() {
    // Long texts have numbers on the axis.
    const texts = (this.picture?.tracks ?? []).flatMap((track) => track.axes.flatMap((axis) => axis.notes));
    for (const note of [...this.remarks, ...texts, ...(this.picture?.notes ?? [])]) {
      this.body.append(element("p", "note", note));
    }
  }

  /** A diagram or a table, twice for Split: once without what is new, and once without what is gone. */
  makeStills(content) {
    const sides = ["old", "new"].map((side) => element("div", `still ${side}`, makeStill(content)));
    const [old, now] = sides;
    old.addEventListener("scroll", () => (now.scrollLeft = old.scrollLeft));
    now.addEventListener("scroll", () => (old.scrollLeft = now.scrollLeft));
    const both = element("div", "stills", ...sides);
    // Positions in an image are known once it is on the page.
    requestAnimationFrame(() => sides.forEach((side) => alignPairs($("svg", side))));
    return both;
  }

  // --- what is shown

  show() {
    const { classList } = this.section;
    classList.toggle("viewed", this.isViewed);
    classList.toggle("as-data", view === "Data" && this.wave.length > 0);
    classList.toggle("can-differ", this.status === "M" || Boolean(this.names));
    this.link.classList.toggle("viewed", this.isViewed);
    this.box.checked = this.isViewed;
    if (view === "Data" && !this.data.firstChild) this.fillData();
    this.draw();
  }

  /** The lines of the file. Very many take a while, so they have to be asked for. */
  fillData(most = 3000) {
    const lines = this.wave.split("\n");
    this.data.replaceChildren(...lines.slice(0, most).map(waveLine));
    const more = lines.length - most;
    if (more <= 0) return;
    const showRest = button(`Show ${more} more lines`, "", () => this.fillData(Infinity));
    this.data.append(element("div", "close-up", showRest));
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

function makeStill(content) {
  const holder = element("div");
  holder.innerHTML = content;
  if ($("table", holder)) pairValues(holder);
  return holder;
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

/** The same for an image: how far a new value is from the old one next to it. */
function alignPairs(svg) {
  if (!svg) return;
  const number = (node, name) => Number(node.getAttribute(name));
  const values = [...svg.querySelectorAll("rect.area")].filter((r) => number(r, "height") <= 16);
  for (const old of svg.querySelectorAll("text.struck")) {
    let now = old.nextElementSibling;
    while (now && !now.matches("text.fresh")) now = now.nextElementSibling;
    if (!now || now.getAttribute("y") !== old.getAttribute("y")) continue;
    const by = `${number(old, "x") - number(now, "x")}px`;
    const area = values.find(
      (r) =>
        r.matches(".fresh") &&
        number(r, "x") <= number(now, "x") &&
        number(r, "x") + number(r, "width") > number(now, "x") &&
        Math.abs(number(r, "y") + 11 - number(now, "y")) < 5,
    );
    for (const node of [now, area].filter(Boolean)) node.style.setProperty("--back", by);
    // The unit is written once.
    const unit = now.textContent.match(/^\S+( .+)$/)?.[1];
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
  return snapshots.flatMap((s) => s.plots).find(isShown);
}

function showWholePlots() {
  const zoomed = snapshots.flatMap((s) => s.plots).filter((plot) => plot.isZoomed);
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
const curves = snapshots.map((s) => s.picture).filter((picture) => picture?.kind === "curves");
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
