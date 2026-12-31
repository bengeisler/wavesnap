// Curves that can be zoomed and read. wavesnap has made the rows, their y-axes and all texts, see
// `wavesnap::render::interactive`; what is left for this file is the time.
"use strict";

const CHAR = 7.25; // the width of a character
const LINE = 20; // the height of a line of text
const GAP = 24; // between the two plots of Split, and on the right
const MOST_LOG_LINES = 6;
const MOST_CLOSE_UPS = 5;

const escaped = (text) =>
  String(text).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const last = (list) => list[list.length - 1];
const widest = (texts) => Math.max(0, ...texts.map((text) => [...text].length)) * CHAR;

/** The next larger of 1, 2, 5, 10, 20, … */
function round(x) {
  const power = 10 ** Math.floor(Math.log10(x));
  return [1, 2, 5, 10].find((n) => n * power >= x * 0.999) * power;
}

/** Joins stretches `[from, to]` that are at most `gap` apart. */
function joined(stretches, gap = 0) {
  const out = [];
  for (const [from, to] of [...stretches].sort((a, b) => a[0] - b[0])) {
    const before = last(out);
    if (before && from <= before[1] + gap) before[1] = Math.max(before[1], to);
    else out.push([from, to]);
  }
  return out;
}

/** The changes of a signal in one recording. */
class Side {
  constructor(data, axes) {
    Object.assign(this, data);
    this.digits = axes[data.axis].digits;
    this.origin = axes[data.axis].origin ?? 0;
  }

  /** Which change applies at `tick`; -1 before the first. */
  index(tick) {
    let [low, high] = [0, this.t.length];
    while (low < high) {
      const middle = (low + high) >> 1;
      if (this.t[middle] <= tick) low = middle + 1;
      else high = middle;
    }
    return low - 1;
  }

  at(tick) {
    return this.y[this.index(tick)] ?? null;
  }

  text(tick) {
    const i = this.index(tick);
    if (i < 0 || tick >= this.end) return "";
    if (this.text_of) return this.text_of[i];
    return this.y[i] === null ? "x" : this.number(this.y[i]);
  }

  number(position) {
    return (position + this.origin).toFixed(this.digits);
  }
}

/** A signal, with one side or both. */
class Track {
  constructor(data, ends) {
    Object.assign(this, data);
    for (const name of ["old", "new", "both"]) {
      if (!data[name]) continue;
      const { text, ...rest } = data[name];
      this[name] = new Side({ ...rest, text_of: text }, data.axes);
    }
    this.guides = data.guides.map((guide) => new Side({ ...guide, text_of: guide.text }, data.axes));
    // A signal that turned from a number into a word, say, can't be drawn on one axis.
    this.apart = data.axes.length > 1;
    this.diff = this.differing(ends);
    const [from, to] = [Math.min(...ends), Math.max(...ends)];
    if (this.old && this.new && from < to) this.fails = [...this.fails, [from, to]];
    if (!this.both && !(this.old && this.new)) this.fails = [[0, to]];
  }

  /** Where the values aren't the same, within the tolerance or not. */
  differing(ends) {
    const { old, new: now } = this;
    if (!old || !now) return this.both ? [] : [[0, Math.max(...ends)]];
    const end = Math.min(old.end, now.end);
    const out = [];
    if (this.apart) out.push([0, end]);
    else {
      const ticks = [...new Set([...old.t, ...now.t])].filter((t) => t < end).sort((a, b) => a - b);
      ticks.forEach((tick, i) => {
        if (old.at(tick) !== now.at(tick)) out.push([tick, ticks[i + 1] ?? end]);
      });
    }
    if (old.end !== now.end) out.push([end, Math.max(old.end, now.end)]);
    return joined(out);
  }

  get levels() {
    return this.axes[0].levels;
  }

  sides() {
    return [this.old, this.new, this.both, ...this.guides].filter(Boolean);
  }
}

/** Everything about the recordings of a snapshot. */
class Recording {
  constructor(data, isNew) {
    Object.assign(this, data);
    this.isNew = isNew;
    this.full = Math.max(1, data.full); // an empty recording has an axis, too
    this.ends = data.ends.map((end) => end ?? data.full);
    this.tracks = data.tracks.map((track) => new Track(track, this.ends));
    this.log = data.log.map(([tick, text, sign]) => ({ tick, text, sign })).sort((a, b) => a.tick - b.tick);
  }

