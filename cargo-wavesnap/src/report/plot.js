// Curves that can be zoomed and read. wavesnap has made the rows, their y-axes and all texts, see
// `wavesnap::render::interactive`; what is left for this file is the time.
"use strict";

const CHAR = 7.25; // the width of a character
const LINE = 20; // the height of a line of text
const GAP = 24; // between the two plots of Split, and on the right
const MOST_LOG_LINES = 6;
const MOST_CLOSE_UPS = 5;
const STRIP = 22; // the height of a strip with states
const NAME = 16; // the height of a row of names next to it
const ARROW = 7; // the length of the head of an arrow
const MOST_NAMES = 3; // the most rows of names
const MOST_NAME = 24; // longer names of rulers are below their brackets
const MOST_SQUEEZED = 60; // if more have no row, there are too many to look for one

const escaped = (text) =>
  String(text).replace(/[&<>"]/g, (c) => ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;" })[c]);
const last = (list) => list[list.length - 1];
const widest = (texts) => Math.max(0, ...texts.map((text) => [...text].length)) * CHAR;

/** How high a state is that has the level `i` of `count`, as in the images. */
const heightOf = (i, count, most) => (i === 0 ? 0 : i === count - 1 ? most : 3 + ((most - 3) * (i - 1)) / (count - 2));

/** The next larger of 1, 2, 5, 10, 20, … */
function round(x) {
  const power = 10 ** Math.floor(Math.log10(x));
  return [1, 2, 5, 10].find((n) => n * power >= x * 0.999) * power;
}

