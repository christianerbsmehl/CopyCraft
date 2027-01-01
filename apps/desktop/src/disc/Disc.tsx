import { useEffect, useRef } from "react";

import type { CellState } from "../ipc";
import { cellOf, useStore } from "../store";
import { BROKEN, palette, SIZE, STATES, type Palette } from "./look";
import { BURST, Sparks } from "./sparks";

// The data lie on a spiral from the inside to the outside, as on a real disc. Every cell is
// equally long, so the radius grows with the square root.
const TURNS = 24;
const INNER = 0.4;
const OUTER = 0.955;
const radiusAt = (share: number) => Math.sqrt(INNER ** 2 + (OUTER ** 2 - INNER ** 2) * share);
const angleAt = (radius: number) => ((radius - INNER) / (OUTER - INNER)) * TURNS * 2 * Math.PI;
const GROOVE = (OUTER - INNER) / TURNS;

/** Paints cells to a picture that does not turn. */
function paint(
  context: CanvasRenderingContext2D,
  size: number,
  colours: Palette,
  cells: Uint8Array,
  other: (cell: number) => boolean,
  which: Iterable<number>,
) {
  const half = size / 2;
  for (const cell of which) {
    const state: CellState = STATES[cells[cell] ?? 0] ?? "unread";
    const from = radiusAt(cell / cells.length);
    const to = radiusAt((cell + 1) / cells.length);
    const start = angleAt(from);
    const length = angleAt(to) - start;
    const line = (first: number, last: number, width: number, colour: string) => {
      const steps = Math.max(1, Math.ceil(((last - first) * length) / 0.12));
      context.beginPath();
      for (let step = 0; step <= steps; step++) {
        const at = first + ((last - first) * step) / steps;
        const radius = (from + (to - from) * at) * half;
        const angle = start + length * at;
        context.lineTo(half + radius * Math.cos(angle), half + radius * Math.sin(angle));
      }
      context.lineWidth = width * GROOVE * half;
      context.strokeStyle = colour;
      context.stroke();
    };
    // Takes away what was there before.
    context.globalCompositeOperation = "destination-out";
    line(0, 1, 1, "#000");
    context.globalCompositeOperation = "source-over";
    const colour = state === "unread" && other(cell) ? colours.unreadOther : colours[state];
    line(0, BROKEN.has(state) ? 0.62 : 0.86, SIZE[state] * 0.9, colour);
  }
}

/**
 * The disc turns so that the place the drive reads is always under the laser. The picture is what
 * the engine reports, nothing is made up; only the shine and the sparks are for the eye.
 */