  time(tick) {
    return (tick * this.tick).toFixed(this.digits);
  }

  /** The whole recording, and what of it is too small to see in a plot of `width` pixels. */
  parts(width) {
    const all = [0, this.full];
    if (this.isNew || this.parts_of_diagram) return [all];
    const least = (6 / width) * this.full;
    // What fails matters most: within a tolerance, there may be differences all the time.
    const narrow = this.tracks.flatMap((track) =>
      joined(track.fails.length ? track.fails : track.diff, least).filter(([from, to]) => to - from < least),
    );
    const around = joined(narrow, least).map(([from, to]) => {
      const room = Math.max(4, (to - from) * 0.6);
      return [Math.floor(from - room), Math.ceil(to + room)];
    });
    const flat = this.tracks.map((track) => this.hardlyApart(track)).filter(Boolean);
    const closeUps = joined([...around, ...flat]).map(([from, to]) => [Math.max(0, from), Math.min(this.full, to)]);
    const isMost = ([from, to]) => to - from > this.full * 0.6;
    return [all, ...closeUps.filter((part) => !isMost(part))];
  }

  /** A part where one can see the difference, if the curves are on top of each other all the time. */
  hardlyApart(track) {
    if (track.levels || track.apart || !track.old || !track.new || !track.diff.length) return null;
    const { old, new: now } = track;
    const [low, high] = extent([old, now], 0, this.full);
    const least = (high - low) / 40;
    let most = [0, 0];
    for (const [from, to] of track.diff) {
      for (const tick of [from, ...old.t, ...now.t]) {
        if (tick < from || tick >= to || tick >= Math.min(old.end, now.end)) continue;
        const distance = Math.abs(old.at(tick) - now.at(tick));
        if (distance >= least) return null;
        if (distance > most[1]) most = [tick, distance];
      }
    }
    const [tick, distance] = most;
    if (!distance) return null;
    let room = 4;
    const isClear = (room) => {
      const [low, high] = extent([old, now], tick - room, tick + room);
      return high - low <= distance * 10;
    };
    while (room * 2 < this.full && isClear(room * 2)) room *= 2;
    return [tick - room, tick + room];
  }
}

/** The lowest and highest position from one tick to another. */
function extent(sides, from, to) {
  let [low, high] = [Infinity, -Infinity];
  for (const side of sides) {
    for (let i = Math.max(0, side.index(from)); i < side.t.length && side.t[i] <= to; i++) {
      if (side.y[i] === null) continue;
      low = Math.min(low, side.y[i]);
      high = Math.max(high, side.y[i]);
    }
  }
  return low > high ? [0, 0] : [low, high];
}

const SVG = "http://www.w3.org/2000/svg";
const OF_SIGN = {
  "-": { curve: "gone", text: "g", area: "del", side: "old" },
  "+": { curve: "fresh", text: "f", area: "add", side: "new" },
  " ": { curve: "same", text: "", area: "paper", side: "" },
};

/** Part of a recording: all its rows from one tick to another. */
class Plot {
  /**
   * `mode`: a function that tells the view, `Overlay`, `Unified` or `Split`. `onZoom` is called with whether only a
   * part is shown.
   */
  constructor(recording, [from, to], columns, mode, onZoom) {
    Object.assign(this, { recording, from, to, columns, mode, onZoom });
    this.all = [from, to];
    this.cursor = null;
    this.side = 0;
    this.svg = document.createElementNS(SVG, "svg");
    this.svg.setAttribute("class", "plot");
    this.listen();
  }

