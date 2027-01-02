import { create } from "zustand";

import { codeOf } from "./disc/look";
import i18n from "./i18n";
import {
  askSpot,
  cancelRip,
  findAlbum,
  findCover,
  findNames,
  findUnfinished,
  finishRip,
  keepAlbum,
  keepCover,
  keepSettings,
  listDrives,
  planRip,
  readDisc,
  readSettings,
  startRip,
  startSource,
  takeCover,
  toProblem,
  type AlbumTrackView,
  type AlbumView,
  type AngleView,
  type CoverView,
  type DiscView,
  type DriveView,
  type EarlierChoice,
  type EffortChoice,
  type RepairChoice,
  type FormatChoice,
  type NamesView,
  type NamingView,
  type PlanView,
  type RepairView,
  type Problem,
  type RipNews,
  type RipResult,
  type Source,
  type SpotView,
  type UnfinishedView,
  type WarningView,
} from "./ipc";

type Progress = Extract<RipNews, { kind: "progress" }>;
export type Activity = "idle" | "scanning" | "loading" | "ripping" | "cancelling";

export type Look = "dark" | "light";
export type Language = "de" | "en";

/** Cell of the picture that holds the sector. */
export const cellOf = (disc: DiscView, sector: number) =>
  Math.min(disc.cells - 1, Math.max(0, Math.floor((sector * disc.cells) / disc.sectors)));

interface Store {
  look: Look;
  language: Language;
  /** The disc with real angles instead of the simple picture. */
  real: boolean;
  activity: Activity;
  /** `null`: nobody looked yet. */
  drives: DriveView[] | null;
  source: Source | null;
  disc: DiscView | null;
  /** Ask MusicBrainz and the Cover Art Archive about real discs. */
  lookup: boolean;
  /** `null`: not asked yet. */
  names: NamesView | null;
  /** The chosen edition. `null`: what the owner typed. */
  release: string | null;
  album: AlbumView;
  /** Albums of the editions that are not chosen, with what was changed about them. */
  drafts: Map<string | null, AlbumView>;
  /** The album comes from an earlier time. */
  known: boolean;
  /** Why the album could not be kept. */
  keepProblem: string | null;
  /** `null`: nobody knows yet. */
  cover: CoverView | null;
  /** Why the last picture was not taken. */
  coverProblem: Problem | null;
  /** Why the library does not know what the owner said about the picture. */
  coverNotKept: string | null;
  /** A file hovers over the window. */
  dropping: boolean;
  picked: number[];
  folder: string;
  /** How files are called. `null`: not read yet. */
  naming: NamingView | null;
  /** The way it was before anybody changed it. */
  usual: NamingView | null;
  placeholders: string[];
  /** Why folder or scheme could not be kept. */
  settingsProblem: string | null;
  /** The files that a rip would write. */
  plan: PlanView | null;
  format: FormatChoice;
  effort: EffortChoice;
  /** Compare with the database CTDB. */
  ctdb: boolean;
  repairOrder: RepairChoice;
  /** An interrupted rip in `folder`. */
  unfinished: UnfinishedView | null;
  notice: "measuring" | "not_measurable" | null;
  progress: Progress | null;
  /** Codes of `STATES`. Changed in place; `map` counts the changes. */
  cells: Uint8Array;
  map: number;
  /** Rereading was ended by hand. */
  finishing: boolean;
  /** `state` of the engine. */
  state: string;
  /** Codes of single damaged sectors. Changed in place like `cells`. */
  damage: Map<number, number>;
  /** Where they are on the disc, if that could be found out. */
  angle: AngleView | null;
  repair: RepairView | null;
  /** Sectors left after each round. */
  rounds: number[];
  warnings: WarningView[];
  result: RipResult | null;
  /** The place whose details are shown after a rip. */
  spot: SpotView | null;
  problem: Problem | null;

