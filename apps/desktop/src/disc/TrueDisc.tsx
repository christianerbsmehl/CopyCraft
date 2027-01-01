import { useEffect, useRef } from "react";

import type { AngleView, DiscView } from "../ipc";
import { useStore } from "../store";
import { codeOf, palette, STATES } from "./look";
import { BURST, Sparks } from "./sparks";

// Millimetres of a real disc: its edge, and where the program begins.
const EDGE = 60;
const START = 25;
const SCALE = 0.955 / EDGE;
/** Growth of the square of the radius per sector on a usual disc, until the damage tells more. */
const USUAL_GROWTH = 1.45e-5;
const FULL = 2 * Math.PI;
/**
 * The bytes of a sector are spread over a little more than its own length (CIRC), and a sector that
 * is only touched counts as well. So a run of damaged sectors is longer than the damage.
 */
const SMEARED = 2;

const radiusAt = (sector: number, growth: number) =>
  START * Math.sqrt(1 + growth * sector) * SCALE;
const angleAt = ({ turn, growth, zero }: AngleView, sector: number) =>
  ((2 * turn) / growth) * (Math.sqrt(1 + growth * sector) - 1) - zero;

/** Neighbouring damaged sectors with the same state. */
function runsOf(damage: ReadonlyMap<number, number>) {
  const runs: { from: number; to: number; state: number }[] = [];
  for (const sector of [...damage.keys()].sort((a, b) => a - b)) {
    const state = damage.get(sector) ?? 0;
    const last = runs.at(-1);
    if (last && last.to === sector) {
      last.to++;
      // The worst state of the run, as everywhere.
      last.state = Math.max(last.state, state);
    } else runs.push({ from: sector, to: sector + 1, state });
  }
  return runs;
}

/**
 * The disc as it really is, as far as the damage tells. Without a direction every damaged turn is
 * drawn as a whole ring: how far outside it is, is always known.
 */