  /** How wide names, values and labels of `recording` are, so that all its plots are aligned. */
  static columns(recording) {
    const names = recording.tracks.map((t) => t.name + (t.unit ? ` ${t.unit}` : ""));
    const more = [
      ...recording.tracks.map((t) => t.sub ?? ""),
      ...recording.markers.map((m) => m.label),
      ...(recording.lanes?.rows ?? []).flatMap((row) => [row.name, row.sub]),
    ];
    const values = recording.tracks.flatMap((t) =>
      t.sides().flatMap((side) => side.text_of ?? side.y.map((y) => (y === null ? "x" : side.number(y)))),
    );
    const labels = recording.tracks.flatMap((t) => t.axes.flatMap((axis) => axis.ticks.map(([, label]) => label)));
    // Only the longest one matters, and there may be very many.
    const longest = (texts) => texts.reduce((most, text) => Math.max(most, text.length), 0) * CHAR;
    const name = Math.max(longest(names), longest(more), 7 * CHAR) + 24;
    const value = name + 20 + Math.min(longest([...values, recording.time(recording.full)]), 20 * CHAR);
    return { value, plot: value + 20 + Math.min(longest(labels), 20 * CHAR) };
  }

  get isSplit() {
    return this.mode() === "Split";
  }

  get sides() {
    return this.isSplit ? [0, 1] : [0];
  }

  get isZoomed() {
    return this.from !== this.all[0] || this.to !== this.all[1];
  }

  // --- where things are

  x(tick) {
    const left = this.columns.plot + this.side * (this.plotWidth + GAP);
    return left + ((tick - this.from) / (this.to - this.from)) * this.plotWidth;
  }

  tickAt(x) {
    return this.from + ((x - this.columns.plot) / this.plotWidth) * (this.to - this.from);
  }

  y(row, position, axis = 0) {
    const margin = row.track.levels ? 12 : 10;
    const [low, high] = row.range ?? [row.track.axes[axis].low, row.track.axes[axis].high];
    const part = high > low ? (position - low) / (high - low) : 0.5;
    return row.y + row.height - margin - part * (row.height - 2 * margin);
  }

  /** All rows from top to bottom. */
  layOut() {
    const { tracks, markers, lanes } = this.recording;
    const rows = [];
    const isLog = (e) => e.tick >= this.from && e.tick <= this.to;
    const log = this.recording.log.filter(isLog);
    if (log.length) rows.push(this.textRow({ name: "log" }, log));
    const addMarkers = (track) =>
      markers
        .filter((marker) => marker.track === track)
        .forEach((marker) => rows.push({ marker, name: marker.label, height: 12 + LINE * marker.runs.length }));
    addMarkers(null);
    tracks.forEach((track, i) => {
      if (lanes?.after === i) this.addLanes(rows, lanes);
      rows.push(...this.rowsOf(track));
      addMarkers(i);
    });
    if (lanes?.after >= tracks.length) this.addLanes(rows, lanes);
    let y = this.isSplit ? 24 : 0;
    for (const row of rows) {
      row.y = y;
      y += row.height;
    }
    this.bottom = y;
    this.rows = rows;
  }

  rowsOf(track) {
    const isChanged = track.diff.some(([from, to]) => from < this.all[1] && to > this.all[0]);
    const signs = isChanged && track.old && track.new && (track.apart || this.mode() === "Unified") ? ["-", "+"] : null;
    const sign = track.both ? " " : !track.old ? "+" : !track.new ? "-" : "both";
    return (signs ?? [sign]).map((sign) => {
      const axis = track.apart && sign === "+" ? 1 : 0;
      const { levels, ticks } = track.axes[axis];
      const count = levels ? Math.min(12, ticks.length) : 0;
      let height = levels ? Math.max(32, count * 16 + 10) : signs ? 72 : isChanged || this.recording.isNew ? 104 : 64;
      if ((isChanged && !signs) || track.sub) height = Math.max(44, height);
      const row = { track, sign, axis, height, name: track.name, unit: track.unit, sub: track.sub };
      row.range = this.rangeOf(track, axis);
      return row;
    });
  }

  /** What of a number axis is shown: only what occurs in this part, if its labels can be made here. */
  rangeOf(track, axis) {
    if (track.levels || track.axes[axis].digits === undefined) return null;
    const sides = track.sides().filter((side) => side.axis === axis);
    let [low, high] = extent(sides, this.from, this.to);
    for (const [i, [tick, from, to]] of (track.band ?? []).entries()) {
      const isShown = tick <= this.to && (track.band[i + 1]?.[0] ?? Infinity) >= this.from;
      if (isShown && from !== null) [low, high] = [Math.min(low, from), Math.max(high, to)];
    }
    return low < high ? [low, high] : [low - 1, high + 1];
  }