export function Disc({ label }: { label: string }) {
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
    // Small and drawn large again, it is a cheap glow.
    const glow = document.createElement("canvas").getContext("2d")!;
    const tracks = disc?.tracks ?? [];
    const starts = disc ? tracks.map((track) => cellOf(disc, track.start)) : [];
    const other = (cell: number) => starts.filter((start) => start <= cell).length % 2 === 0;

    let size = 0;
    let shown = new Uint8Array(0);
    let head = 0;
    let turn = 0;
    let shine = 3.6;
    let last = 0;
    let frame = 0;
    let glowAt = 0;
    const sparks = new Sparks();
    // An error was reported since the last picture.
    let struck = false;
    let ripples: { cell: number; age: number }[] = [];

    const update = () => {
      const { cells } = useStore.getState();
      const changed: number[] = [];
      const all = shown.length !== cells.length;
      if (all) {
        shown = new Uint8Array(cells.length);
        picture.clearRect(0, 0, size, size);
      }
      for (let cell = 0; cell < cells.length; cell++) {
        const now = cells[cell]!;
        if (!all && now === shown[cell]) continue;
        if (!all && STATES[now] === "suspect") struck = true;
        if (!all && STATES[now] === "settled" && ripples.length < 24) ripples.push({ cell, age: 0 });
        shown[cell] = now;
        changed.push(cell);
      }
      paint(picture, size, colours, shown, other, changed);
      return changed.length > 0;
    };

    const draw = (now: number) => {
      const seconds = Math.min(0.1, (now - last) / 1000);
      last = now;
      const { activity, progress } = useStore.getState();
      const busy = activity !== "idle" && activity !== "scanning";
      const moving = busy && !still.matches;
      const half = size / 2;

      if (update() || now - glowAt > 1000) {
        glowAt = now;
        const small = Math.max(1, Math.round(size / 7));
        glow.canvas.width = glow.canvas.height = small;
        glow.imageSmoothingQuality = "high";
        glow.drawImage(picture.canvas, 0, 0, small, small);
      }

      const reading = disc && progress ? cellOf(disc, progress.sector) : null;
      if (reading !== null) {
        // Near places are glided to, far ones jumped to like the real laser does.
        const step = still.matches ? 1 : 1 - Math.exp(-seconds * 9);
        head += (reading - head) * step;
        const wanted = -angleAt(radiusAt(head / Math.max(1, shown.length)));
        const full = 2 * Math.PI;
        const way = ((((wanted - turn) % full) + full * 1.5) % full) - Math.PI;
        if (!still.matches) turn += way * step;
      }
      if (moving) shine += seconds * 7;

      screen.setTransform(1, 0, 0, 1, 0, 0);
      screen.clearRect(0, 0, size, size);
      screen.save();
      screen.translate(half, half);
      screen.rotate(turn);
      screen.globalAlpha = !busy && !useStore.getState().result ? 0 : look === "dark" ? 0.7 : 0.25;
      screen.drawImage(glow.canvas, -half, -half, size, size);
      screen.globalAlpha = 1;
      screen.drawImage(picture.canvas, -half, -half);
      screen.restore();

      if (disc) {
        // The rainbow of a real disc, in neon.
        const light = screen.createConicGradient(shine, half, half);
        for (const at of [0, 0.5]) {
          light.addColorStop(at, "transparent");
          light.addColorStop(at + 0.05, colours.laser);
          light.addColorStop(at + 0.09, look === "dark" ? "#fff" : "#7a5aff");
          light.addColorStop(at + 0.13, colours.pink);
          light.addColorStop(at + 0.2, "transparent");
        }
        screen.fillStyle = light;
        screen.globalAlpha = moving ? 0.16 : 0.22;
        screen.beginPath();
        screen.arc(half, half, OUTER * half, 0, 2 * Math.PI);
        screen.arc(half, half, INNER * half, 0, 2 * Math.PI, true);
        screen.fill();
        screen.globalAlpha = 1;
      }
      screen.lineWidth = 0.006 * half;
      for (const [radius, colour] of [
        [OUTER + 0.025, disc ? colours.laser : colours.line],
        [INNER - 0.035, disc ? colours.pink : colours.line],
      ] as const) {
        screen.strokeStyle = colour;
        screen.beginPath();
        screen.arc(half, half, radius * half, 0, 2 * Math.PI);
        screen.stroke();
      }

      ripples = ripples.filter((ripple) => (ripple.age += seconds * 1.6) < 1);
      for (const { cell, age } of ripples) {
        const radius = radiusAt(cell / shown.length);
        const angle = angleAt(radius) + turn;
        screen.beginPath();
        screen.arc(
          half + radius * half * Math.cos(angle),
          half + radius * half * Math.sin(angle),
          (0.02 + 0.09 * age) * half,
          0,
          2 * Math.PI,
        );
        screen.globalAlpha = 1 - age;
        screen.lineWidth = 0.008 * half;
        screen.strokeStyle = colours.settled;
        screen.stroke();
        screen.globalAlpha = 1;
      }

      if (busy && reading !== null) {
        const state = STATES[shown[Math.min(reading, shown.length - 1)] ?? 0];
        const damaged = state === "suspect" || state === "reread";
        const colour = damaged ? colours.suspect : colours.laser;
        const angle = still.matches ? angleAt(radiusAt(head / shown.length)) : 0;
        const at = radiusAt(head / shown.length) * half;
        screen.save();
        screen.translate(half, half);
        screen.rotate(angle);
        const beam = screen.createLinearGradient(half, 0, at, 0);
        beam.addColorStop(0, "transparent");
        beam.addColorStop(1, colour);
        screen.strokeStyle = beam;
        screen.lineWidth = 0.012 * half;
        screen.beginPath();
        screen.moveTo(half, 0);
        screen.lineTo(at, 0);
        screen.stroke();
        const spot = screen.createRadialGradient(at, 0, 0, at, 0, 0.13 * half);
        spot.addColorStop(0, look === "dark" ? "#fff" : colour);
        spot.addColorStop(0.18, colour);
        spot.addColorStop(1, "transparent");
        screen.fillStyle = spot;
        screen.fillRect(at - 0.13 * half, -0.13 * half, 0.26 * half, 0.26 * half);
        screen.restore();
        if (moving && (damaged || progress?.reread)) sparks.stream(at / half, 0, seconds);
        if (moving && struck) sparks.burst(at / half, 0, BURST);
      }
      struck = false;
      sparks.step(seconds);
      screen.save();
      screen.translate(half, half);
      sparks.draw(screen, half, look === "dark");
      screen.restore();

      // Nothing moves, nothing is drawn: a resting window costs no power.
      frame = moving || ripples.length > 0 || sparks.list.length > 0 ? requestAnimationFrame(draw) : 0;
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
      shown = new Uint8Array(0);
      glowAt = 0;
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
