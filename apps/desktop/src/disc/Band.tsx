import { useEffect, useRef, type MouseEvent } from "react";

import type { CellState, TrackView } from "../ipc";
import { cellOf, useStore } from "../store";
import { BROKEN, palette, SIZE, STATES } from "./look";

/** A column has at least so many pixels. */
const COLUMN = 4;

/**
 * One track of the disc as a band. Hidden from screen readers: the row has the result as text.
 * After a rip a click asks about the place; the buttons of `Spot` do the same with the keyboard.
 */
export function Band({ track }: { track: TrackView }) {
  const canvas = useRef<HTMLCanvasElement>(null);
  const disc = useStore((state) => state.disc);
  const look = useStore((state) => state.look);
  const spot = useStore((state) => state.spot);
  const ask = useStore((state) => state.ask);
  const done = useStore((state) => state.result?.tracks.some((t) => t.number === track.number));

  useEffect(() => {
    const element = canvas.current;
    const context = element?.getContext("2d");
    if (!element || !context || !disc) return;
    const colours = palette();
    const from = cellOf(disc, track.start);
    const to = Math.max(from + 1, cellOf(disc, track.start + track.sectors - 1) + 1);
    let before = "";
    const draw = () => {
      const cells = useStore.getState().cells.subarray(from, to);
      const width = Math.round(element.clientWidth * devicePixelRatio);
      const height = Math.round(element.clientHeight * devicePixelRatio);
      const now = `${width} ${height} ${cells.join("")}`;
      if (now === before) return;
      before = now;
      element.width = width;
      element.height = height;
      // Several cells may share a column. The worst one is seen.
      const columns = Math.min(cells.length, Math.floor(width / (COLUMN * devicePixelRatio)));
      for (let column = 0; column < columns; column++) {
        const first = Math.floor((column * cells.length) / columns);
        const last = Math.floor(((column + 1) * cells.length) / columns);
        const state: CellState = STATES[Math.max(...cells.subarray(first, last))] ?? "unread";
        // Whole pixels, or the gaps would flicker.
        const left = Math.round((column * width) / columns);
        const thick = Math.round(((column + 1) * width) / columns) - left - Math.ceil(devicePixelRatio);
        const tall = SIZE[state] * height;
        context.fillStyle = colours[state];
        if (BROKEN.has(state)) {
          context.fillRect(left, (height - tall) / 2, thick, tall * 0.36);
          context.fillRect(left, (height + tall) / 2 - tall * 0.36, thick, tall * 0.36);
        } else context.fillRect(left, (height - tall) / 2, thick, tall);
      }
    };
    const fit = new ResizeObserver(draw);
    fit.observe(element);
    const forget = useStore.subscribe((state, old) => {
      if (state.map !== old.map) draw();
    });
    return () => {
      forget();
      fit.disconnect();
    };
  }, [disc, look, track]);

  const click = (event: MouseEvent<HTMLElement>) => {
    const { left, width } = event.currentTarget.getBoundingClientRect();
    const share = Math.min(1, Math.max(0, (event.clientX - left) / width));
    const sector = track.start + Math.min(track.sectors - 1, Math.floor(share * track.sectors));
    // A column stands for many sectors, and nobody hits it exactly.
    void ask(sector, Math.ceil((2 * COLUMN * track.sectors) / width));
  };
  const marked = done && spot?.track === track.number ? spot : null;
  const middle = marked && marked.start + (marked.to - marked.from) / 2;

  return (
    <div
      aria-hidden="true"
      data-band={track.number}
      className={`relative ${done ? "cursor-pointer" : ""}`}
      onClick={done ? click : undefined}
    >
      <canvas ref={canvas} className="block h-5 w-full" />
      {middle !== null && (
        <i
          data-mark
          className="pointer-events-none absolute -inset-y-1 w-2.5 -translate-x-1/2 border-2 border-text"
          style={{ left: `${(100 * middle) / track.sectors}%` }}
        />
      )}
    </div>
  );
}