  addLanes(rows, lanes) {
    for (const { name, sub, happenings } of lanes.rows) {
      const entries = happenings
        .map(([tick, text, sign]) => ({ tick, text, sign }))
        .filter((e) => e.tick >= this.from && e.tick <= this.to);
      const row = this.textRow({ name, sub }, entries);
      rows.push({ ...row, height: Math.max(44, row.height) });
    }
  }

  /** A row with texts at their times. One goes a line down if it would cover another one, or its line. */
  textRow(row, entries) {
    const many = entries.length > 12;
    row.places = this.sides.map((side) => {
      this.side = side;
      const hidden = this.isSplit ? "+-"[side] : null;
      const right = this.isSplit && !side ? this.columns.plot + this.plotWidth + GAP / 2 : this.width - 4;
      const placed = [];
      // Those that differ get their place first.
      const inOrder = entries
        .filter((e) => e.sign !== hidden)
        .sort((a, b) => (a.sign === " ") - (b.sign === " "));
      return inOrder.map((entry) => this.placeText(entry, placed, many, right));
    });
    this.side = 0;
    const lines = row.places.flat().map((p) => (p.isHidden ? 1 : p.line + 1));
    row.height = Math.max(1, ...lines) * LINE + 12;
    row.isFull = many;
    return row;
  }

  placeText(entry, placed, many, right) {
    const x = Math.round(this.x(entry.tick)) + 0.5;
    if (!entry.text) return { ...entry, x, isHidden: true };
    const width = widest([entry.text]) + 12;
    const isLeft = x + width > right;
    const [from, to] = isLeft ? [x - width, x] : [x, x + width];
    const most = many && entry.sign === " " ? 2 : MOST_LOG_LINES;
    const isIn = (x, from, to) => x > from + 1 && x < to - 1;
    const covers = (p, line) => p.line === line && from < p.to + 6 && to > p.from - 6;
    const crosses = (p, line) => (p.line < line ? isIn(p.x, from, to) : p.line > line && isIn(x, p.from, p.to));
    const free = (clash) => {
      let line = 0;
      while (line < most && placed.some((p) => clash(p, line))) line++;
      return line;
    };
    let line = free((p, line) => covers(p, line) || crosses(p, line));
    if (line >= most) line = free(covers);
    const place = { ...entry, x, from, to, line, isLeft, isHidden: line >= most };
    if (!place.isHidden) placed.push(place);
    return place;
  }

  // --- drawing

  line(x1, y1, x2, y2, name) {
    this.out.push(`<line class="${name}" x1="${x1}" y1="${y1}" x2="${x2}" y2="${y2}"/>`);
  }

  rect(x, y, width, height, name) {
    this.out.push(`<rect class="${name}" x="${x}" y="${y}" width="${width}" height="${height}"/>`);
  }

  text(x, y, content, name = "", anchor = "start") {
    this.out.push(`<text class="${name}" x="${x}" y="${y}" text-anchor="${anchor}">${escaped(content)}</text>`);
  }

  path(d, name) {
    if (d) this.out.push(`<path class="${name}" d="${d}"/>`);
  }

  /** Draws in the plot only, not on the names. */
  clipped(draw) {
    this.out.push(`<g clip-path="url(#${this.id}-${this.side})">`);
    draw();
    this.out.push("</g>");
  }