  show: (look: Look) => void;
  showReal: (real: boolean) => void;
  speak: (language: Language) => void;
  begin: () => Promise<void>;
  scan: () => Promise<void>;
  choose: (source: Source) => Promise<void>;
  pick: (tracks: number[]) => void;
  name: (release: string | null) => void;
  edit: (change: Partial<AlbumView>) => void;
  editTracks: (numbers: number[], change: Partial<AlbumTrackView>) => void;
  /** Asks what the disc is called. Nobody has to wait for it. */
  lookForNames: () => Promise<void>;
  askNames: () => Promise<void>;
  setLookup: (lookup: boolean) => void;
  lookForCover: () => Promise<void>;
  /** The owner's picture. */
  takeCover: (file: Blob) => Promise<void>;
  removeCover: () => Promise<void>;
  /** Back to the picture of the edition. */
  forgetCover: () => Promise<void>;
  drop: (dropping: boolean) => void;
  set: (options: Partial<Pick<Store, "folder" | "format" | "effort" | "ctdb" | "repairOrder">>) => void;
  setNaming: (naming: NamingView) => void;
  planFiles: () => Promise<void>;
  /** Looks for an interrupted rip in the folder. */
  lookForUnfinished: () => Promise<void>;
  rip: (earlier?: EarlierChoice) => Promise<void>;
  cancel: () => Promise<void>;
  finish: () => Promise<void>;
  /** Shows trouble at most `within` sectors away, or else the sector itself. */
  ask: (sector: number, within: number) => Promise<void>;
  back: () => void;
}

/** A fresh picture; the arrays must not be shared. */
const nothingRead = (disc: DiscView | null) => ({
  notice: null,
  progress: null,
  warnings: [],
  result: null,
  spot: null,
  problem: null,
  cells: new Uint8Array(disc?.cells ?? 0),
  map: 0,
  finishing: false,
  state: "prepare",
  damage: new Map<number, number>(),
  angle: null,
  repair: null,
  rounds: [],
});

const saved = localStorage.getItem("look") === "light" ? "light" : "dark";
document.documentElement.dataset.look = saved;

/** Sectors left, one entry per round. */
function count(rounds: number[], reread: Progress["reread"]) {
  if (!reread || rounds[reread.round - 1] === reread.sectors) return rounds;
  // Later remedies count their rounds from the start again.
  const next = rounds.slice(0, Math.max(reread.round, rounds.length));
  next[Math.max(reread.round, rounds.length) - 1] = reread.sectors;
  return Array.from(next, (value, at) => value ?? next[at + 1] ?? reread.sectors);
}

const TEXTS = {
  title: "",
  artist: "",
  artists: [],
  performer: "",
  composer: "",
  date: "",
  genre: "",
  label: "",
  catalog_number: "",
  barcode: "",
  comment: "",
  medium: null,
  media: null,
  release_id: null,
};

/** With exactly the tracks of the disc. */
function fit(disc: DiscView | null, album: Omit<AlbumView, "tracks"> & Partial<AlbumView> = TEXTS): AlbumView {
  const audio = disc?.tracks.filter((track) => track.audio) ?? [];
  const tracks = audio.map(
    ({ number }) =>
      album.tracks?.find((track) => track.number === number) ?? {
        number,
        title: "",
        artist: "",
        artists: [],
        composer: "",
      },
  );
  return { ...album, tracks };
}

const unnamed = (disc: DiscView | null) => ({
  names: null,
  release: null,
  album: fit(disc),
  drafts: new Map<string | null, AlbumView>(),
  known: false,
  keepProblem: null,
  cover: null,
  coverProblem: null,
  coverNotKept: null,
});

/** Whether the details of the disc can be changed now. */
export const editable = ({ activity, disc, result }: Store) =>
  activity === "idle" && disc !== null && result === null;

/** No FLAC file can hold more. */
const LARGEST_PICTURE = 16_000_000;