/** Lines of at most `most` characters, unless a word is longer. */
function wrapped(text, most) {
  const lines = [""];
  for (const word of text.split(" ")) {
    const line = `${last(lines)} ${word}`.trim();
    if (line.length > most && last(lines)) lines.push(word);
    else lines[lines.length - 1] = line;
  }
  return lines;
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

/**
 * Rows for names `{ from, to }` at lines at `from`, in their order, from the strip outwards. Of two, the one on the left
 * is further away, so no line runs through a name. `undefined` where there are too many. The same as in the images.
 */
function hang(names) {
  const rows = [];
  let start = 0;
  while (start < names.length) {
    let [end, right] = [start + 1, names[start].to];
    while (end < names.length && names[end].from <= right) right = Math.max(right, names[end++].to);
    for (let i = end - 1; i >= start; i--) {
      rows[i] = 0;
      for (let j = i + 1; j < end && names[j].from <= names[i].to; j++) rows[i] = Math.max(rows[i], rows[j] + 1);
      if (rows[i] < MOST_NAMES) continue;
      rows.fill(undefined, start, end);
      break;
    }
    start = end;
  }
  return rows;
}

/**
 * A row for a name that `hang` has none for, or that would go too far to the right: next to its line at `from` where
 * there is room among the `placed` ones, maybe on the left.
 */
function squeeze(name, placed, leftmost, right) {
  const width = name.to - name.from;
  for (const [left, end] of [[name.from, name.to], [name.from - width, name.from]]) {
    for (let row = 0; row < MOST_NAMES; row++) {
      const isFree = (p) =>
        (p.row !== row || end <= p.left || p.end <= left) &&
        (p.row <= row || p.from <= left - 1 || p.from >= end + 1) &&
        (p.row >= row || name.from <= p.left || name.from >= p.end);
      if (left >= leftmost && end <= right && placed.every(isFree)) return { row, left, end };
    }
  }
  return null;
}

/** The position of the last of these sorted ticks that isn't after `tick`; -1 if there is none. */
function lastUpTo(ticks, tick) {
  let [low, high] = [0, ticks.length];
  while (low < high) {
    const middle = (low + high) >> 1;
    if (ticks[middle] <= tick) low = middle + 1;
    else high = middle;
  }
  return low - 1;
}

/** Ticks come as distances from the one before. `[distance, count]` stands for several of the same. */
function ticksOf(distances) {
  const ticks = [];
  let tick = 0;
  for (const part of distances) {
    const [distance, count] = Array.isArray(part) ? part : [part, 1];
    for (let i = 0; i < count; i++) ticks.push((tick += distance));
  }
  return ticks;
}

/** Those of these sorted stretches that have something between two ticks. */
function during(stretches, from, to) {
  let [low, high] = [0, stretches.length];
  while (low < high) {
    const middle = (low + high) >> 1;
    if (stretches[middle][1] <= from) low = middle + 1;
    else high = middle;
  }
  let end = low;
  while (end < stretches.length && stretches[end][0] < to) end++;
  return stretches.slice(low, end);
}

/** The changes of a signal in one recording. */
class Side {
  constructor(data, axes) {
    Object.assign(this, data);
    this.t = ticksOf(data.t);
    this.digits = axes[data.axis].digits;
    this.origin = axes[data.axis].origin ?? 0;
  }

  /** Which change applies at `tick`; -1 before the first. */
  index(tick) {
    return lastUpTo(this.t, tick);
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
  /** `names`: of the recordings, if they are compared with each other. Then what agrees within the tolerance is the same. */
  constructor(data, ends, names) {
    Object.assign(this, data);
    for (const name of ["old", "new", "both"]) {
      if (!data[name]) continue;
      const { text, ...rest } = data[name];
      this[name] = new Side({ ...rest, text_of: text }, data.axes);
    }
    if (data.band) this.band = { ...data.band, t: ticksOf(data.band.t) };
    // Signals to compare this one with, on the same axis. Each can differ by itself.
    // `kin`: whether it is a thin line, looks like the signal itself, or is behind it. `ownName`: if it isn't alone on its axis.
    this.references = (data.references ?? []).map((reference) => new Track({ ...reference, axes: data.axes }, ends, names));
    // A signal that turned from a number into a word, say, can't be drawn on one axis.
    this.apart = data.axes.length > 1;
    this.diff = this.differing(ends);
    if (!this.both && !(this.old && this.new)) this.fails = [[0, Math.max(...ends)]];
    if (names || this.isDifference) this.diff = joined(this.fails);
    // It only says what the others do, and nothing about whether they differ.
    if (this.kin === "behind") [this.diff, this.fails] = [[], []];
  }

  /** Where the values aren't the same, within the tolerance or not. */
  differing(ends) {
    const { old, new: now } = this;
    if (!old || !now) return this.both ? [] : [[0, Math.max(...ends)]];
    const end = Math.min(old.end, now.end);
    const out = [];
    if (this.apart) out.push([0, end]);
    else {
      // From one change to the next. `i` and `j` are how many there were.
      let [i, j] = [0, 0];
      let tick = Math.min(old.t[0] ?? end, now.t[0] ?? end);
      while (tick < end) {
        while (old.t[i] <= tick) i++;
        while (now.t[j] <= tick) j++;
        const next = Math.min(old.t[i] ?? end, now.t[j] ?? end, end);
        if ((old.y[i - 1] ?? null) !== (now.y[j - 1] ?? null)) out.push([tick, next]);
        tick = next;
      }
    }
    if (old.end !== now.end) out.push([end, Math.max(old.end, now.end)]);
    return joined(out);
  }

  get levels() {
    return this.axes[0].levels;
  }

  /** Whether the values stand alone, each on a line from 0. */
  get hasStems() {
    return typeof (this.both ?? this.new ?? this.old).zero === "number";
  }

  /** Whether all states of both recordings have a height instead of a name. */
  get hasOnlyHeights() {
    const isLow = ({ y, heights }) => y.every((y, i) => y === null || (heights?.[i] ?? null) !== null);
    return Boolean(this.old && this.new) && isLow(this.old) && isLow(this.new);
  }

  /** The states of `side` as `{ start, end, name, differs, shared }`; `shared`: the other one starts there as well. */
  states(side) {
    if (side.states) return side.states;
    const other = side === this.old ? this.new : side === this.new ? this.old : null;
    const names = side.names ?? side.text_of;
    const theirs = new Map(other?.t.map((tick, i) => [tick, (other.names ?? other.text_of)?.[i]]));
    let next = 0;
    side.states = side.t.map((start, i) => {
      const end = side.t[i + 1] ?? side.end;
      while (next < this.diff.length && this.diff[next][1] <= start) next++;
      const differs = next < this.diff.length && this.diff[next][0] < end;
      const shared = side === this.both || theirs.get(start) === names[i];
      const level = side.heights?.[i] ?? null;
      return { start, end, name: side.y[i] === null ? null : names[i], differs, shared, level };
    });
    return side.states;
  }

  sides() {
    return [this.old, this.new, this.both, ...this.references.flatMap((reference) => reference.sides())].filter(Boolean);
  }

  /** The signals that have the axis together, in order, if there are several. */
  get peers() {
    const peers = this.references.filter(({ kin }) => kin === "peer");
    return peers.length ? peers.toSpliced(this.place, 0, this) : [];
  }

  /** The signal and its references. */
  signals() {
    return [this, ...this.references];
  }
}

/** Everything about the recordings of a snapshot. */
class Recording {
  constructor(data, isNew) {
    Object.assign(this, data);
    this.isNew = isNew;
    this.full = Math.max(1, data.full); // an empty recording has an axis, too
    this.ends = data.ends.map((end) => end ?? data.full);
    if (data.axis) this.axis = { ...data.axis, t: ticksOf(data.axis.t), rounds: data.axis.rounds.map(ticksOf) };
    this.tracks = data.tracks.map((track) => new Track(track, this.ends, this.names));
    this.arrows = data.arrows.map(([tick, from, to, name, sign, arrived]) => ({ tick, from, to, name, sign, arrived }));
    this.log = data.log.map(([tick, text, sign]) => ({ tick, text, sign })).sort((a, b) => a.tick - b.tick);
  }

  /** The name of all arrows from outside, if it is the same one. */
  get commonName() {
    const names = new Set(this.arrows.filter((arrow) => arrow.from === null).map((arrow) => arrow.name));
    return names.size === 1 ? [...names][0] : null;
  }

  /** What heights and short arrows mean: lists of states, each with the names of its signals. */
  get key() {
    const lists = new Map();
    for (const track of this.tracks) {
      const used = new Set([track.old, track.new, track.both].flatMap((side) => side?.heights ?? []));
      const states = track.heights.map((name, i) => ({ name, i, count: track.heights.length })).reverse();
      const shown = states.filter(({ i }) => used.has(i));
      if (!shown.length) continue;
      const id = JSON.stringify(track.heights);
      const list = lists.get(id) ?? { names: [], states: [] };
      list.names.push(track.name);
      for (const state of shown) if (!list.states.some(({ i }) => i === state.i)) list.states.push(state);
      list.states.sort((a, b) => b.i - a.i);
      lists.set(id, list);
    }
    return [...lists.values()];
  }

  /** Shows the same time in all other pictures, or none. */
  point(tick, from) {
    for (const picture of this.pictures ?? []) if (picture !== from) picture.show(tick);
  }

  /** What a row or a plot with this sign is called. */
  name(sign) {
    return (this.names ?? ["accepted", "new"])["-+".indexOf(sign)];
  }

  /** The time at `tick`, or the value that stands there instead. */
  time(tick) {
    if (this.axis) return this.axis.text[Math.max(0, lastUpTo(this.axis.t, tick))] ?? "";
    return ((tick - this.zero) * this.tick).toFixed(this.digits);
  }

  /** From one tick to another. */
  stretch(from, to) {
    return `${this.time(from)} – ${this.time(this.axis ? to - 1 : to)}`;
  }

  /** What is selected: how long it takes, or from where to where it goes. */
  length(from, to) {
    return this.axis ? this.stretch(from, to) : `Δ ${((to - from) * this.tick).toFixed(this.digits)}`;
  }

  /** As few ticks as can be shown. In very long recordings, the browser can't tell single ticks apart. */
  get fewest() {
    return Math.max(8, this.full * 2 ** -40);
  }

  /** The whole recording, and what of it is too small to see in a plot of `width` pixels. */
  parts(width) {
    const all = [0, this.full];
    const crowds = this.tracks.flatMap((track) => this.crowds(track, width));
    if (this.isNew || this.parts_of_diagram) return [all, ...crowds];
    const least = (6 / width) * this.full;
    // What fails matters most: within a tolerance, there may be differences all the time.
    const signals = this.tracks.filter((track) => !track.isDifference).flatMap((track) => track.signals());
    const narrow = signals.flatMap((track) =>
      joined(track.fails.length ? track.fails : track.diff, least).filter(([from, to]) => to - from < least),
    );
    const around = joined(narrow, least).map(([from, to]) => {
      const room = Math.max(this.fewest / 2, (to - from) * 0.6);
      return [Math.floor(from - room), Math.ceil(to + room)];
    });
    const flat = signals.map((track) => this.hardlyApart(track)).filter(Boolean);
    const closeUps = joined([...around, ...flat]).map(([from, to]) => [Math.max(0, from), Math.min(this.full, to)]);
    const isMost = ([from, to]) => to - from > this.full * 0.6;
    const isIn = ([from, to]) => crowds.some(([start, end]) => start <= from && to <= end);
    const others = closeUps.filter((part) => !isMost(part) && !isIn(part));
    return [all, ...[...others, ...crowds].sort((a, b) => a[0] - b[0])];
  }

  /** Parts for states that are so short and so many that there is no room for their names. */
  crowds(track, width) {
    if (!track.levels) return [];
    const sides = [track.old, track.new, track.both].filter((side) => side && track.axes[side.axis].states);
    const x = (tick) => (tick / this.full) * width;
    const crowded = sides.flatMap((side) => {
      const names = track
        .states(side)
        .filter(({ start, end, name, level }) => name !== null && level === null && widest([name]) + 4 > x(end - start))
        .map((state) => ({ state, from: x((state.start + state.end) / 2), room: widest([state.name]) + 10 }));
      const rows = hang(names.map(({ from, room }) => ({ from, to: from + room })));
      return names.filter((_, i) => rows[i] === undefined);
    });
    const stretches = joined(crowded.map(({ state }) => [state.start, state.end]));
    return stretches.flatMap(([from, to]) => {
      const isIn = ({ state }) => state.start >= from && state.end <= to;
      // As if all were as long, as they often are.
      const room = Math.max(...crowded.filter(isIn).map(({ state, room }) => (room * (to - from)) / (state.end - state.start)));
      const count = Math.ceil(room / width);
      // One can zoom anyway.
      if (count > MOST_CLOSE_UPS) return [];
      const at = (i) => Math.round(from + ((to - from) * i) / count);
      return Array.from({ length: count }, (_, i) => [at(i), at(i + 1)]).filter(([from, to]) => from < to);
    });
  }

  /** A part where one can see the difference, if the curves are on top of each other all the time. */
  hardlyApart(track) {
    if (track.levels || track.apart || !track.old || !track.new || !track.diff.length) return null;
    const { old, new: now } = track;
    const [low, high] = extent([old, now], 0, this.full);
    const least = (high - low) / 40;
    let most = [0, 0];
    for (const [from, to] of track.diff) {
      const end = Math.min(to, old.end, now.end);
      if (from >= end) continue;
      const within = ({ t }) => t.slice(lastUpTo(t, from) + 1, lastUpTo(t, end - 1) + 1);
      for (const tick of [from, ...within(old), ...within(now)]) {
        const distance = Math.abs(old.at(tick) - now.at(tick));
        if (distance >= least) return null;
        if (distance > most[1]) most = [tick, distance];
      }
    }
    const [tick, distance] = most;
    if (!distance) return null;
    let room = this.fewest / 2;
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

/**
 * One signal over another: an image, and under the mouse the time, which the image can't show. Lines in the image grow if one
 * zooms, but what is in a group `.at` only moves, such as a name.
 */
class Path {
  constructor({ image, place, ends, series, isRound, turn }, recording, onZoom) {
    // `turn`: of a polar plot, how much a whole turn is in the unit of the angle.
    Object.assign(this, { image, place, ends, isRound, turn, recording, onZoom });
    const make = (track) => new Track(track, recording.ends, recording.names);
    // All paths, and all that is only points.
    this.series = series.map(({ x, y, isPath }) => {
      const tracks = [make(x), make(y)];
      return { tracks, isPath, courses: tracks.every((track) => track.both) ? ["new"] : ["new", "old"] };
    });
    this.holders = [];
    this.all = [0, 0, place[2], place[3]];
    this.part = this.all; // the left, top, right and bottom end of what is shown, in the image
  }

  /** An element with the image. There can be several, such as both sides of Split. */
  makePicture() {
    const holder = element("div", "path");
    holder.innerHTML = this.image;
    holder.classList.toggle("is-new", this.recording.isNew);
    const svg = $("svg", holder);
    const [left, top, width, height] = this.place;
    const make = (parent, name, attributes) => {
      const node = document.createElementNS(SVG, name);
      for (const [key, value] of Object.entries(attributes)) node.setAttribute(key, value);
      parent.append(node);
      return node;
    };
    const plot = $("g.plot", svg);
    const shapes = [...plot.children].filter((node) => node.tagName === "path");
    const names = [...plot.children].filter((node) => node.tagName !== "path");
    // It cuts off what isn't in the plot.
    const inside = make(plot, "svg", { width, height, overflow: "visible", style: `height: ${height}px` });
    inside.append(...shapes);
    plot.append(...names);
    const number = /-?[\d.]+/g;
    const parts = {
      svg,
      inside,
      scale: $("g.scale", svg),
      shapes: shapes.map((node) => [node, node.getAttribute("d")]),
      names: names.map((node) => [node, node.getAttribute("transform").match(number).map(Number)]),
      now: make(svg, "g", {}),
      values: element("div", "values"),
    };
    parts.allScale = parts.scale.innerHTML;
    holder.append(parts.values);
    this.listen(svg);
    this.holders.push(parts);
    return holder;
  }

  // --- where things are

  side(track, name) {
    return track.both ?? track[name];
  }

  /** From a place in the whole image to where it is shown. */
  shown([x, y]) {
    const [, , width, height] = this.place;
    const [x0, y0, x1, y1] = this.part;
    return [((x - x0) / (x1 - x0)) * width, ((y - y0) / (y1 - y0)) * height];
  }

  /** And back. */
  whole([x, y]) {
    const [, , width, height] = this.place;
    const [x0, y0, x1, y1] = this.part;
    return [x0 + (x / width) * (x1 - x0), y0 + (y / height) * (y1 - y0)];
  }

  isInside([x, y]) {
    const [, , width, height] = this.place;
    return x > -1 && y > -1 && x < width + 1 && y < height + 1;
  }

  /** Where the accepted or the new one of a series is at `tick`, in the whole image. */
  at(series, tick, name) {
    const [, , width, height] = this.place;
    const [x, y] = series.tracks.map((track, axis) => {
      const side = this.side(track, name);
      const position = side && tick < side.end ? side.at(tick) : null;
      if (position === null) return null;
      if (this.turn && axis === 0) return ((position + side.origin) / this.turn) * 2 * Math.PI;
      const [low, high] = this.ends[axis];
      return high > low ? (position + side.origin - low) / (high - low) : 0.5;
    });
    if (x === null || y === null) return null;
    const middle = width / 2;
    return this.turn ? [middle * (1 + y * Math.cos(x)), middle * (1 - y * Math.sin(x))] : [x * width, (1 - y) * height];
  }

  /** The series that is closest to this place, and the time at which it is, unless all are far away. */
  nearest([x, y]) {
    this.points ??= this.series.flatMap((series) =>
      series.courses.flatMap((name) => {
        const ticks = series.tracks.flatMap((track) => [...(this.side(track, name)?.t ?? [])]);
        const all = [...new Set(ticks)].sort((a, b) => a - b);
        return all.map((tick) => [series, tick, this.at(series, tick, name)]).filter(([, , place]) => place);
      }),
    );
    let [best, least] = [[null, null], 30 ** 2];
    for (const [series, tick, place] of this.points) {
      const at = this.shown(place);
      const distance = (at[0] - x) ** 2 + (at[1] - y) ** 2;
      if (distance < least && this.isInside(at)) [best, least] = [[series, tick], distance];
    }
    return best;
  }

  /** Marks where the accepted and the new one of a series are at `tick`. */
  mark(series, tick, out) {
    const [left, top] = this.place;
    const places = ["new", "old"].map((name) => (series.courses.includes(name) ? this.at(series, tick, name) : null));
    const [now, old] = places.map((place) => place && this.shown(place));
    const isSame = !old || (now && now[0] === old[0] && now[1] === old[1]);
    const dot = ([x, y], name) => this.isInside([x, y]) && out.push(`<circle class="point ${name}" cx="${left + x}" cy="${top + y}" r="4"/>`);
    const isHere = now && old && this.isInside(now) && this.isInside(old);
    if (!isSame && isHere) out.push(`<path class="between" d="M${left + old[0]} ${top + old[1]}L${left + now[0]} ${top + now[1]}"/>`);
    if (!isSame) dot(old, "gone");
    if (now) dot(now, isSame ? "" : "fresh");
  }

  /** Marks where all paths are at `tick`, with their values, and the same for single points if the mouse is at them. */
  show(tick, nearest = null) {
    this.tick = tick;
    const out = [];
    const lines = [];
    const [left, top, width, height] = this.place;
    if (tick !== null) {
      const { recording } = this;
      lines.push(element("div", "", `${recording.time(tick)} ${recording.axis ? "" : recording.unit}`));
      const shown = this.series.filter((series) => series.isPath || series === nearest);
      for (const series of shown) if (series.isPath) this.mark(series, tick, out);
      // Two paths can have the same signal along an axis.
      const tracks = new Map(shown.flatMap(({ tracks }) => tracks.map((track) => [track.name, track])));
      for (const track of tracks.values()) {
        const line = element("div", "", `${track.name} `);
        const [b, a] = ["new", "old"].map((name) => this.side(track, name)?.text(tick) ?? "");
        if (a && a !== b) line.append(element("span", "gone", a), " ");
        line.append(element("span", a && a !== b ? "fresh" : "", b));
        lines.push(line);
      }
    }
    if (this.selected) {
      const [x0, y0, x1, y1] = ordered(this.selected);
      const [x, y] = [Math.max(0, x0), Math.max(0, y0)];
      const size = `width="${Math.min(width, x1) - x}" height="${Math.min(height, y1) - y}"`;
      out.push(`<rect class="selected" x="${left + x}" y="${top + y}" ${size}/>`);
    }
    for (const { now, values } of this.holders) {
      now.innerHTML = out.join("");
      values.replaceChildren(...lines.map((line) => line.cloneNode(true)));
    }
  }

  // --- zooming

  get isZoomed() {
    return this.part !== this.all;
  }

  /** The image that one sees, as Split has two. */
  get svg() {
    return this.holders.map(({ svg }) => svg).find((svg) => svg.clientWidth || svg.getBoundingClientRect().width) ?? this.holders[0].svg;
  }

  showAll() {
    this.zoom(this.all);
  }

  /** Shows `factor` times as much, around the mouse or the middle. */
  scale(factor) {
    const [x0, y0, x1, y1] = this.part;
    const [x, y] = this.mouse ? this.whole(this.mouse) : [(x0 + x1) / 2, (y0 + y1) / 2];
    const around = (at, end) => at + (end - at) * factor;
    this.zoom([around(x, x0), around(y, y0), around(x, x1), around(y, y1)]);
  }

  move(part) {
    const [x0, y0, x1, y1] = this.part;
    const by = Math.max(-x0, Math.min(this.all[2] - x1, part * (x1 - x0)));
    this.zoom([x0 + by, y0, x1 + by, y1]);
  }

  /** Shows a part of the whole image. */
  zoom([x0, y0, x1, y1]) {
    const [, , width, height] = this.all;
    if (this.isRound) {
      // Both axes keep the same scale.
      const scale = Math.max((x1 - x0) / width, (y1 - y0) / height);
      const [byX, byY] = [(scale * width - (x1 - x0)) / 2, (scale * height - (y1 - y0)) / 2];
      [x0, x1, y0, y1] = [x0 - byX, x1 + byX, y0 - byY, y1 + byY];
    }
    // Not closer than the image is exact.
    if (Math.min((x1 - x0) / width, (y1 - y0) / height) < 1 / 500) return;
    const isAll = x1 - x0 >= width && y1 - y0 >= height;
    const moved = (from, to, most) => {
      const by = from < 0 ? -from : to > most ? most - to : 0;
      return to - from >= most ? [0, most] : [from + by, to + by];
    };
    const [[a, b], [c, d]] = [moved(x0, x1, width), moved(y0, y1, height)];
    this.part = isAll ? this.all : [a, c, b, d];
    for (const holder of this.holders) this.draw(holder);
    this.show(this.tick ?? null);
    this.onZoom();
  }

  draw({ inside, scale, shapes, names, allScale }) {
    const { isZoomed } = this;
    inside.setAttribute("overflow", isZoomed ? "hidden" : "visible");
    for (const [node, d] of shapes) {
      const moved = (_, x, y) => this.shown([Number(x), Number(y)]).map((x) => x.toFixed(1)).join(" ");
      node.setAttribute("d", isZoomed ? d.replace(/(-?[\d.]+) (-?[\d.]+)/g, moved) : d);
    }
    for (const [node, place] of names) {
      const at = isZoomed ? this.shown(place) : place;
      node.setAttribute("transform", `translate(${at.join(" ")})`);
      node.style.display = this.isInside(at) ? "" : "none";
    }
    scale.innerHTML = !isZoomed ? allScale : this.turn ? this.rings() : this.grid();
  }

  /** Rings at round values, and lines from the center, with labels where one sees them. */
  rings() {
    const [left, top, width, height] = this.place;
    const [x, y] = this.shown([width / 2, height / 2]);
    const radius = ((width / 2) * width) / (this.part[2] - this.part[0]);
    const [low, high] = this.ends[1];
    const [toX, toY] = [width / 2 - x, height / 2 - y];
    const isCenterThere = this.isInside([x, y]);
    const towards = isCenterThere ? Math.PI / 12 : Math.atan2(-toY, toX);
    const at = (angle, far) => [x + far * Math.cos(angle), y - far * Math.sin(angle)];
    const out = [];
    const label = ([x, y], text) => {
      if (x < 12 || x > width - 12 || y < 10 || y > height - 6) return;
      out.push(`<text class="muted" x="${x}" y="${y + 4}" text-anchor="middle">${text}</text>`);
    };
    const step = round(((high - low) * 50) / radius);
    const digits = Math.max(0, Math.ceil(-Math.log10(step) - 1e-9));
    for (let k = Math.ceil(low / step - 1e-9); k * step <= high + step * 1e-9; k++) {
      const far = ((k * step - low) / (high - low)) * radius;
      if (far < 0.5) continue;
      out.push(`<circle class="grid" fill="none" cx="${x}" cy="${y}" r="${far}"/>`);
      label(at(towards, far), (k * step || 0).toFixed(digits));
    }
    // So many degrees that the lines aren't too close to each other.
    const far = isCenterThere ? width / 2 : Math.hypot(toX, toY);
    const degrees = [1, 5, 10].find((degrees) => (far * degrees * Math.PI) / 180 > 60) ?? 30;
    for (let angle = 0; angle < 360; angle += degrees) {
      const direction = (angle * Math.PI) / 180;
      const [endX, endY] = at(direction, radius);
      const [from, to] = [inside(x, endX, 0, width), inside(y, endY, 0, height)];
      const [start, end] = [Math.max(from[0], to[0]), Math.min(from[1], to[1])];
      if (start >= end) continue;
      out.push(`<path class="grid" d="M${x} ${y}L${endX} ${endY}"/>`);
      label(at(direction, end * radius - 16), this.turn > 7 ? `${angle}°` : String(tenth(angle * Math.PI / 18) / 10));
    }
    const size = `width="${width}" height="${height}" style="height: ${height}px"`;
    return `<svg x="${left}" y="${top}" ${size} overflow="hidden">${out.join("")}</svg>`;
  }

  /** Lines at round values with their labels. */
  grid() {
    const [left, top, width, height] = this.place;
    const out = [];
    for (const [i, [low, high]] of this.ends.entries()) {
      const size = this.place[2 + i];
      const value = (at) => low + (i ? 1 - at / size : at / size) * (high - low);
      const [from, to] = [value(this.part[i]), value(this.part[i + 2])].sort((a, b) => a - b);
      const step = round(((to - from) * (i ? 50 : 90)) / size);
      const digits = Math.max(0, Math.ceil(-Math.log10(step) - 1e-9));
      for (let k = Math.ceil(from / step - 1e-9); k * step <= to + step * 1e-9; k++) {
        const part = (k * step - from) / (to - from);
        const label = (k * step || 0).toFixed(digits);
        const at = i ? top + height * (1 - part) : left + width * part;
        out.push(`<path class="grid" d="${i ? `M${left} ${at}H${left + width}` : `M${at} ${top}V${top + height}`}"/>`);
        const place = i ? `x="${left - 8}" y="${at + 4}" text-anchor="end"` : `x="${at}" y="${top + height + 15}" text-anchor="middle"`;
        out.push(`<text class="muted" ${place}>${label}</text>`);
      }
    }
    return out.join("");
  }

  listen(svg) {
    const placeOf = (event) => {
      const { left, top, width } = svg.getBoundingClientRect();
      const scale = svg.viewBox.baseVal.width / width;
      return [(event.clientX - left) * scale - this.place[0], (event.clientY - top) * scale - this.place[1]];
    };
    let start = null;
    svg.addEventListener("pointerdown", (event) => {
      if (event.button !== 0) return;
      start = placeOf(event);
      svg.setPointerCapture(event.pointerId);
    });
    svg.addEventListener("pointermove", (event) => {
      Plot.underMouse = this;
      this.mouse = placeOf(event);
      const isFar = start && Math.hypot(this.mouse[0] - start[0], this.mouse[1] - start[1]) > 6;
      this.selected = isFar ? [...start, ...this.mouse] : null;
      const [series, tick] = this.nearest(this.mouse);
      this.show(tick, series);
      this.recording.point(this.tick, this);
    });
    const stop = () => {
      start = null;
      this.selected = null;
    };
    svg.addEventListener("pointerup", () => {
      const { selected } = this;
      stop();
      if (!selected) return;
      const [x0, y0, x1, y1] = ordered(selected);
      if (x1 - x0 > 3 || y1 - y0 > 3) this.zoom([...this.whole([x0, y0]), ...this.whole([x1, y1])]);
    });
    svg.addEventListener("pointercancel", () => {
      stop();
      this.show(null);
    });
    svg.addEventListener("pointerleave", () => {
      if (Plot.underMouse === this) Plot.underMouse = null;
      if (start) return;
      this.mouse = null;
      this.show(null);
      this.recording.point(null, this);
    });
    svg.addEventListener("dblclick", () => this.showAll());
  }
}

const tenth = (x) => Math.round(x * 10) / 10;

/** Which part of the way from `a` to `b` is between two values. */
function inside(a, b, low, high) {
  if (Math.abs(b - a) < 1e-9) return low < a && a < high ? [0, 1] : [1, 0];
  const [s, t] = [(low - a) / (b - a), (high - a) / (b - a)];
  return [Math.max(0, Math.min(s, t)), Math.min(1, Math.max(s, t))];
}

/** A straight line with gaps where `taken` is: `[left, right, top, bottom]` each. */
function lineAround([x0, y0], [x1, y1], taken = []) {
  const gaps = taken.map(([left, right, top, bottom]) => {
    const [x, y] = [inside(x0, x1, left - 2, right + 2), inside(y0, y1, top, bottom)];
    return [Math.max(x[0], y[0]), Math.min(x[1], y[1])];
  });
  const at = (t) => `${tenth(x0 + t * (x1 - x0))} ${tenth(y0 + t * (y1 - y0))}`;
  let out = "";
  let next = 0;
  for (const [start, end] of [...gaps.filter(([start, end]) => start < end).sort((a, b) => a[0] - b[0]), [1, 1]]) {
    if (start > next) out += `M${at(next)}L${at(start)}`;
    next = Math.max(next, end);
  }
  return out;
}

/** An arrow in any direction. `names`: the classes of its line and of its head. */
function arrowTo([line, head], from, to, taken) {
  const length = Math.max(0.1, Math.hypot(to[0] - from[0], to[1] - from[1]));
  const [dx, dy] = [(to[0] - from[0]) / length, (to[1] - from[1]) / length];
  const at = (back, aside) => [to[0] - back * dx - aside * dy, to[1] - back * dy + aside * dx];
  const [a, b] = [at(8, 4), at(8, -4)].map((point) => point.map(tenth).join(" "));
  const neck = at(Math.min(length, 7), 0);
  return `<path class="${line}" d="${lineAround(from, neck, taken)}"/><path class="${head}" d="M${to.map(tenth).join(" ")}L${a}L${b}Z"/>`;
}

/** One that ends with a cross, as nothing arrives. */
function lostAt([line], from, [x, y], taken) {
  const cross = `M${x - 5} ${y - 5}L${x + 5} ${y + 5}M${x - 5} ${y + 5}L${x + 5} ${y - 5}`;
  return `<path class="${line}" d="${lineAround(from, [x, y], taken)}"/><path class="${line} lost" style="stroke-width:1.6;stroke-dasharray:none" d="${cross}"/>`;
}

/** A rectangle from its left top to its right bottom corner. */
function ordered([x0, y0, x1, y1]) {
  return [Math.min(x0, x1), Math.min(y0, y1), Math.max(x0, x1), Math.max(y0, y1)];
}

const SVG = "http://www.w3.org/2000/svg";
const OF_SIGN = {
  "-": { curve: "gone", text: "g", area: "del", side: "old" },
  "+": { curve: "fresh", text: "f", area: "add", side: "new" },
  " ": { curve: "same", text: "", area: "paper", side: "" },
};

/** What is drawn of a signal behind another one. In the overlay, it is from the recording that the slider is closer to. */
function behind({ old, new: now, both }, sign) {
  const sides = both ? [[both, ""]] : sign === "both" ? [[old, "if-old"], [now, "if-new"]] : [[sign === "-" ? old : now, ""]];
  return sides.filter(([side]) => side);
}

/** Part of a recording: all its rows from one tick to another. */
class Plot {
  /**
   * `mode`: a function that tells the view, `Overlay`, `Stacked` or `Split`. `onZoom` is called with whether only a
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
    const signals = recording.tracks.map((t) => t.name + (t.unit ? ` ${t.unit}` : ""));
    const more = [
      ...(recording.axis ? [`${recording.axis.name} ${recording.unit}`] : []),
      ...recording.tracks.map((t) => t.sub ?? ""),
      // A bit further to the right.
      ...recording.tracks.flatMap((t) => t.peers.map((peer) => ` ${peer.ownName ?? peer.name}`)),
      ...(recording.names ?? []),
      ...recording.markers.map((m) => (m.label.length > MOST_NAME ? "" : m.label)),
      ...(recording.lanes?.rows ?? []).flatMap((row) => [row.name, row.sub]),
    ];
    // Of numbers, the lowest or the highest is the longest.
    const ends = (side) => extent([side], 0, Infinity).map((y) => side.number(y));
    const values = recording.tracks.flatMap((t) => t.sides().flatMap((side) => side.text_of ?? ends(side)));
    const withLabels = recording.tracks.flatMap((t) => t.axes).filter((axis) => !axis.states);
    const labels = withLabels.flatMap((axis) => axis.ticks.map(([, label]) => label));
    // Next to the strips of states that differ.
    if (recording.tracks.some((t) => t.axes[0].states && t.diff.length)) labels.push(...(recording.names ?? []));
    // Only the longest one matters, and there may be very many.
    const longest = (texts) => texts.reduce((most, text) => Math.max(most, text.length), 0) * CHAR;
    const name = Math.max(longest(signals), longest(more), 7 * CHAR) + 24;
    const value = name + 20 + Math.min(longest([...values, recording.time(recording.full)]), 20 * CHAR);
    // Short states at the end have their names next to them, on the right.
    const isShort = (state) => state.end - state.start < recording.full / 10 && state.end > recording.full * 0.9;
    const states = recording.tracks.flatMap((t) =>
      t.sides().flatMap((side) => (t.axes[side.axis].states ? t.states(side) : [])),
    );
    const names = states.filter((state) => state.name !== null && state.level === null && isShort(state)).map((state) => state.name);
    const references = recording.tracks.flatMap((t) => [t.ownName ?? "", ...t.references.map(({ name }) => name)].map((name) => `${name}  `));
    return {
      value,
      plot: value + 20 + Math.min(longest(labels), 20 * CHAR),
      right: Math.min(longest(names), 30 * CHAR),
      references: longest(references),
    };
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
    const left = this.columns.plot + this.side * (this.plotWidth + this.gap);
    return left + ((tick - this.from) / (this.to - this.from)) * this.plotWidth;
  }

  tickAt(x) {
    return this.from + ((x - this.columns.plot) / this.plotWidth) * (this.to - this.from);
  }

  y(row, position, axis = 0) {
    const margin = row.track.levels ? 12 : 10;
    const [low, high] = row.range ?? [row.track.axes[axis].low, row.track.axes[axis].high];
    const part = high > low ? (position - low) / (high - low) : 0.5;
    return row.y + row.height - margin - part * (row.height - row.above - 2 * margin);
  }

  /** What of a band is shown: from which position up to which one. The one that ends just here is needed for a slope. */
  shownOf({ t }) {
    return [Math.max(0, lastUpTo(t, Math.ceil(this.from) - 1)), lastUpTo(t, this.to) + 1];
  }

  /** What of these sorted stretches is shown. Those that are less than half a pixel apart are one. */
  shown(stretches) {
    return joined(during(stretches, this.from - 1, this.to + 1), (this.to - this.from) / this.plotWidth / 2);
  }

  /** All rows from top to bottom. */
  layOut() {
    const { tracks, markers, lanes } = this.recording;
    const rows = [];
    // Once is enough.
    const isWhole = this.all[0] === 0 && this.all[1] === this.recording.full;
    if (isWhole && (this.recording.key.length || this.recording.commonName !== null)) {
      rows.push({ name: "", height: 12 + 18 * Math.max(1, this.recording.key.length), isKey: true });
    }
    const isLog = (e) => e.tick >= this.from && e.tick <= this.to;
    const log = this.recording.log.filter(isLog);
    if (log.length) rows.push(this.textRow({ name: "log" }, log));
    const addMarkers = (track) =>
      markers
        .filter((marker) => marker.track === track)
        .forEach((marker) => rows.push(this.markerRow(marker)));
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
    const isShown = ([from, to]) => from < this.all[1] && to > this.all[0];
    const isChanged = track.signals().some((signal) => signal.diff.some(isShown));
    const signs = isChanged && track.old && track.new && (track.apart || this.mode() === "Stacked") ? ["-", "+"] : null;
    const sign = track.both ? " " : !track.old ? "+" : !track.new ? "-" : "both";
    return (signs ?? [sign]).map((sign) => {
      const axis = track.apart && sign === "+" ? 1 : 0;
      const { levels, ticks } = track.axes[axis];
      const count = levels ? Math.min(12, ticks.length) : 0;
      let height = levels ? Math.max(32, count * 16 + 10) : signs ? 72 : isChanged || this.recording.isNew ? 104 : 64;
      if ((isChanged && !signs) || track.sub || (signs && this.recording.names)) height = Math.max(44, height);
      // Under the mouse, each of several curves has its value below the name of the axis.
      if (track.peers.length) height = Math.max(height, (track.peers.length + (signs ? 1 : 2)) * 16 + 10);
      const above = this.roomAbove(track);
      height += above;
      const row = { track, sign, axis, height, above, name: track.name, unit: track.unit, sub: track.sub };
      row.range = this.rangeOf(track, axis);
      if (track.axes[axis].states) this.layStrips(row, isChanged);
      return row;
    });
  }

  /** The room for the heads of arrows above a row, and for their names. */
  roomAbove(track) {
    const { arrows, tracks, commonName } = this.recording;
    const own = arrows.filter(({ to }) => tracks[to] === track);
    if (own.some(({ from, to }) => (from === null ? commonName === null : from < to))) return 14;
    return own.some(({ from }) => from === null) && !track.levels ? 6 : 0;
  }

  /**
   * The brackets of a marker with their times. In a diff, what both have is with the accepted ones, and in Split on both
   * sides.
   */
  markerRow(marker) {
    let height = 0;
    const runs = this.sides.map((side) => {
      this.side = side;
      let y = 16;
      const own = marker.runs.filter((run) => !this.isSplit || run.sign !== "+-"[side]);
      const rows = own.map((run, i) => {
        const stretches = run.stretches.filter((stretch) => !i || !stretch[6]);
        if (i && run.stretches.length && !stretches.length) return null;
        const items = stretches
          .filter(([from, to]) => to >= this.from && from <= this.to)
          .map(([from, to, starts, ends, time, number, isShared]) => ({
            from: this.x(Math.max(from, this.from)),
            to: this.x(Math.min(to, this.to)),
            ...{ starts, ends, time, number, sign: isShared ? " " : run.sign },
          }));
        const times = this.timesOf(items);
        const row = { y, sign: run.sign, isEmpty: !run.stretches.length, items, times };
        y += LINE + NAME * Math.max(0, ...times.map((time) => (time.row === undefined ? 0 : time.row + 1)));
        return row;
      });
      height = Math.max(height, y);
      return rows.filter(Boolean);
    });
    this.side = 0;
    if (marker.label.length <= MOST_NAME) return { marker, name: marker.label, runs, height: height - 4 };
    const words = wrapped(marker.label, Math.max(MOST_NAME, Math.floor(this.plotWidth / CHAR)));
    return { marker, name: "", runs, words, wordsAt: height, height: height + LINE * words.length - 4 };
  }

  /** Where the times are: in their brackets if these are long enough, or below. */
  timesOf(items) {
    const outside = [];
    const times = [];
    for (const item of items.filter((item) => item.time)) {
      const text = [item.time, item.number].find((text) => widest([text]) + 16 <= item.to - item.from);
      const middle = (item.from + item.to) / 2;
      const { sign } = item;
      if (!text) {
        outside.push({ from: Math.round(middle) + 0.5, sign, item });
        continue;
      }
      const width = widest([text]);
      item.inside = { text, sign, left: middle - width / 2, end: middle + width / 2 };
      times.push(item.inside);
    }
    if (outside.length > MOST_SQUEEZED) return times;
    const place = (key) => {
      const placed = [];
      for (const { from, sign, item } of [...outside].reverse()) {
        const text = item[key];
        const place = squeeze({ from, to: from + 8 + widest([text]) }, placed, this.x(this.from), this.x(this.to) + this.gap);
        if (place) placed.push({ text, sign, from, ...place });
      }
      return placed;
    };
    const [withUnit, without] = [place("time"), place("number")];
    return [...times, ...(withUnit.length < without.length ? without : withUnit)];
  }

  /**
   * Strips of states: the accepted one above the new one, unless a view has them in two rows or plots. If all states have
   * heights, one strip shows both.
   */
  layStrips(row, isChanged) {
    const { track } = row;
    row.plots = this.sides.map((side) => {
      this.side = side;
      const sign = this.signOf(row);
      const of = (sign) => ({ sign, side: sign === "-" ? track.old : track.new });
      if (sign === null) return [];
      if (sign === " ") return [{ sign, side: track.both }];
      if (sign === "both" && !isChanged) return [{ sign: " ", side: track.new }];
      if (sign === "both") return track.hasOnlyHeights ? [{ sign }] : [of("-"), of("+")];
      return [of(sign)];
    });
    row.hidden = 0;
    let [above, below] = [0, 0];
    for (this.side of this.sides) {
      const strips = row.plots[this.side];
      strips.forEach((strip, i) => {
        if (strip.sign === "both") return;
        const isAbove = i + 1 < strips.length;
        const depth = this.layStates(row, strip, isAbove);
        if (isAbove) above = Math.max(above, depth);
        else below = Math.max(below, depth);
      });
    }
    this.side = 0;
    const count = Math.max(1, ...row.plots.map((strips) => strips.length));
    row.top = 10 + row.above + (above ? above * NAME + 4 : 0);
    row.bottom = row.top + count * (STRIP + 4) - 4;
    row.height = Math.max(row.sub || isChanged ? 44 : 0, row.bottom + (below ? below * NAME + 4 : 0) + 10);
  }

  /** The boxes of a strip that are shown, and the names that don't fit in. Returns how many rows these need. */
  layStates(row, strip, isAbove) {
    const states = row.track.states(strip.side).filter((s) => s.name !== null && s.start < this.to && s.end > this.from);
    strip.boxes = states.map((state) => {
      const [from, to] = [this.x(Math.max(state.start, this.from)), this.x(Math.min(state.end, this.to))];
      return { ...state, from, to, fits: state.level !== null || widest([state.name]) + 4 <= to - from };
    });
    // What is the same is named once, below.
    strip.names = strip.boxes
      .filter((box) => !box.fits && (!isAbove || box.differs))
      .map((box) => {
        const x = Math.round((box.from + box.to) / 2) + 0.5;
        return { box, from: x, to: x + 10 + widest([box.name]) };
      });
    const right = this.x(this.to) + this.gap;
    const rows = hang(strip.names);
    const isPlaced = (i) => rows[i] !== undefined && strip.names[i].to <= right;
    strip.names.forEach((name, i) => Object.assign(name, { row: rows[i], left: name.from, end: name.to }));
    let placed = strip.names.filter((_, i) => isPlaced(i));
    let others = strip.names.filter((_, i) => !isPlaced(i));
    if (others.length > MOST_SQUEEZED) others = [];
    // Those that differ get their place first, also before others that had one. From right to left, the line of one doesn't
    // cross the name of the next one.
    if (others.some((name) => name.box.differs) && strip.names.length <= MOST_SQUEEZED) [placed, others] = [[], strip.names.toReversed()];
    others = [...others.filter((name) => name.box.differs), ...others.filter((name) => !name.box.differs)];
    for (const name of others) {
      const place = squeeze(name, placed, this.x(this.from), right);
      if (place) placed.push(Object.assign(name, place));
    }
    row.hidden += strip.names.length - placed.length;
    strip.names = placed;
    return Math.max(0, ...placed.map((name) => name.row + 1));
  }

  /** What of a number axis is shown: only what occurs in this part, if its labels can be made here. */
  rangeOf(track, axis) {
    if (track.levels || track.axes[axis].digits === undefined) return null;
    // Of a part, one wants to see details.
    const isWhole = this.from === 0 && this.to === this.recording.full;
    if (track.axes[axis].isFixed && isWhole) return [track.axes[axis].low, track.axes[axis].high];
    const sides = track.sides().filter((side) => side.axis === axis);
    let [low, high] = extent(sides, this.from, this.to);
    if (track.hasStems) for (const { zero } of sides) [low, high] = [Math.min(low, zero ?? low), Math.max(high, zero ?? high)];
    for (const signal of track.signals()) {
      const { band } = signal;
      if (!band) continue;
      const [first, last] = this.shownOf(band);
      for (let i = first; i < last; i++) {
        if (band.low[i] === null || !this.hasBand(signal, band.t[i], band.t[i + 1] ?? Infinity)) continue;
        low = Math.min(low, band.low[i]);
        high = Math.max(high, band.high[i]);
      }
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
      const right = this.isSplit && !side ? this.columns.plot + this.plotWidth + this.gap / 2 : this.width - 4;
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

  /** `data`: more attributes. */
  text(x, y, content, name = "", anchor = "start", data = "") {
    this.out.push(`<text class="${name}" x="${x}" y="${y}" text-anchor="${anchor}"${data}>${escaped(content)}</text>`);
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
    const { plot, right, references } = this.columns;
    // The room to the right of a plot. Side by side, the plots need it more than the names of states, which can also be on the
    // left of their lines.
    this.gap = GAP + Math.max(references, this.isSplit ? Math.min(right, width / 16) : right);
    const room = width - plot - this.gap;
    this.plotWidth = Math.max(40, this.isSplit ? (room - this.gap) / 2 : room);
    this.layOut();
    this.out = [];
    this.id = `clip${(Plot.count = (Plot.count ?? 0) + 1)}`;
    this.drawNames();
    this.drawKey();
    for (this.side of this.sides) {
      const left = this.x(this.from);
      const clip = `<rect x="${left}" y="0" width="${this.plotWidth}" height="${this.bottom}"/>`;
      this.out.push(`<defs><clipPath id="${this.id}-${this.side}">${clip}</clipPath></defs>`);
      if (this.isSplit) this.text(left, 16, this.recording.name("-+"[this.side]), "gf"[this.side]);
      this.clipped(() => this.drawFailing());
      this.clipped(() => this.drawBands());
      this.drawGrid();
      for (const row of this.rows) {
        if (row.places) this.drawTexts(row);
        if (row.marker) this.drawMarker(row);
      }
      const tracks = this.rows.filter((row) => row.track);
      tracks.filter((row) => row.plots).forEach((row) => this.drawStrips(row));
      const curves = tracks.filter((row) => !row.plots);
      this.clipped(() => curves.filter((row) => !row.track.hasStems).forEach((row) => this.drawCurves(row)));
      // Only the lines next to them go on outside. They are not cut in half at the edge.
      for (const row of curves.filter((row) => row.track.hasStems)) {
        this.clipped(() => this.drawReferenceLines(row));
        this.drawStems(row);
      }
      curves.forEach((row) => this.drawReferences(row));
      this.drawArrows();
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
    // The difference between both is only there once.
    if (row.track?.isDifference && this.isSplit && !this.side) return null;
    if (!this.isSplit || row.sign === " ") return row.sign;
    const own = "-+"[this.side];
    return row.sign === "both" || row.sign === own ? own : null;
  }

  drawNames() {
    for (const row of this.rows) {
      const base = row.y + LINE;
      if (row.y) this.line(0, row.y + 0.5, this.width, row.y + 0.5, "row");
      const hasOne = row.sign === "-" || row.sign === "+";
      if (hasOne && this.recording.names) this.text(24, base + 16, this.recording.name(row.sign), OF_SIGN[row.sign].text);
      else if (hasOne) this.text(8, base, row.sign, OF_SIGN[row.sign].text);
      this.text(24, base, row.name);
      if (row.unit) this.text(24 + ([...row.name].length + 1) * CHAR, base, row.unit, "m");
      const hidden = (row.places ?? []).flat().filter((place) => place.isHidden && place.text).length;
      const below = hidden || row.hidden ? `${hidden || row.hidden} more` : row.sub;
      if (below) this.text(24, base + (hasOne && this.recording.names ? 32 : 16), below, "m");
      if (row.track) for (const [y, label] of this.labels(row)) this.text(this.columns.plot - 8, y + 4, label, "m", "end");
    }
    this.line(0, this.bottom + 0.5, this.width, this.bottom + 0.5, "row");
    const name = this.recording.axis?.name ?? "time";
    this.text(24, this.bottom + 17, name);
    this.text(24 + ([...name].length + 1) * CHAR, this.bottom + 17, this.recording.unit, "m");
  }

  /** The labels of a y-axis and where they are, as many as there is room for. */
  labels(row) {
    const axis = row.track.axes[row.axis];
    if (axis.states) return [];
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
    for (const row of this.rows.filter((row) => row.track && !row.plots)) {
      const sign = this.signOf(row);
      if (sign === null || (sign === " " && !row.track.isDifference)) continue;
      const name = sign === "both" || sign === " " ? "add fail" : OF_SIGN[sign].area;
      const top = row.y ? row.y + 1 : 0;
      const half = row.track.hasStems ? this.tickWidth / 2 : 0; // so that they are in the middle
      for (const [from, to] of this.shown(joined(row.track.signals().flatMap((signal) => signal.fails)))) {
        this.rect(this.x(from) - half, top, Math.max(2, this.x(to) - this.x(from)), row.y + row.height - top, name);
      }
    }
  }

  /** What the tolerance allows, on top of the background of what fails. */
  drawBands() {
    for (const row of this.rows.filter((row) => row.track && !row.plots)) {
      const sign = this.signOf(row);
      if (sign === null || sign === "-") continue;
      for (const track of [...row.track.references, row.track]) {
        if (track.band) this.path(track.hasStems ? this.boxes(row, track) : this.band(row, track), "band");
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
    const { point } = row.marker;
    row.words?.forEach((line, i) => this.text(this.x(this.from), row.y + row.wordsAt + 4 + LINE * i, line));
    for (const { y: top, sign: own, isEmpty, items, times } of row.runs[this.side]) {
      const y = row.y + top;
      if (isEmpty) this.text(this.x(this.from), y + 4, "never", `${OF_SIGN[own].text} ${OF_SIGN[own].side}`);
      this.clipped(() => {
        for (const { from: x1, to: x2, starts, ends, sign, inside } of items) {
          const name = `${OF_SIGN[sign].curve} mark ${OF_SIGN[sign].side}`;
          if (point) {
            this.line(x1, y - 6, x1, this.bottom, name);
            continue;
          }
          const [left, right] = inside ? [inside.left - 4, inside.end + 4] : [x2, x2];
          this.line(x1, y, left, y, name);
          if (right < x2) this.line(right, y, x2, y, name);
          if (starts) this.line(x1, y - 5, x1, y + 5, name);
          if (ends) this.line(x2, y - 5, x2, y + 5, name);
        }
      });
      for (const { text, left, end, from, row: line, sign } of times) {
        const { curve, text: color, side } = OF_SIGN[sign];
        const base = line === undefined ? y + 4 : y + 18 + line * NAME;
        const isLeft = line !== undefined && left < from;
        if (line !== undefined) this.line(from, y, from, base + 1, `${curve} mark ${side}`);
        const x = line === undefined ? left : isLeft ? from - 5 : from + 5;
        this.text(x, base, text, `${color} ${side}`, isLeft ? "end" : "start");
      }
    }
  }

  /** A strip has the background of what fails, a box for each state, and names in them or next to it. */
  drawStrips(row) {
    const strips = row.plots[this.side];
    strips.forEach(({ sign, boxes, names }, i) => {
      if (sign === "both") return this.drawBothHeights(row);
      const isGone = sign === "-";
      const { area, text, side } = OF_SIGN[sign];
      const own = `${OF_SIGN[sign].curve} ${side}${isGone && strips.length > 1 && !this.recording.names ? " dashed" : ""}`;
      const same = sign === " " && this.recording.isNew ? "fresh" : `same ${side}`;
      const top = row.y + row.top + i * (STRIP + 4);
      const bottom = top + STRIP;
      const sides = new Map();
      this.clipped(() => {
        const fails = sign === " " ? [] : row.track.fails;
        for (const [from, to] of this.shown(fails)) this.rect(this.x(from), top, Math.max(2, this.x(to) - this.x(from)), STRIP, `${area} ${side}`);
        this.drawHeights(row, boxes, sign, bottom, same, own);
        const named = boxes.filter((box) => box.level === null);
        for (const [n, box] of named.entries()) {
          sides.set(Math.round(box.from), box.shared ? same : own);
          if (named[n + 1]?.start !== box.end) sides.set(Math.round(box.to), this.differsAt(row.track, box.end - 1) ? own : same);
        }
        const edge = (from, to) => {
          const [x1, x2] = [from, to].map((tick) => this.x(tick).toFixed(1));
          return from < to ? `M${x1} ${top}H${x2}M${x1} ${bottom}H${x2}` : "";
        };
        let [both, differs] = ["", ""];
        for (const { start, end, differs: hasDiff } of named) {
          let at = start;
          for (const [from, to] of sign !== " " && hasDiff ? during(row.track.diff, start, end) : []) {
            both += edge(at, Math.max(at, from));
            differs += edge(Math.max(start, from), Math.min(end, to));
            at = Math.min(end, to);
          }
          both += edge(at, end);
        }
        this.path(both, same);
        this.path(differs, own);
        for (const [x, name] of sides) this.line(x, top, x, bottom, name);
      });
      const color = (box) => `${box.differs ? text : ""} ${side}`;
      const bits = ({ start, end }) => (row.track.register ? ` data-bits="${this.rows.indexOf(row)} ${start} ${end}"` : "");
      for (const box of boxes.filter((box) => box.fits && box.level === null)) this.text((box.from + box.to) / 2, top + 15, box.name, color(box), "middle", bits(box));
      for (const { box, from, left, row: line } of names) {
        const isAbove = i + 1 < strips.length;
        const base = isAbove ? top - 8 - line * NAME : bottom + 16 + line * NAME;
        const name = `${box.differs ? own.replace(" dashed", "") : same} mark`;
        this.line(from, isAbove ? base - 9 : bottom, from, isAbove ? top : base + 1, name);
        const isLeft = left < from;
        this.text(isLeft ? from - 5 : from + 5, base, box.name, color(box), isLeft ? "end" : "start", bits(box));
      }
      if (strips.length > 1) this.text(this.columns.plot - 8, top + 15, this.recording.names ? this.recording.name(sign) : sign, text, "end");
    });
  }

  /** The heights of both in one strip: gray up to where both are, and above that in the color of the higher one. */
  drawBothHeights({ track, y, top }) {
    const bottom = y + top + STRIP;
    const gone = `gone old${this.recording.names ? "" : " dashed"}`;
    const lines = { grid: "", [gone]: "", "fresh new": "" };
    const areas = { same: "", "gone old": "", "fresh new": "" };
    const both = [track.old, track.new].map((side) => track.states(side).filter((state) => state.name !== null));
    const ends = both.flatMap((states) => during(states.map(({ start, end }) => [start, end]), this.from, this.to).flat());
    const cuts = [...new Set(ends)].sort((a, b) => a - b);
    const next = [0, 0];
    this.clipped(() => {
      for (const [from, to] of this.shown(track.fails)) this.rect(this.x(from), bottom - STRIP, Math.max(2, this.x(to) - this.x(from)), STRIP, "add fail");
      for (let n = 0; n + 1 < cuts.length; n++) {
        const [x1, x2] = [Math.max(cuts[n], this.from - 1), Math.min(cuts[n + 1], this.to + 1)].map((tick) => this.x(tick).toFixed(1));
        const [old, now] = both.map((states, i) => {
          while (states[next[i]]?.end <= cuts[n]) next[i]++;
          const state = states[next[i]];
          return state && state.start <= cuts[n] ? heightOf(state.level, track.heights.length, STRIP - 4) : null;
        });
        if (old === null && now === null) continue;
        // Also the lowest state has a line, and no value has none.
        lines[now === null ? gone : old === null ? "fresh new" : "grid"] += `M${x1} ${bottom - 0.5}H${x2}`;
        const shared = Math.min(old ?? 0, now ?? 0);
        const area = (low, high) => (low < high ? `M${x1} ${bottom - high}H${x2}V${bottom - low}H${x1}Z` : "");
        areas.same += area(0, shared);
        areas["gone old"] += area(shared, old ?? 0);
        areas["fresh new"] += area(shared, now ?? 0);
      }
      for (const [name, d] of Object.entries(lines)) this.path(d, name);
      for (const [name, d] of Object.entries(areas)) this.path(d, `height ${name}`);
    });
  }

  /** The states of a strip that have a height: areas on a thin line. */
  drawHeights(row, boxes, sign, bottom, same, own) {
    let [base, both, differs] = ["", "", ""];
    for (const { start, end, level, differs: hasDiff } of boxes) {
      if (level === null) continue;
      const height = heightOf(level, row.track.heights.length, STRIP - 4);
      const area = (from, to) => {
        if (from >= to || !height) return "";
        const [x1, x2] = [Math.max(from, this.from - 1), Math.min(to, this.to + 1)].map((tick) => this.x(tick).toFixed(1));
        return `M${x1} ${bottom - height}H${x2}V${bottom}H${x1}Z`;
      };
      base += `M${this.x(Math.max(start, this.from)).toFixed(1)} ${bottom - 0.5}H${this.x(Math.min(end, this.to)).toFixed(1)}`;
      let at = start;
      for (const [from, to] of sign !== " " && hasDiff ? during(row.track.diff, start, end) : []) {
        both += area(at, Math.max(at, from));
        differs += area(Math.max(start, from), Math.min(end, to));
        at = Math.min(end, to);
      }
      both += area(at, end);
    }
    this.path(base, "grid");
    this.path(both, `height ${same}`);
    this.path(differs, `height ${own}`);
  }

  /** What heights and short arrows mean. */
  drawKey() {
    const row = this.rows.find((row) => row.isKey);
    if (!row) return;
    const { key, commonName, isNew } = this.recording;
    const color = isNew ? "fresh" : "same";
    let [x, y] = [this.x(this.from), row.y + 20];
    const write = (text) => {
      this.text(x, y, text, "m");
      x += widest([text]) + 20;
    };
    key.forEach(({ names, states }, n) => {
      [x, y] = [this.x(this.from), row.y + 20 + 18 * n];
      if (key.length > 1) write(names.join(", "));
      for (const { name, i, count } of states) {
        const height = heightOf(i, count, 12);
        this.line(x, y + 0.5, x + 20, y + 0.5, "grid");
        if (height) this.rect(x, y + 1 - height, 20, height, `height ${color}`);
        x += 27;
        write(name);
      }
    });
    if (commonName === null) return;
    this.arrow(x + 4, y + 1, y - 13, " ", false);
    x += 14;
    write(commonName);
  }

  /** An arrow up or down. */
  arrow(x, from, to, sign, hasStart) {
    const neck = to < from ? to + ARROW : to - ARROW;
    const [line, head] = this.arrowNames(sign);
    this.line(x, from, x, neck, line);
    this.path(`M${x} ${to}L${x - 4} ${neck}H${x + 4}Z`, head);
    if (hasStart) this.out.push(`<circle class="${head}" cx="${x}" cy="${from}" r="3"/>`);
  }

  /** The classes of an arrow: of its line, and of its head. */
  arrowNames(sign) {
    const { curve, side } = OF_SIGN[sign];
    const name = sign === " " ? "" : ` ${curve} ${side}`;
    const isDashed = sign === "-" && this.mode() === "Overlay" && !this.recording.names;
    return [`event${name}${isDashed ? " dashed" : ""}`, `tip${name}`];
  }

  /** What is on the left and on the right of the plot, where no line goes. */
  beside() {
    return [[-1e6, this.x(this.from) - 2, -1e6, 1e6], [this.x(this.to) + 2, 1e6, -1e6, 1e6]];
  }

  /** An arrow of a message that takes time, or the cross of one that never arrives. */
  slanted({ x, end, ends, sign, hasStart, isLost }) {
    const names = this.arrowNames(sign);
    const isIn = (place) => place >= this.x(this.from) - 2 && place <= this.x(this.to) + 2;
    const [from, to] = [[x, ends[0]], [end, ends[1]]];
    if (isLost) this.out.push(lostAt(names, from, to));
    else if (isIn(end)) this.out.push(arrowTo(names, from, to, this.beside()));
    else this.path(lineAround(from, to, this.beside()), names[0]);
    if (hasStart && isIn(x)) this.out.push(`<circle class="${names[1]}" cx="${x}" cy="${ends[0]}" r="3"/>`);
  }

  /** Where an arrow ends that never arrives: between its row and the next one. */
  lost(isUp, [start, end]) {
    const all = this.recording.tracks.map((_, i) => this.edges(i, " ")?.row).filter(Boolean);
    const isNext = ({ top, bottom }) => (isUp ? bottom < start : top > start);
    const next = all.filter(isNext).map(({ top, bottom }) => (isUp ? bottom : top));
    const near = isUp ? Math.max(end, ...next) : Math.min(end, ...next);
    return { ends: [start, (start + near) / 2], base: isUp ? near + 18 : near - 3 };
  }

  /** Top and bottom of what a signal has in this plot: the one with `sign`, or all of it. */
  edges(index, sign) {
    const rows = this.rows.filter((row) => row.track === this.recording.tracks[index] && this.signOf(row) !== null);
    const all = rows.flatMap((row) => {
      if (!row.plots) return [{ sign: row.sign, top: row.y + row.above + 8, bottom: row.y + row.height - 8 }];
      return row.plots[this.side].map((strip, i) => {
        const top = row.y + row.top + i * (STRIP + 4);
        return { sign: strip.sign, top, bottom: top + STRIP, isStrip: true };
      });
    });
    const own = all.filter((edge) => edge.sign === sign);
    const these = own.length ? own : all;
    if (!these.length) return null;
    const row = { top: all[0].top, bottom: last(all).bottom };
    return { top: these[0].top, bottom: last(these).bottom, own: sign === "+" ? last(these) : these[0], row };
  }

  /** The messages between two rows, and short ones from outside. Names that have no room are there if one zooms in. */
  drawArrows() {
    const { arrows, commonName } = this.recording;
    const hidden = this.isSplit ? "+-"[this.side] : null;
    const shown = arrows.filter((a) => a.sign !== hidden && (a.arrived ?? a.tick) >= this.from && a.tick <= this.to);
    const at = (tick) => Math.round(this.x(tick)) + 0.5;
    // One from outside is drawn where it arrives.
    const lines = shown.map((a) => ({ ...a, x: at(a.from === null ? (a.arrived ?? a.tick) : a.tick), end: at(a.arrived ?? a.tick) }));
    const names = [];
    const placed = [];
    for (const { x, end, from, to, name, sign, arrived } of lines.sort((a, b) => (a.sign === " ") - (b.sign === " ") || a.x - b.x)) {
      const target = this.edges(to, sign);
      const source = from === null ? null : this.edges(from, sign);
      if (!target) continue;
      if (source) {
        const isUp = source.top > target.top;
        const ends = isUp ? [source.top, target.bottom + 1] : [source.bottom, target.top - 1];
        const arrow = { x, end, ends, from: ends[0], base: isUp ? target.row.bottom + 18 : target.row.top - 3, sign, name, hasStart: true };
        placed.push(arrived === null ? { ...arrow, ...this.lost(isUp, ends), isLost: true } : arrow);
      } else {
        const { top, bottom, isStrip } = target.own;
        const ends = [isStrip ? bottom : top, target.row.top - 9];
        const isTold = commonName !== null;
        const arrow = { x, end, ends, from: isStrip ? top : ends[1], base: target.row.top - 3, sign, name, hasStart: false, isTold };
        placed.push(arrived === null ? { ...arrow, ends: [ends[1], ends[1]], from: ends[1], isLost: true } : arrow);
      }
    }
    // Lines go through an arrow's surroundings, but other arrows don't.
    for (const { x, end, ends, from } of placed) {
      if (x === end) this.line(x, from, x, ends[1], "around");
      else this.path(lineAround([x, from], [end, ends[1]], this.beside()), "around");
    }
    for (const arrow of placed) {
      if (arrow.x === arrow.end && !arrow.isLost) this.arrow(arrow.x, ...arrow.ends, arrow.sign, arrow.hasStart);
      else this.slanted(arrow);
    }
    for (const { x, end: right, base, name, sign, isTold } of placed) {
      if (isTold) continue;
      const near = placed.filter(({ ends }) => Math.min(...ends) < base + 2 && Math.max(...ends) > base - 10);
      const width = widest([name]);
      const isFree = ([left, end]) =>
        left >= this.x(this.from) - 2 &&
        end <= this.x(this.to) + this.gap &&
        near.every((other) => other.end <= left - 4 || other.x >= end + 2) &&
        names.every((other) => Math.abs(other.base - base) >= 12 || other.end < left || other.left > end);
      const place = [[right + 7, right + 7 + width], [x - 7 - width, x - 7]].find(isFree);
      if (!place) continue;
      names.push({ base, left: place[0], end: place[1] });
      this.text(place[0], base, name, `${OF_SIGN[sign].text} ${OF_SIGN[sign].side}`);
    }
  }

  differsAt(track, tick) {
    return during(track.diff, tick, tick + 1).length > 0;
  }

  /** The curves of a signal, over those of its references. */
  drawCurves(row) {
    const { track } = row;
    this.drawReferenceLines(row);
    this.drawCurvesOf(row, track, track.references.some(({ kin }) => kin !== "peer") ? " main" : "");
  }

  drawReferenceLines(row) {
    const { references } = row.track;
    const main = references.some(({ kin }) => kin !== "peer") ? " main" : "";
    for (const kin of ["behind", "reference", "peer"]) {
      const others = references.filter((reference) => reference.kin === kin);
      for (const other of others) this.drawCurvesOf(row, other, kin === "peer" ? main : ` ${kin}`);
    }
  }

  drawCurvesOf(row, track, kind) {
    const sign = this.signOf(row);
    if (sign === null) return;
    if (track.kin === "behind") {
      for (const [side, when] of behind(track, sign)) this.path(this.curve(row, side, 0, side.end), `same${kind} ${when}`);
      return;
    }
    if (track.isDifference) {
      let from = 0;
      for (const [start, end] of [...this.shown(track.diff), [Infinity, Infinity]]) {
        this.path(this.curve(row, track.both, from, Math.min(start, track.both.end)), "same");
        this.path(this.curve(row, track.both, start, Math.min(end, track.both.end), true), "fresh");
        from = end;
      }
      return;
    }
    if (!track.old || !track.new) {
      const side = track.both ?? track.old ?? track.new;
      const isFresh = track.both ? this.recording.isNew && !/reference|behind/.test(kind) : !track.old;
      const isGone = !track.both && !track.new;
      // A reference that only the other recording has.
      if ((isGone && sign === "+") || (!track.both && !track.old && sign === "-")) return;
      this.path(this.curve(row, side, 0, side.end), `${isGone ? "gone old" : isFresh ? "fresh new" : "same"}${kind}`);
      return;
    }
    let [same, gone, fresh] = ["", "", ""];
    let from = 0;
    for (const [start, end] of [...this.shown(track.diff), [Infinity, Infinity]]) {
      const upTo = Math.min(start, track.old.end, track.new.end);
      if (!this.recording.names) {
        // Where both are the same, either will do.
        same += this.curve(row, track.new, from, upTo);
      } else {
        if (sign !== "-") same += this.curve(row, track.new, from, upTo);
        if (sign !== "+") same += this.curve(row, track.old, from, upTo);
      }
      if (sign !== "+") gone += this.curve(row, track.old, start, Math.min(end, track.old.end), true);
      if (sign !== "-") fresh += this.curve(row, track.new, start, Math.min(end, track.new.end), true);
      from = end;
    }
    this.path(same, `same${kind}`);
    this.path(gone, `gone old${sign === "both" && !this.recording.names ? " dashed" : ""}${kind}`);
    this.path(fresh, `fresh new${kind}`);
  }

  /**
   * Values that stand alone: lines from 0 to a point. With both sides in one plot, a line has the color of what is the same up to
   * where both are equal.
   */
  drawStems(row) {
    const { track } = row;
    const sign = this.signOf(row);
    if (sign === null) return;
    const { old, new: now, both } = track;
    const { zero: origin, axis } = both ?? now ?? old;
    const zero = this.y(row, origin, axis);
    const layers = { same: new Stems(zero), gone: new Stems(zero), fresh: new Stems(zero) };
    const sides = [old, now, both].filter(Boolean);
    const [first, end] = [Math.max(0, Math.ceil(this.from)), Math.min(this.to, Math.max(...sides.map((side) => side.end)))];
    if (first >= end) return;
    const cuts = new Set([first, end]);
    const cut = (tick) => tick > first && tick < end && cuts.add(tick);
    for (const { t, end } of sides) {
      for (let i = Math.max(0, lastUpTo(t, first)); i < t.length && t[i] < end; i++) cut(t[i]);
      cut(end);
    }
    during(track.diff, first, end).flat().forEach(cut);
    const ticks = [...cuts].sort((a, b) => a - b);
    for (let i = 0; i + 1 < ticks.length; i++) {
      const [from, to] = [ticks[i], ticks[i + 1]];
      const yOf = (side) => {
        const position = side && from < side.end ? side.at(from) : null;
        return position === null ? null : this.y(row, position, side.axis);
      };
      const [before, after] = [yOf(old), yOf(now)];
      const differs = this.differsAt(track, from);
      for (const x of this.places(from, to)) {
        const until = Math.min(x + Math.max(1, this.tickWidth), this.x(Math.min(end, this.to)));
        if (both) {
          layers.same.zeroAt(x, until, yOf(both));
          layers[track.isDifference && differs ? "fresh" : "same"].value(x, zero, yOf(both));
          continue;
        }
        // The line at 0 says that there is a value.
        const other = before !== null && after !== null ? "same" : null;
        if (sign !== "+") layers[other ?? "gone"].zeroAt(x, until, before);
        if (sign !== "-") layers[other ?? "fresh"].zeroAt(x, until, after);
        let shared = zero;
        if (sign === "both" && differs && before < zero === after < zero && other) {
          shared = Math.abs(before - zero) < Math.abs(after - zero) ? before : after;
          layers.same.line(x, zero, shared);
        }
        if (sign !== "+") layers[differs ? "gone" : "same"].value(x, shared, before);
        if (sign !== "-") layers[differs ? "fresh" : "same"].value(x, shared, after);
      }
    }
    const names = {
      same: both && this.recording.isNew ? "fresh new" : "same",
      gone: "gone old",
      fresh: "fresh new",
    };
    for (const [layer, stems] of Object.entries(layers)) {
      const dashed = layer === "gone" && sign === "both" && !this.recording.names ? " dashed" : "";
      this.path(stems.base(), `${layer === "same" ? "same" : names[layer]} base`);
      this.path(stems.lines(), `${names[layer]}${this.tickWidth < 4 ? "" : " stem"}${dashed}`);
      if (this.tickWidth >= 8) this.path(stems.points(), `${names[layer]} dot`);
    }
  }

  get tickWidth() {
    return this.plotWidth / (this.to - this.from);
  }

  /** Where the values from one tick to another are; not more than one for each pixel. */
  *places(from, to) {
    const width = this.tickWidth;
    if (width >= 1) {
      for (let tick = from; tick < to; tick++) yield this.x(tick);
      return;
    }
    const end = this.x(to - 1);
    for (let x = Math.floor(this.x(from)); x <= end; x++) yield x;
  }

  /** Whether the tolerance of a signal is drawn somewhere between these ticks. Of values that stand alone, it is only around those that differ. */
  hasBand(track, from, to) {
    return !track.hasStems || track.isDifference || during(track.diff, from, to).length > 0;
  }

  /** The boxes of what a tolerance allows around values that stand alone. */
  boxes(row, track) {
    const { band, isDifference, diff } = track;
    const { end } = track.old ?? track.both;
    const [first, last] = this.shownOf(band);
    const half = Math.max(0.5, this.tickWidth * 0.36);
    let d = "";
    for (let i = first; i < last; i++) {
      if (band.low[i] === null) continue;
      const [start, stop] = [Math.max(band.t[i], Math.floor(this.from) - 1), Math.min(band.t[i + 1] ?? end, this.to + 1)];
      if (start >= stop) continue;
      const [top, bottom] = [this.y(row, band.high[i]), this.y(row, band.low[i])].map((y) => y.toFixed(1));
      for (const [from, to] of isDifference ? [[start, stop]] : during(diff, start, stop)) {
        for (const x of this.places(Math.max(from, start), Math.min(to, stop))) {
          d += `M${(x - half).toFixed(1)} ${top}H${(x + half).toFixed(1)}V${bottom}H${(x - half).toFixed(1)}Z`;
        }
      }
    }
    return d;
  }

  /** The names of references at the ends of their lines. They go down if they would cover each other. */
  drawReferences(row) {
    const sign = this.signOf(row);
    if (sign === null) return;
    const names = [];
    const { references, ownName } = row.track;
    const own = ownName ? [{ ...row.track, name: ownName, kin: "peer" }] : [];
    for (const { name, kin, old, new: now, both, diff } of [...references, ...own]) {
      const text = kin === "peer" ? "" : "m";
      if (kin === "behind") {
        for (const [side, when] of behind({ old, new: now, both }, sign)) names.push({ name, text, when, y: this.lastOf(row, side), sign: " " });
        continue;
      }
      // If only one of them goes on, the other one doesn't end there.
      const ends = [old, now].map((side) => Math.min(side?.end ?? 0, this.to));
      const end = (side) => side && (both || sign !== "both" || Math.min(side.end, this.to) === Math.max(...ends)) && this.lastOf(row, side);
      const isOnlyLonger = old && now && ends[0] !== ends[1] && diff.every(([from]) => from >= Math.min(...ends));
      const [gone, fresh] = [sign === "+" ? null : end(old), sign === "-" ? null : end(now)];
      const isSame = (old && now && (end(old) === end(now) || (this.recording.names && !diff.length))) || both;
      if (isSame) names.push({ name, text, y: end(both ?? now), sign: " " });
      else if (isOnlyLonger) names.push({ name, text, y: typeof fresh === "number" ? fresh : gone, sign: " " });
      else names.push({ name, y: gone, sign: "-" }, { name, y: fresh, sign: "+" });
    }
    // Those that the slider hides take no room.
    const whens = names.some(({ when }) => when) ? ["if-old", "if-new"] : [""];
    for (const now of whens) this.drawEnds(row, names.filter(({ when }) => !when || when === now), now);
  }

  /** Names at the right edge, next to the ends of their curves, but not on each other. */
  drawEnds(row, names, when) {
    const placed = names.filter(({ y }) => typeof y === "number").sort((a, b) => a.y - b.y);
    placed.forEach((place, i) => (place.at = Math.max(place.y, i ? placed[i - 1].at + 13 : 0)));
    let lowest = row.y + row.height - 6;
    for (const place of [...placed].reverse()) {
      place.at = Math.min(place.at, lowest);
      lowest = place.at - 13;
    }
    const right = this.x(this.to);
    for (const { name, text, y, at, sign } of placed) {
      const { curve, text: color, side } = OF_SIGN[sign];
      this.path(`M${right} ${y.toFixed(1)}L${right + 8} ${at.toFixed(1)}`, `${curve} ${side} ${when} reference`);
      this.text(right + 12, at + 4, name, `${color || text} ${side} ${when}`);
    }
  }

  /** Where the last value of `side` is that is shown, if there is one. */
  lastOf(row, side) {
    let i = side.index(Math.min(this.to, side.end) - 1);
    while (i >= 0 && side.y[i] === null) i--;
    return i < 0 ? null : this.y(row, side.y[i], side.axis);
  }

  /** The path of a curve from one tick to another; with `edges`, up to its values before and after. */
  curve(row, side, from, to, edges = false) {
    from = Math.max(from, this.from - 1, 0);
    to = Math.min(to, this.to + 1);
    if (from >= to) return "";
    const y = (i) => (side.y[i] === null || i < 0 ? null : this.y(row, side.y[i], side.axis));
    let i = side.index(from);
    const line = this.newLine(2 * (lastUpTo(side.t, to) - i) + 2);
    if (edges && !side.linear && side.t[i] === from && i > 0) line.add(this.x(from), y(i - 1));
    let now = y(i);
    line.add(this.x(from), now);
    for (i++; side.t[i] < to; i++) {
      line.add(this.x(side.linear ? side.t[i] - 1 : side.t[i]), now);
      now = y(i);
      line.add(this.x(side.t[i]), now);
    }
    const goesOn = side.t[i] === to;
    if (side.linear && goesOn) {
      line.add(this.x(to - 1), now);
      line.add(this.x(to), y(i));
    } else {
      line.add(this.x(to), now);
      if (edges && goesOn) line.add(this.x(to), y(i));
    }
    let [d, isUp] = ["", true];
    for (const [x, y] of line.end()) {
      if (y !== null) d += `${isUp ? "M" : "L"}${x.toFixed(1)} ${y.toFixed(1)}`;
      isUp = y === null;
    }
    return d;
  }

  /** The outline of what a tolerance allows. */
  band(row, { band, old, both }) {
    const { linear, end } = old ?? both; // of a difference
    const { t, low, high } = band;
    const [first, last] = this.shownOf(band);
    const count = (last - first) * (linear ? 1 : 2);
    const newLines = () => [this.newLine(count), this.newLine(count)];
    const text = (line) => line.end().map(([x, y]) => `${x.toFixed(1)} ${y.toFixed(1)}`);
    let d = "";
    // One area for each stretch with values.
    let [above, below] = newLines();
    const close = () => {
      if (!above.isEmpty) d += `M${text(above).join("L")}L${text(below).reverse().join("L")}Z`;
      [above, below] = newLines();
    };
    for (let i = first; i < last; i++) {
      if (low[i] === null) {
        close();
        continue;
      }
      const [top, bottom] = [this.y(row, high[i]), this.y(row, low[i])];
      above.add(this.x(t[i]), top);
      below.add(this.x(t[i]), bottom);
      if (linear && i + 1 < t.length) continue;
      const right = this.x(t[i + 1] ?? end);
      above.add(right, top);
      below.add(right, bottom);
    }
    close();
    return d;
  }

  /** A line of about so many points. */
  newLine(count) {
    return new Line(count > 4 * this.plotWidth);
  }

  /** The ticks that label an axis with the values of a signal: of the sets that fit, the one without large gaps. */
  roundTicks() {
    const { axis } = this.recording;
    const isShown = (tick) => tick >= this.from && tick < this.to;
    const room = (tick) => (this.recording.time(tick).length * CHAR) / 2;
    let best = [Infinity, null];
    for (const set of axis.rounds) {
      const ticks = set.filter(isShown);
      const fits = ticks.every((tick, i) => !i || this.x(tick) - this.x(ticks[i - 1]) >= room(tick) + room(ticks[i - 1]) + 12);
      if (ticks.length < 2 || !fits) continue;
      const places = [this.from, ...ticks, this.to];
      const largest = Math.max(...places.slice(1).map((place, i) => place - places[i]));
      if (largest < best[0]) best = [largest, ticks];
    }
    if (best[1]) return best[1];
    const step = Math.max(1, round(((this.to - this.from) * 100) / this.plotWidth));
    const first = Math.ceil(this.from / step);
    return Array.from({ length: Math.ceil(this.to / step) - first }, (_, i) => (first + i) * step);
  }

  drawTimes() {
    const { tick: scale, digits, zero } = this.recording;
    const [left, right] = [this.x(this.from), this.x(this.to)];
    if (this.recording.axis) {
      for (const tick of this.roundTicks()) {
        const x = this.x(tick);
        this.text(x, this.bottom + 17, this.recording.time(tick), "m", x < left + 8 ? "start" : "middle");
      }
      return;
    }
    const step = Math.max(round(((this.to - this.from) * scale) / Math.max(2, this.plotWidth / 100)), scale);
    const shown = Math.min(digits, Math.max(0, Math.ceil(-Math.log10(step) - 1e-9)));
    for (let i = Math.ceil(((this.from - zero) * scale) / step - 1e-9); i * step <= (this.to - zero) * scale + step * 1e-9; i++) {
      const x = this.x((i * step) / scale + zero);
      const anchor = x > right - 16 ? "end" : x < left + 8 ? "start" : "middle";
      this.text(x, this.bottom + 17, (i * step || 0).toFixed(shown), "m", anchor);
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
      value(bottom + 17, recording.length(from, to));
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

  /** Puts the cursor at a time, or takes it away. */
  show(tick) {
    this.cursor = tick;
    this.drawCursor();
  }

  drawValues({ track, sign, y }, tick, value) {
    let base = y + LINE;
    for (const peer of track.peers) {
      // Only the other recording has it.
      if (!peer.both && ((sign === "-" && !peer.old) || (sign === "+" && !peer.new))) continue;
      base += 16;
      this.text(32, base, peer.ownName ?? peer.name, "m");
      base += this.drawValue(peer, sign, base, tick, value);
    }
    if (!track.peers.length) this.drawValue(track, sign, base, tick, value);
  }

  /** The value of a signal, or the accepted and the new one. Returns the height of the second line. */
  drawValue(track, sign, base, tick, value) {
    const [old, now] = [track.old, track.new].map((side) => side?.text(tick));
    if (track.both) value(base, track.both.text(tick));
    else if (old === now) value(base, now);
    else if (sign === "both") {
      // What agrees is gray.
      const isGray = this.recording.names && !this.differsAt(track, tick);
      if (old !== undefined) value(base, old, isGray ? "m" : "g");
      if (now !== undefined) value(old === undefined ? base : base + 16, now, isGray ? "m" : "f");
      return old === undefined || now === undefined ? 0 : 16;
    } else value(base, sign === "-" ? old : now, OF_SIGN[sign].text);
    return 0;
  }

  /** What the bits of a number in a box mean, at the time of the cursor. */
  showBits(event) {
    const node = event.target.closest?.("[data-bits]");
    if (!node) return bitBox.leave(event);
    const [row, start, end] = node.dataset.bits.split(" ").map(Number);
    const { track } = this.rows[row];
    // A name next to its box is at another time.
    const tick = Math.max(start, Math.min(end - 1, Math.floor(this.cursor)));
    const bitsOf = (side) => (side && tick < side.end ? side.bits[side.index(tick)] : undefined);
    const [old, now] = track.both ? [undefined, track.both] : [track.old, track.new];
    // The box is below both strips, so that it doesn't cover one of them, and stays if the mouse goes from one to the other.
    const [text, plot] = [node, this.svg].map((element) => element.getBoundingClientRect());
    const strips = this.edges(this.recording.tracks.indexOf(track), " ").row;
    const area = { top: Math.min(text.top, plot.top + strips.top), bottom: Math.max(text.bottom, plot.top + strips.bottom) };
    const group = `${this.rows.findIndex((row) => row.track === track)} ${this.mouseSide}`;
    bitBox.show(node, track.register, bitsOf(old) ?? undefined, bitsOf(now) ?? undefined, area, group);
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
    const width = Math.max(Math.min(this.recording.fewest, end - first), Math.min(end - first, to - from));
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
      this.mouseSide = this.isSplit && x > plot + this.plotWidth + this.gap / 2 ? 1 : 0;
      x -= this.mouseSide * (this.plotWidth + this.gap);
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
      // The nearest value, if all of them stand alone.
      const tracks = this.recording.tracks;
      const ahead = tracks.length && tracks.every((track) => track.hasStems) ? 0.5 : 0;
      this.cursor = Math.min(this.recording.full - 1, this.tickAt(x) + ahead);
      this.drawCursor();
      this.recording.point(Math.floor(this.cursor), this);
      if (start === null) this.showBits(event);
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
      bitBox.hide();
      if (start !== null) return;
      this.show(null);
      this.recording.point(null, this);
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

/** Values that stand alone, in one color: from left to right, lines that start at `zero`. */
class Stems {
  constructor(zero) {
    this.zero = zero;
    this.stretches = [];
    this.stems = [];
    this.ends = [];
  }

  /** The line at 0, if there is a value. */
  zeroAt(x, until, y) {
    if (y === null) return;
    const stretch = last(this.stretches);
    if (stretch && stretch[1] >= x - 0.01) stretch[1] = Math.max(stretch[1], until);
    else this.stretches.push([x, until]);
  }

  /** A line from somewhere to a point at the value. A value of 0 has none, or else a spectrum would be full of them. */
  value(x, from, y) {
    if (y === null) return;
    this.line(x, from, y);
    if (y !== this.zero) this.ends.push([x, y]);
  }

  line(x, from, to) {
    const [top, bottom] = [Math.min(from, to), Math.max(from, to)];
    if (top === bottom) return;
    const stem = last(this.stems);
    // Several in one place are one line.
    if (stem && stem[0] >= x) [stem[1], stem[2]] = [Math.min(stem[1], top), Math.max(stem[2], bottom)];
    else this.stems.push([x, top, bottom]);
  }

  base() {
    return this.stretches.map(([from, to]) => `M${from.toFixed(1)} ${this.zero.toFixed(1)}H${to.toFixed(1)}`).join("");
  }

  lines() {
    return this.stems.map(([x, top, bottom]) => `M${x.toFixed(1)} ${bottom.toFixed(1)}V${top.toFixed(1)}`).join("");
  }

  points() {
    return this.ends.map(([x, y]) => `M${x.toFixed(1)} ${y.toFixed(1)}h0`).join("");
  }
}

/** The points of a line, one after the other. Of a `dense` one, only the first, the lowest, the highest and the last of each column of pixels. */
class Line {
  constructor(dense) {
    this.dense = dense;
    this.points = [];
    this.column = null;
  }

  get isEmpty() {
    return !this.points.length && !this.column;
  }

  /** Without a position `y`, the line ends here. */
  add(exact, y) {
    if (!this.dense) {
      this.points.push([exact, y]);
      return;
    }
    if (y === null) {
      this.flush();
      this.points.push([exact, null]);
      return;
    }
    const x = Math.round(exact);
    const { column } = this;
    if (column?.x !== x) {
      this.flush();
      this.column = { x, first: y, low: y, high: y, last: y };
      return;
    }
    if (y < column.low) column.low = y;
    if (y > column.high) column.high = y;
    column.last = y;
  }

  flush() {
    const { column } = this;
    this.column = null;
    if (!column) return;
    const { x, first, low, high, last } = column;
    this.points.push([x, first]);
    if (low < first) this.points.push([x, low]);
    if (high > low) this.points.push([x, high]);
    if (last < high) this.points.push([x, last]);
  }

  /** All points. */
  end() {
    this.flush();
    return this.points;
  }
}