  draw(width = this.width) {
    this.width = width;
    const room = width - this.columns.plot - GAP;
    this.plotWidth = Math.max(40, this.isSplit ? (room - GAP) / 2 : room);
    this.layOut();
    this.out = [];
    this.id = `clip${(Plot.count = (Plot.count ?? 0) + 1)}`;
    this.drawNames();
    for (this.side of this.sides) {
      const left = this.x(this.from);
      const clip = `<rect x="${left}" y="0" width="${this.plotWidth}" height="${this.bottom}"/>`;
      this.out.push(`<defs><clipPath id="${this.id}-${this.side}">${clip}</clipPath></defs>`);
      if (this.isSplit) this.text(left, 16, ["accepted", "new"][this.side], "gf"[this.side]);
      this.clipped(() => this.drawFailing());
      this.drawGrid();
      for (const row of this.rows) {
        if (row.places) this.drawTexts(row);
        if (row.marker) this.drawMarker(row);
      }
      this.clipped(() => this.rows.filter((row) => row.track).forEach((row) => this.drawCurves(row)));
      this.drawTimes();
    }
    this.side = 0;
    this.out.push('<g class="cursor"></g>');
    this.svg.setAttribute("width", width);
    this.svg.setAttribute("height", this.bottom + 26);
    this.svg.innerHTML = this.out.join("");
    this.onZoom(this);
    this.drawCursor();
  }

  /** The sign that a row has in the current plot; `null` if it has nothing there. */
  signOf(row) {
    if (!this.isSplit || row.sign === " ") return row.sign;
    const own = "-+"[this.side];
    return row.sign === "both" || row.sign === own ? own : null;
  }

  drawNames() {
    for (const row of this.rows) {
      const base = row.y + LINE;
      if (row.y) this.line(0, row.y + 0.5, this.width, row.y + 0.5, "row");
      if (row.sign === "-" || row.sign === "+") this.text(8, base, row.sign, OF_SIGN[row.sign].text);
      this.text(24, base, row.name);
      if (row.unit) this.text(24 + ([...row.name].length + 1) * CHAR, base, row.unit, "m");
      const hidden = (row.places ?? []).flat().filter((place) => place.isHidden && place.text).length;
      const below = hidden ? `${hidden} more` : row.sub;
      if (below) this.text(24, base + 16, below, "m");
      if (row.track) for (const [y, label] of this.labels(row)) this.text(this.columns.plot - 8, y + 4, label, "m", "end");
    }
    this.line(0, this.bottom + 0.5, this.width, this.bottom + 0.5, "row");
    this.text(24, this.bottom + 17, "time");
    this.text(24 + 5 * CHAR, this.bottom + 17, this.recording.unit, "m");
  }

  /** The labels of a y-axis and where they are, as many as there is room for. */
  labels(row) {
    const axis = row.track.axes[row.axis];
    if (!row.range) {
      const placed = [];
      for (const [position, label] of axis.ticks) {
        const y = this.y(row, position, row.axis);
        if (placed.every(([other]) => Math.abs(other - y) >= 12)) placed.push([y, label]);
      }
      return placed;
    }
    const [low, high] = row.range.map((position) => position + axis.origin);
    const step = Math.max(round((high - low) / (row.height / 26)), 10 ** -axis.digits);
    const digits = Math.min(axis.digits, Math.max(0, Math.ceil(-Math.log10(step) - 1e-9)));
    const out = [];
    for (let i = Math.ceil(low / step - 1e-9); i * step <= high + step * 1e-9; i++) {
      out.push([this.y(row, i * step - axis.origin, row.axis), (i * step || 0).toFixed(digits)]);
    }
    return out;
  }

  drawGrid() {
    const [from, to] = [this.x(this.from), this.x(this.to)];
    for (const row of this.rows) {
      if (!row.track || row.track.levels || this.signOf(row) === null) continue;
      for (const [y] of this.labels(row)) this.line(from, y, to, y, "grid");
    }
  }

  drawFailing() {
    for (const row of this.rows.filter((row) => row.track)) {
      const sign = this.signOf(row);
      if (sign === " " || sign === null) continue;
      const name = sign === "both" ? "add fail" : OF_SIGN[sign].area;
      const top = row.y ? row.y + 1 : 0;
      for (const [from, to] of row.track.fails) {
        this.rect(this.x(from), top, Math.max(2, this.x(to) - this.x(from)), row.y + row.height - top, name);
      }
    }
  }