export function TrueDisc({ label }: { label: string }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const disc = useStore((state) => state.disc);
  const look = useStore((state) => state.look);

  useEffect(() => {
    const element = canvas.current;
    const screen = element?.getContext("2d");
    if (!element || !screen) return;
    const colours = palette();
    const still = matchMedia("(prefers-reduced-motion: reduce)");
    const picture = document.createElement("canvas").getContext("2d")!;
    let size = 0;
    let frame = 0;
    let last = 0;
    let turn = 0;
    const sparks = new Sparks();
    let known = useStore.getState().damage.size;
    let painted = { map: -1, at: 0, angle: null as AngleView | null };

    const paint = (disc: DiscView) => {
      const { cells, damage, angle } = useStore.getState();
      const half = size / 2;
      const growth = angle?.growth ?? USUAL_GROWTH;
      picture.setTransform(1, 0, 0, 1, 0, 0);
      picture.clearRect(0, 0, size, size);
      picture.translate(half, half);

      // What was read, ring by ring. Damage is drawn on top, so here only the reading counts.
      const read = codeOf("read");
      const levels = [colours.unread, colours.read, colours.compared];
      const level = (cell: number) => {
        const state = cells[cell] ?? 0;
        return state < read ? 0 : state === read ? 1 : 2;
      };
      for (let cell = 0; cell < cells.length; ) {
        const now = level(cell);
        let end = cell + 1;
        while (end < cells.length && level(end) === now) end++;
        const [inside, outside] = [cell, end].map(
          (at) => radiusAt((at * disc.sectors) / disc.cells, growth) * half,
        ) as [number, number];
        picture.beginPath();
        picture.arc(0, 0, outside, 0, FULL);
        picture.arc(0, 0, inside, 0, FULL, true);
        picture.globalAlpha = 0.3;
        picture.fillStyle = levels[now]!;
        picture.fill();
        cell = end;
      }
      picture.globalAlpha = 0.6;
      picture.lineWidth = 0.003 * half;
      picture.strokeStyle = colours.unreadOther;
      for (const track of disc.tracks) {
        picture.beginPath();
        picture.arc(0, 0, radiusAt(track.start, growth) * half, 0, FULL);
        picture.stroke();
      }

      picture.globalAlpha = angle ? 0.75 : 0.35;
      picture.lineWidth = Math.max(1.2 * devicePixelRatio, 0.005 * half);
      // The worst are drawn last and stay visible.
      for (const run of runsOf(damage).sort((a, b) => a.state - b.state)) {
        const middle = (run.from + run.to) / 2;
        const radius = radiusAt(middle, growth) * half;
        picture.strokeStyle = colours[STATES[run.state] ?? "suspect"];
        picture.beginPath();
        if (angle) {
          const at = angleAt(angle, middle);
          const each = angleAt(angle, middle + 0.5) - angleAt(angle, middle - 0.5);
          const wide = Math.min(FULL, Math.max(0.35, run.to - run.from - SMEARED) * each);
          picture.arc(0, 0, radius, at - wide / 2, at + wide / 2);
        } else picture.arc(0, 0, radius, 0, FULL);
        picture.stroke();
      }
      picture.globalAlpha = 1;
    };

    const draw = (now: number) => {
      const seconds = Math.min(0.1, (now - last) / 1000);
      last = now;
      const { activity, progress, map, angle, damage } = useStore.getState();
      const busy = activity === "ripping" || activity === "cancelling";
      const moving = busy && !still.matches;
      const half = size / 2;
      const stale = map !== painted.map || angle !== painted.angle;
      // Painting all of it takes a while, so not for each of ten news a second.
      const later = busy && now - painted.at < 250;
      if (stale && !later) {
        if (disc) paint(disc);
        else picture.clearRect(0, 0, size, size);
        painted = { map, at: now, angle };
      }
      if (moving) turn = (turn + seconds * 0.9) % FULL;
      else if (still.matches) turn = 0;
      else {
        // Comes to rest with the main scratch at the upper right.
        turn += (FULL - turn) * (1 - Math.exp(-seconds * 5));
        if (FULL - turn < 0.002) turn = 0;
      }

      screen.setTransform(1, 0, 0, 1, 0, 0);
      screen.clearRect(0, 0, size, size);
      screen.save();
      screen.translate(half, half);
      screen.rotate(turn - FULL / 7);
      screen.drawImage(picture.canvas, -half, -half);
      screen.restore();
      screen.lineWidth = 0.006 * half;
      for (const [radius, colour] of [
        [EDGE * SCALE, disc ? colours.laser : colours.line],
        [START * SCALE - 0.02, disc ? colours.pink : colours.line],
      ] as const) {
        screen.strokeStyle = colour;
        screen.beginPath();
        screen.arc(half, half, radius * half, 0, FULL);
        screen.stroke();
      }
      if (busy && progress) {
        const at = half + radiusAt(progress.sector, angle?.growth ?? USUAL_GROWTH) * half;
        const beam = screen.createLinearGradient(size, 0, at, 0);
        beam.addColorStop(0, "transparent");
        beam.addColorStop(1, colours.laser);
        screen.strokeStyle = beam;
        screen.lineWidth = 0.012 * half;
        screen.beginPath();
        screen.moveTo(size, half);
        screen.lineTo(at, half);
        screen.stroke();
        const wide = 0.09 * half;
        const spot = screen.createRadialGradient(at, half, 0, at, half, wide);
        spot.addColorStop(0, look === "dark" ? "#fff" : colours.laser);
        spot.addColorStop(0.2, colours.laser);
        spot.addColorStop(1, "transparent");
        screen.fillStyle = spot;
        screen.fillRect(at - wide, half - wide, 2 * wide, 2 * wide);
        const place = at / half - 1;
        const damaged = progress.reread || damage.has(progress.sector);
        if (moving && damaged) sparks.stream(place, 0, seconds);
        if (moving && damage.size > known) sparks.burst(place, 0, BURST);
      }
      known = damage.size;
      sparks.step(seconds);
      screen.save();
      screen.translate(half, half);
      sparks.draw(screen, half, look === "dark");
      screen.restore();
      const again = moving || sparks.list.length > 0 || turn !== 0 || (stale && later);
      frame = again ? requestAnimationFrame(draw) : 0;
    };
    const wake = () => {
      if (frame !== 0) return;
      last = performance.now();
      frame = requestAnimationFrame(draw);
    };
    const fit = new ResizeObserver(() => {
      size = Math.round(element.clientWidth * devicePixelRatio);
      element.width = element.height = size;
      picture.canvas.width = picture.canvas.height = size;
      painted.map = -1;
      painted.at = 0;
      wake();
    });
    fit.observe(element);
    const forget = useStore.subscribe(wake);
    return () => {
      forget();
      fit.disconnect();
      cancelAnimationFrame(frame);
    };
  }, [disc, look]);

  return <canvas ref={canvas} role="img" aria-label={label} className="aspect-square w-full" />;
}
