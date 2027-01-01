// The commands of the app. Their types come from Rust: `cargo test -p copycraft-app`.
import { Channel, invoke } from "@tauri-apps/api/core";

import type {
  CoverChoice,
  CoverView,
  PictureView,
  DiscView,
  AlbumView,
  DriveView,
  FormatChoice,
  NamesView,
  NamingView,
  PlanView,
  Problem,
  RipNews,
  RipRequest,
  RipResult,
  SettingsView,
  Source,
  SpotView,
  UnfinishedView,
} from "./bindings/ipc";

export type * from "./bindings/ipc";

export const startSource = () => invoke<Source | null>("start_source");
export const listDrives = () => invoke<DriveView[]>("drives");
export const readDisc = (source: Source) => invoke<DiscView>("disc", { source });
/** The interrupted rip in a folder, if there is one. */
export const findUnfinished = (folder: string) =>
  invoke<UnfinishedView | null>("unfinished", { folder });
/** What the disc in the window is called. Without `online` no service is asked. */
export const findNames = (source: Source, online: boolean) =>
  invoke<NamesView>("names", { source, online });
/** The album of the disc in the window as the owner left it. */
export const findAlbum = (source: Source) => invoke<AlbumView | null>("album", { source });
/** Answers why it could not be kept. */
export const keepAlbum = (source: Source, album: AlbumView) =>
  invoke<string | null>("keep_album", { source, album });
/** The front of the disc in the window: the owner's picture, otherwise that of the edition. */
export const findCover = (source: Source, release: string | null, online: boolean) =>
  invoke<CoverView>("cover", { source, release, online });
export const takeCover = (bytes: Uint8Array) => invoke<PictureView>("take_cover", bytes);
/** Answers why it could not be kept. */
export const keepCover = (source: Source, choice: CoverChoice) =>
  invoke<string | null>("keep_cover", { source, choice });
export const readSettings = () => invoke<SettingsView>("settings");
/** Answers why they could not be kept. What is `null` stays as it was. */
export const keepSettings = (folder: string | null, naming: NamingView | null) =>
  invoke<string | null>("keep_settings", { folder, naming });
/** What the files would be called. `null`: there is no disc. */
export const planRip = (folder: string, album: AlbumView, naming: NamingView, format: FormatChoice) =>
  invoke<PlanView | null>("plan", { folder, album, naming, format });
export const cancelRip = () => invoke<void>("cancel");
/** No more rereading: save what there is. */
export const finishRip = () => invoke<void>("finish");

/** The last rip about a sector, or about trouble at most `within` sectors away from it. */
export const askSpot = (sector: number, within: number) =>
  invoke<SpotView | null>("spot", { sector, within });

export function startRip(request: RipRequest, onNews: (news: RipNews) => void) {
  const news = new Channel<RipNews>();
  news.onmessage = onNews;
  return invoke<RipResult>("rip", { request, news });
}

/** Commands fail with a `Problem`; anything else comes from the app itself. */
export function toProblem(error: unknown): Problem {
  if (typeof error === "object" && error !== null && "code" in error && "detail" in error) {
    return error as Problem;
  }
  return { code: "internal", detail: String(error) };
}