  drawTexts(row) {
    const places = row.places[this.side] ?? [];
    const below = row.y + row.height;
    const colors = (sign) => (sign === " " && this.recording.isNew ? OF_SIGN["+"] : OF_SIGN[sign]);
    for (const p of places) {
      const name = `${colors(p.sign).curve} mark ${OF_SIGN[p.sign].side}`;
      const top = p.isHidden ? below - 6 : row.y + 6 + LINE * p.line;
      const isShort = !p.text || (p.sign === " " && row.isFull);
      const bottom = !isShort ? this.bottom : p.isHidden ? below : top + LINE;
      this.line(p.x, top, p.x, bottom, name);
    }
    for (const p of places.filter((p) => !p.isHidden)) {
      const { area, side } = OF_SIGN[p.sign];
      this.rect(p.isLeft ? p.from : p.from + 0.5, row.y + 6 + LINE * p.line, p.to - p.from - 0.5, LINE, `${area} ${side}`);
      const x = p.isLeft ? p.x - 6 : p.x + 6;
      this.text(x, row.y + LINE * (p.line + 1), p.text, `${colors(p.sign).text} ${side}`, p.isLeft ? "end" : "start");
    }
  }

  /** A marker is a line down to the time, a ruler goes from where something starts to where it ends. */
  drawMarker(row) {
    const { runs, point } = row.marker;
    const hidden = this.isSplit ? "+-"[this.side] : null;
    runs.forEach((run, i) => {
      if (run.sign === hidden) return;
      const { curve, text, side } = OF_SIGN[run.sign];
      const y = row.y + 16 + LINE * i;
      const name = `${curve} mark ${side}`;
      let end = this.x(this.from);
      this.clipped(() => {
        for (const [from, to, starts, ends] of run.stretches) {
          const [x1, x2] = [this.x(from), this.x(to)];
          if (point) this.line(x1, y - 6, x1, this.bottom, name);
          else {
            this.line(x1, y, x2, y, name);
            if (starts) this.line(x1, y - 5, x1, y + 5, name);
            if (ends) this.line(x2, y - 5, x2, y + 5, name);
          }
          if (to >= this.from && from <= this.to) end = Math.min(this.x(this.to), Math.max(end, point ? x1 : x2));
        }
      });
      const width = widest([run.length]);
      const isLeft = end + 8 + width > this.x(this.to) + GAP;
      if (isLeft) this.rect(end - width - 12, y - 8, width + 8, 16, "paper");
      this.text(isLeft ? end - 8 : end + 8, y + 4, run.length, `${text} ${side}`, isLeft ? "end" : "start");
    });
  }

  drawCurves(row) {
    const { track } = row;
    const sign = this.signOf(row);
    if (sign === null) return;
    for (const guide of track.guides) this.path(this.curve(row, guide, 0, guide.end), "guide");
    if (track.band && sign !== "-") this.path(this.band(row), "band");
    if (!track.old || !track.new) {
      const side = track.both ?? track.old ?? track.new;
      const isFresh = track.both ? this.recording.isNew : !track.old;
      const isGone = !track.both && !track.new;
      this.path(this.curve(row, side, 0, side.end), isGone ? "gone old" : isFresh ? "fresh new" : "same");
      return;
    }
    let [same, gone, fresh] = ["", "", ""];
    let from = 0;
    for (const [start, end] of [...track.diff, [Infinity, Infinity]]) {
      // Where both are the same, either will do.
      same += this.curve(row, track.new, from, Math.min(start, track.old.end, track.new.end));
      if (sign !== "+") gone += this.curve(row, track.old, start, Math.min(end, track.old.end), true);
      if (sign !== "-") fresh += this.curve(row, track.new, start, Math.min(end, track.new.end), true);
      from = end;
    }
    this.path(same, "same");
    this.path(gone, `gone old${sign === "both" ? " dashed" : ""}`);
    this.path(fresh, "fresh new");
  }

