import type { CellState } from "../ipc";

/** Order of the codes in `Store.cells`. */
export const STATES = [
  "unread",
  "read",
  "compared",
  "settled",
  "confirmed",
  "repeated",
  "uncertain",
  "missing",
  "reread",
  "suspect",
] as const satisfies readonly CellState[];

export const codeOf = (state: CellState) => STATES.indexOf(state);

/** Share of the height of a band or the width of a groove. States differ by more than colour. */
export const SIZE: Record<CellState, number> = {
  unread: 0.24,
  read: 0.36,
  compared: 0.56,
  settled: 0.8,
  confirmed: 0.8,
  repeated: 0.8,
  uncertain: 1,
  missing: 1,
  reread: 0.8,
  suspect: 1,
};

/** These are drawn with gaps. */
export const BROKEN: ReadonlySet<CellState> = new Set(["uncertain", "missing", "reread"]);

export type Palette = Record<CellState, string> & { unreadOther: string; laser: string; line: string; pink: string };

/** The colours of the current look. Canvas does not know CSS variables. */
export function palette(): Palette {
  const style = getComputedStyle(document.documentElement);
  // `light-dark()` is only resolved in a real property.
  const probe = document.createElement("i");
  document.body.append(probe);
  const colour = (name: string) => {
    probe.style.color = style.getPropertyValue(name);
    return getComputedStyle(probe).color;
  };
  const found = Object.fromEntries(STATES.map((state) => [state, colour(`--cell-${state}`)]));
  const result = {
    ...found,
    unreadOther: colour("--cell-unread-other"),
    laser: colour("--cyan"),
    pink: colour("--pink"),
    line: colour("--line"),
  } as Palette;
  probe.remove();
  return result;
}