/** Writing waits for a short pause in typing. */
let unkept: { source: Source; album: AlbumView; timer: number } | null = null;

async function keep() {
  if (!unkept) return;
  const { source, album, timer } = unkept;
  clearTimeout(timer);
  unkept = null;
  const keepProblem = await keepAlbum(source, album).catch((error: unknown) => toProblem(error).detail);
  if (useStore.getState().source === source) useStore.setState({ keepProblem });
}

function keepSoon({ source, album }: Store) {
  if (!source) return;
  if (unkept) clearTimeout(unkept.timer);
  unkept = { source, album, timer: window.setTimeout(() => void keep(), 300) };
}

/** Offers the folder of the last rip again if it was interrupted and this is its disc. */
async function remember(get: () => Store, set: (state: Partial<Store>) => void) {
  const folder = localStorage.getItem("unfinished");
  const before = get().folder;
  if (folder === null) return;
  const found = await findUnfinished(folder);
  if (found?.state === "ready" && get().folder === before) set({ folder, unfinished: found });
}

/** Writing waits for a short pause in typing. */
let namingTimer = 0;

export const useStore = create<Store>()((set, get) => ({
  activity: "idle",
  drives: null,
  source: null,
  disc: null,
  ...unnamed(null),
  dropping: false,
  picked: [],
  folder: "",
  naming: null,
  usual: null,
  placeholders: [],
  settingsProblem: null,
  plan: null,
  unfinished: null,
  format: "flac",
  effort: "thorough",
  lookup: localStorage.getItem("lookup") !== "off",
  ctdb: localStorage.getItem("ctdb") !== "off",
  repairOrder: localStorage.getItem("repair") === "last" ? "last" : "first",
  look: saved,
  real: localStorage.getItem("picture") === "real",
  language: i18n.language === "de" ? "de" : "en",
  ...nothingRead(null),

  show: (look) => {
    localStorage.setItem("look", look);
    document.documentElement.dataset.look = look;
    set({ look });
  },

  showReal: (real) => {
    localStorage.setItem("picture", real ? "real" : "simple");
    set({ real });
  },

  speak: (language) => {
    localStorage.setItem("language", language);
    document.documentElement.lang = language;
    void i18n.changeLanguage(language);
    set({ language });
  },

  begin: async () => {
    try {
      const { folder, ...settings } = await readSettings();
      set({ ...settings, folder: folder ?? "" });
      const source = await startSource();
      // Next to a simulated drive the real ones are left alone until somebody asks for them.
      await (source ? get().choose(source) : get().scan());
    } catch (error) {
      set({ problem: toProblem(error) });
    }
  },

  scan: async () => {
    if (get().activity !== "idle") return;
    set({ activity: "scanning", problem: null });
    try {
      const drives = await listDrives();
      set({ drives, activity: "idle" });
      const usable = drives.filter((drive) => drive.name !== null);
      const only = usable.length === 1 ? usable[0] : undefined;
      if (only && get().source === null) await get().choose(only.source);
    } catch (error) {
      set({ activity: "idle", problem: toProblem(error) });
    }
  },

  choose: async (source) => {
    if (get().activity !== "idle") return;
    set({ activity: "loading", source, disc: null, picked: [], ...unnamed(null), ...nothingRead(null) });
    try {
      // Before the program forgets the disc it belongs to.
      await keep();
      const disc = await readDisc(source);
      const picked = disc.tracks.filter((track) => track.audio).map((track) => track.number);
      set({ activity: "idle", disc, picked, album: fit(disc), cells: new Uint8Array(disc.cells) });
      void get().lookForNames();
      await remember(get, set);
    } catch (error) {
      set({ activity: "idle", problem: toProblem(error) });
    }
  },

  pick: (picked) => set({ picked }),

  name: (release) => {
    const { disc, names, album, drafts, release: last } = get();
    if (release === last) return;
    const found = names?.kind === "found" ? names.releases : [];
    drafts.set(last, album);
    const edition = found.find((other) => other.id === release)?.album;
    set({ release, album: drafts.get(release) ?? fit(disc, edition) });
    keepSoon(get());
  },

  edit: (change) => {
    set(({ album }) => ({ album: { ...album, ...change } }));
    keepSoon(get());
  },

  editTracks: (numbers, change) => {
    const changed = (track: AlbumTrackView) =>
      numbers.includes(track.number) ? { ...track, ...change } : track;
    set(({ album }) => ({ album: { ...album, tracks: album.tracks.map(changed) } }));
    keepSoon(get());
  },

  lookForNames: async () => {
    const { source, disc, album: blank } = get();
    if (!source || !disc) return;
    // What the owner said comes before every other source.
    const earlier = await findAlbum(source);
    if (get().disc !== disc) return;
    if (earlier && get().album === blank) set({ album: fit(disc, earlier), known: true });
    await get().askNames();
  },

  askNames: async () => {
    const { source, disc, lookup } = get();
    if (!source || !disc) return;
    const names = await findNames(source, lookup);
    // There may be another disc by now.
    if (get().disc !== disc) return;
    // Only one edition of exactly this disc: nothing to decide.
    const only = names.kind === "found" && names.exact && names.releases.length === 1;
    set({ names });
    const blank = get().album;
    const untouched = JSON.stringify(blank) === JSON.stringify(fit(disc));
    if (only && untouched) {
      const { id, album } = names.releases[0]!;
      get().drafts.set(null, blank);
      set({ release: id, album: fit(disc, album) });
    }
  },

  lookForCover: async () => {
    const { source, disc, album, cover, lookup } = get();
    if (!source || !disc || cover?.own) return;
    const release = album.release_id;
    set({ cover: null });
    const found = await findCover(source, release, lookup).catch((error: unknown) => ({
      own: false,
      picture: null,
      problem: toProblem(error).detail,
    }));
    // There may be another disc, edition or picture by now.
    const now = get();
    if (now.disc === disc && now.album.release_id === release && !now.cover?.own) set({ cover: found });
  },

  takeCover: async (file) => {
    const { source, disc } = get();
    if (!source || !editable(get())) return;
    set({ coverProblem: null });
    try {
      if (file.size > LARGEST_PICTURE) throw { code: "picture_too_large", detail: "" } satisfies Problem;
      const picture = await takeCover(new Uint8Array(await file.arrayBuffer()));
      if (get().disc !== disc) return;
      set({ cover: { own: true, picture, problem: null } });
      const coverNotKept = await keepCover(source, { kind: "picture", id: picture.id });
      if (get().disc === disc) set({ coverNotKept });
    } catch (error) {
      if (get().disc === disc) set({ coverProblem: toProblem(error) });
    }
  },

  removeCover: async () => {
    const { source, disc } = get();
    if (!source) return;
    set({ cover: { own: true, picture: null, problem: null }, coverProblem: null });
    const coverNotKept = await keepCover(source, { kind: "nothing" });
    if (get().disc === disc) set({ coverNotKept });
  },

  forgetCover: async () => {
    const { source, disc } = get();
    if (!source) return;
    const coverNotKept = await keepCover(source, { kind: "found" });
    if (get().disc !== disc) return;
    set({ cover: null, coverProblem: null, coverNotKept });
    await get().lookForCover();
  },

  drop: (dropping) => set({ dropping }),

  setLookup: (lookup) => {
    localStorage.setItem("lookup", lookup ? "on" : "off");
    set({ lookup });
    // What was found stays. Only what nobody asked for yet is made up for.
    if (!lookup) return;
    const { names, cover } = get();
    if (names?.kind === "off") void get().askNames();
    if (!cover?.picture) void get().lookForCover();
  },

  set: (options) => {
    if (options.ctdb !== undefined) localStorage.setItem("ctdb", options.ctdb ? "on" : "off");
    if (options.repairOrder) localStorage.setItem("repair", options.repairOrder);
    set(options);
  },

  setNaming: (naming) => {
    set({ naming });
    clearTimeout(namingTimer);
    namingTimer = window.setTimeout(async () => {
      const settingsProblem = await keepSettings(null, naming).catch((error) => toProblem(error).detail);
      set({ settingsProblem });
    }, 300);
  },

  planFiles: async () => {
    const { disc, folder, album, naming, format } = get();
    if (!disc || !naming) return set({ plan: null });
    const plan = await planRip(folder, album, naming, format);
    const now = get();
    // Somebody may have typed on meanwhile.
    const same = now.disc === disc && now.folder === folder && now.album === album;
    if (same && now.naming === naming && now.format === format) set({ plan });
  },

  lookForUnfinished: async () => {
    const { folder, disc } = get();
    const found = disc && folder.trim() !== "" ? await findUnfinished(folder) : null;
    // Somebody may have typed on meanwhile.
    if (get().folder === folder && get().disc === disc) set({ unfinished: found });
  },

  rip: async (earlier = "refuse") => {
    const { activity, source, disc, folder, format, effort, ctdb, repairOrder, unfinished } = get();
    const { album, naming } = get();
    const cover = get().cover?.picture?.id ?? null;
    if (activity !== "idle" || source === null || naming === null) return;
    // An interrupted rip goes on with its own tracks.
    const picked = earlier === "resume" && unfinished ? unfinished.tracks : get().picked;
    set({ activity: "ripping", picked, unfinished: null, ...nothingRead(disc) });
    localStorage.setItem("unfinished", folder);
    const news = (item: RipNews) => {
      switch (item.kind) {
        case "progress":
          return set((state) => ({
            progress: item,
            state: item.state,
            notice: null,
            rounds: count(state.rounds, item.reread),
          }));
        case "map":
          return set((state) => {
            for (const [cell, now] of item.cells) state.cells[cell] = codeOf(now);
            for (const [sector, now] of item.damage) state.damage.set(sector, codeOf(now));
            return { map: state.map + 1, repair: item.repair ?? state.repair };
          });
        case "angle":
          return set({ angle: item.angle });
        case "state":
          return set({ state: item.state, progress: null });
        case "warning":
          return set((state) => ({ warnings: [...state.warnings, item.warning] }));
        default:
          return set({ notice: item.kind });
      }
    };
    try {
      const tracks = [...picked].sort((a, b) => a - b);
      const repair = repairOrder;
      const request = { source, tracks, folder, format, effort, ctdb, repair, earlier, album, cover, naming };
      const kept = keepSettings(folder, null).catch((error) => toProblem(error).detail);
      set({ settingsProblem: await kept });
      const result = await startRip(request, news);
      if (!result.unfinished) localStorage.removeItem("unfinished");
      set({ activity: "idle", progress: null, notice: null, result });
      if (result.first_spot !== null) await get().ask(result.first_spot, 0);
    } catch (error) {
      set({ activity: "idle", progress: null, notice: null, problem: toProblem(error) });
    }
  },

  cancel: async () => {
    if (get().activity !== "ripping") return;
    set({ activity: "cancelling" });
    await cancelRip();
  },

  finish: async () => {
    if (get().activity !== "ripping" || get().finishing) return;
    set({ finishing: true });
    await finishRip();
  },

  ask: async (sector, within) => {
    const { result } = get();
    const spot = await askSpot(sector, within);
    if (spot && result && get().result === result) set({ spot });
  },

  back: () => {
    set((state) => nothingRead(state.disc));
    void get().lookForUnfinished();
  },
}));

useStore.subscribe((now, before) => {
  const other = now.disc !== before.disc || now.album.release_id !== before.album.release_id;
  if (other) void now.lookForCover();
});