  /** The path of a curve from one tick to another; with `edges`, up to its values before and after. */
  curve(row, side, from, to, edges = false) {
    from = Math.max(from, this.from - 1, 0);
    to = Math.min(to, this.to + 1);
    if (from >= to) return "";
    const y = (i) => (side.y[i] === null || i < 0 ? null : this.y(row, side.y[i], side.axis));
    let i = side.index(from);
    const points = [];
    if (edges && !side.linear && side.t[i] === from && i > 0) points.push([this.x(from), y(i - 1)]);
    points.push([this.x(from), y(i)]);
    for (i++; side.t[i] < to; i++) {
      points.push([this.x(side.linear ? side.t[i] - 1 : side.t[i]), y(i - 1)], [this.x(side.t[i]), y(i)]);
    }
    const goesOn = side.t[i] === to;
    if (side.linear && goesOn) points.push([this.x(to - 1), y(i - 1)], [this.x(to), y(i)]);
    else {
      points.push([this.x(to), y(i - 1)]);
      if (edges && goesOn) points.push([this.x(to), y(i)]);
    }
    let [d, isUp] = ["", true];
    for (const [x, y] of points.length > 4 * this.plotWidth ? thinned(points) : points) {
      if (y !== null) d += `${isUp ? "M" : "L"}${x.toFixed(1)} ${y.toFixed(1)}`;
      isUp = y === null;
    }
    return d;
  }

  band(row) {
    const { band, old } = row.track;
    let d = "";
    // One area for each stretch with values.
    let [above, below] = [[], []];
    const close = () => {
      if (above.length) d += `M${above.join("L")}L${below.reverse().join("L")}Z`;
      [above, below] = [[], []];
    };
    band.forEach(([tick, low, high], i) => {
      const next = band[i + 1]?.[0] ?? old.end;
      if (low === null) return close();
      if (next < this.from || tick > this.to) return;
      for (const at of old.linear && i + 1 < band.length ? [tick] : [tick, next]) {
        above.push(`${this.x(at).toFixed(1)} ${this.y(row, high).toFixed(1)}`);
        below.push(`${this.x(at).toFixed(1)} ${this.y(row, low).toFixed(1)}`);
      }
    });
    close();
    return d;
  }

  drawTimes() {
    const { tick: scale, digits } = this.recording;
    const [left, right] = [this.x(this.from), this.x(this.to)];
    const step = Math.max(round(((this.to - this.from) * scale) / Math.max(2, this.plotWidth / 100)), scale);
    const shown = Math.min(digits, Math.max(0, Math.ceil(-Math.log10(step) - 1e-9)));
    for (let i = Math.ceil((this.from * scale) / step - 1e-9); i * step <= this.to * scale * (1 + 1e-9); i++) {
      const x = this.x((i * step) / scale);
      const anchor = x > right - 16 ? "end" : x < left + 8 ? "start" : "middle";
      this.text(x, this.bottom + 17, (i * step).toFixed(shown), "m", anchor);
    }
  }

  /** The line under the mouse, and on the left all values there; or what is being selected, and how long it is. */
  drawCursor() {
    const { recording, bottom } = this;
    this.out = [];
    const value = (y, text, name) => this.text(this.columns.value, y, text, name, "end");
    if (this.selected) {
      const [from, to] = [...this.selected].sort((a, b) => a - b);
      for (this.side of this.sides) this.rect(this.x(from), 0, this.x(to) - this.x(from), bottom, "selected");
      value(bottom + 17, `Δ ${recording.time(to - from)}`);
    } else if (this.cursor !== null) {
      const tick = Math.floor(this.cursor);
      const x = () => Math.round(this.x(tick)) + 0.5;
      for (this.side of this.sides) this.line(x(), 0, x(), bottom, "now");
      for (const row of this.rows.filter((row) => row.track)) this.drawValues(row, tick, value);
      value(bottom + 17, recording.time(tick));
      this.side = this.mouseSide ?? 0;
      this.drawHiddenText(x());
    }
    this.side = 0;
    this.svg.querySelector(".cursor").innerHTML = this.out.join("");
  }

  drawValues({ track, sign, y }, tick, value) {
    const [old, now] = [track.old, track.new].map((side) => side?.text(tick));
    const base = y + LINE;
    if (track.both) value(base, track.both.text(tick));
    else if (old === now) value(base, now);
    else if (sign === "both") {
      value(base, old, "g");
      value(base + 16, now, "f");
    } else value(base, sign === "-" ? old : now, OF_SIGN[sign].text);
  }

  /** The text of an entry that had no room for it. */
  drawHiddenText(x) {
    for (const row of this.rows.filter((row) => row.places)) {
      const near = (row.places[this.side] ?? []).filter((p) => p.isHidden && p.text && Math.abs(p.x - x) < 3);
      if (!near.length) continue;
      const more = near.length > 1 ? `  (${near.length - 1} more here)` : "";
      const text = `${near[0].sign} ${near[0].text}${more}`.trim();
      const width = widest([text]) + 12;
      const left = x + 8 + width > this.width ? x - 8 - width : x + 8;
      this.rect(left, row.y + 4, width, LINE, "note");
      this.text(left + 6, row.y + 18, text);
    }
  }

  // --- zooming

  zoom(from, to) {
    const [first, end] = this.all;
    const width = Math.max(Math.min(8, end - first), Math.min(end - first, to - from));
    this.from = Math.max(first, Math.min(end - width, (from + to - width) / 2));
    this.to = this.from + width;
    this.draw();
  }

  showAll() {
    this.zoom(...this.all);
  }

  /** Makes the shown time `factor` times as long, around the cursor or the middle. */
  scale(factor) {
    const at = this.cursor ?? (this.from + this.to) / 2;
    const [from, to] = [at - (at - this.from) * factor, at + (this.to - at) * factor];
    this.zoom(Math.max(this.all[0], from), Math.min(this.all[1], to));
  }

  /** Moves by a part of the shown time. */
  move(part) {
    const width = this.to - this.from;
    const from = Math.max(this.all[0], Math.min(this.all[1] - width, this.from + part * width));
    this.zoom(from, from + width);
  }

  listen() {
    const { svg } = this;
    let start = null;
    // With two plots, both have the same times.
    const xOf = (event) => {
      const { plot } = this.columns;
      let x = event.clientX - svg.getBoundingClientRect().left;
      this.mouseSide = this.isSplit && x > plot + this.plotWidth + GAP / 2 ? 1 : 0;
      x -= this.mouseSide * (this.plotWidth + GAP);
      return Math.max(plot, Math.min(plot + this.plotWidth, x));
    };
    const stop = () => {
      start = null;
      this.selected = null;
    };
    svg.addEventListener("pointerdown", (event) => {
      if (event.button !== 0) return;
      start = xOf(event);
      svg.setPointerCapture(event.pointerId);
    });
    svg.addEventListener("pointermove", (event) => {
      Plot.underMouse = this;
      const x = xOf(event);
      if (start !== null && Math.abs(x - start) > 4) this.selected = [start, x].map((x) => Math.round(this.tickAt(x)));
      this.cursor = Math.min(this.recording.full - 1, this.tickAt(x));
      this.drawCursor();
    });
    svg.addEventListener("pointerup", () => {
      const { selected } = this;
      stop();
      if (selected && selected[0] !== selected[1]) this.zoom(Math.min(...selected), Math.max(...selected));
      else this.drawCursor();
    });
    svg.addEventListener("pointercancel", () => {
      stop();
      this.drawCursor();
    });
    svg.addEventListener("pointerleave", () => {
      if (Plot.underMouse === this) Plot.underMouse = null;
      if (start !== null) return;
      this.cursor = null;
      this.drawCursor();
    });
    svg.addEventListener("dblclick", () => this.showAll());
    const onWheel = (event) => {
      const isSideways = Math.abs(event.deltaX) > Math.abs(event.deltaY);
      const by = event.shiftKey ? event.deltaY || event.deltaX : isSideways ? event.deltaX : 0;
      if (!by || !this.isZoomed) return;
      event.preventDefault();
      this.move(by / this.plotWidth);
    };
    svg.addEventListener("wheel", onWheel, { passive: false });
  }
}

/** Of many points in a column of pixels, only the first, the lowest, the highest and the last. */
function thinned(points) {
  const out = [];
  let column = null;
  const flush = () => {
    if (column) out.push(...[column.first, column.low, column.high, column.last].map((y) => [column.x, y]));
    column = null;
  };
  for (const [exact, y] of points) {
    const x = Math.round(exact);
    if (y === null) {
      flush();
      out.push([exact, null]);
      continue;
    }
    if (column?.x !== x) {
      flush();
      column = { x, first: y, low: y, high: y, last: y };
    }
    column.low = Math.min(column.low, y);
    column.high = Math.max(column.high, y);
    column.last = y;
  }
  flush();
  return out;
}
