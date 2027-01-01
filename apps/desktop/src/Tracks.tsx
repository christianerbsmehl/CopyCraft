import { useEffect, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";

import { Band } from "./disc/Band";
import { clock } from "./disc/clock";
import type { AlbumTrackView, TrackResult, TrackView } from "./ipc";
import { useStore } from "./store";

const FIELDS = ["title", "artist", "composer"] as const;
type Field = (typeof FIELDS)[number];

const button =
  "cut border border-line bg-panel px-3 py-1.5 [--cut:.5rem] hover:border-cyan disabled:cursor-not-allowed disabled:opacity-50";
const input = "w-full min-w-0 border border-line bg-page px-2 py-1 placeholder:text-quiet";

export function Tracks() {
  const { t } = useTranslation();
  const { activity, disc, album, picked, result, pick } = useStore();
  const [asked, setAsked] = useState(false);
  const various = album.tracks.some((track) => track.artist || track.composer);
  // The fields must not go away while somebody empties the last one.
  useEffect(() => {
    if (various) setAsked(true);
  }, [various]);
  if (!disc) return null;
  const audio = disc.tracks.filter((track) => track.audio).map((track) => track.number);
  const locked = activity !== "idle" || result !== null;
  const named = !locked || album.tracks.some((track) => track.title || track.artist);
  return (
    <section aria-label={t("disc.title")} className="cut border border-line bg-panel p-4">
      <div className="mb-2 flex flex-wrap items-center gap-3">
        <h2 className="mr-auto font-sign text-lg font-semibold">{t("disc.title")}</h2>
        {!locked && (
          <>
            {!various && (
              <label className="flex items-center gap-2 text-sm">
                <input
                  type="checkbox"
                  className="accent-cyan"
                  checked={asked}
                  onChange={(event) => setAsked(event.target.checked)}
                />
                {t("disc.people")}
              </label>
            )}
            <button
              type="button"
              className={`${button} text-sm`}
              onClick={() => pick(audio.filter((number) => !picked.includes(number)))}
            >
              {t("disc.invert")}
            </button>
          </>
        )}
      </div>
      <table className="w-full table-fixed text-left tabular-nums">
        <thead className="text-sm text-quiet">
          <tr>
            <th className="w-8 py-1">
              <input
                type="checkbox"
                aria-label={t("disc.all")}
                disabled={locked}
                checked={picked.length === audio.length}
                onChange={(event) => pick(event.target.checked ? audio : [])}
              />
            </th>
            <th className={!named ? "w-16" : result ? "w-1/4" : "w-1/2"}>{t("disc.track")}</th>
            <th className="w-16">{t("disc.length")}</th>
            <th>{t("disc.picture")}</th>
            {result && <th className="w-1/4 pl-4">{t("disc.result")}</th>}
          </tr>
        </thead>
        <tbody>
          {disc.tracks.map((track) => (
            <Row
              key={track.number}
              track={track}
              names={album.tracks.find((other) => other.number === track.number)}
              result={result?.tracks.find((other) => other.number === track.number)}
              checked={picked.includes(track.number)}
              locked={locked}
              people={asked || various}
              toggle={(on) =>
                pick(on ? [...picked, track.number] : picked.filter((n) => n !== track.number))
              }
            />
          ))}
        </tbody>
      </table>
      {!locked && <Several />}
    </section>
  );
}

/** Up and down lead to the same field of the next track, F2 from anywhere in a row to its title. */
function walk(event: KeyboardEvent<HTMLTableRowElement>) {
  const row = event.currentTarget;
  const at = event.target as HTMLElement;
  const find = (row: Element | null, field: string | undefined) =>
    row?.querySelector<HTMLInputElement>(`[data-field="${field ?? ""}"]`);
  let to: HTMLInputElement | null | undefined;
  if (event.key === "F2") to = find(row, "title");
  else if (at.dataset.field === undefined || event.nativeEvent.isComposing) return;
  else if (event.key === "ArrowDown" || event.key === "Enter")
    to = find(row.nextElementSibling, at.dataset.field);
  else if (event.key === "ArrowUp") to = find(row.previousElementSibling, at.dataset.field);
  if (!to) return;
  event.preventDefault();
  to.focus();
  to.select();
}

interface RowProps {
  track: TrackView;
  names: AlbumTrackView | undefined;
  result: TrackResult | undefined;
  checked: boolean;
  locked: boolean;
  people: boolean;
  toggle: (on: boolean) => void;
}

const CELL_OF = {
  confirmed: "confirmed",
  confirmed_after_repair: "confirmed",
  unverified: "repeated",
  uncertain: "uncertain",
  incomplete: "missing",
} as const;

function Row({ track, names, result, checked, locked, people, toggle }: RowProps) {
  const { t } = useTranslation();
  const { number } = track;
  return (
    <tr className="border-t border-line align-top" onKeyDown={walk}>
      <td className="py-1.5">
        {track.audio && (
          <input
            type="checkbox"
            aria-label={t("disc.pick", { number })}
            disabled={locked}
            checked={checked}
            onChange={(event) => toggle(event.target.checked)}
          />
        )}
      </td>
      <td className="py-1.5 pr-3 [overflow-wrap:anywhere]">
        {locked || !track.audio || !names ? (
          <>
            {number}
            {names?.title && <span className="pl-2">{names.title}</span>}
            {names?.artist && <span className="block text-xs text-quiet">{names.artist}</span>}
          </>
        ) : (
          <div className="flex gap-2">
            <span className="w-5 shrink-0 py-1 text-right">{number}</span>
            <Inputs names={names} people={people} />
          </div>
        )}
      </td>
      <td className="py-1.5">{clock(track.sectors)}</td>
      <td className="py-1.5">{track.audio ? <Band track={track} /> : t("disc.data")}</td>
      {result && (
        <td className="py-1.5 pl-4">
          <span style={{ color: `var(--cell-${CELL_OF[result.status]})` }}>
            {t(`status.${result.status}`)}
          </span>
          {result.equal_rips !== null && (
            <span className="block text-xs">{t("options.equal", { count: result.equal_rips })}</span>
          )}
          {result.contradicted && <span className="block text-xs">{t("options.other")}</span>}
          <span className="block text-xs text-quiet">CRC {result.crc32}</span>
          {result.problem && (
            <p className="text-sm text-alert">{t("ending.no_file", { reason: result.problem })}</p>
          )}
        </td>
      )}
    </tr>
  );
}

function Inputs({ names, people }: { names: AlbumTrackView; people: boolean }) {
  const { t } = useTranslation();
  const { album, editTracks } = useStore();
  const { number } = names;
  const inherited = { title: "", artist: album.artist, composer: album.composer };
  return (
    <div className="flex min-w-0 flex-1 flex-col gap-1">
      {FIELDS.slice(0, people ? 3 : 1).map((field) => (
        <input
          key={field}
          data-field={field}
          className={`${input} ${field === "title" ? "" : "text-sm"}`}
          aria-label={t(`disc.${field}_of`, { number })}
          // An empty field takes the one of the album.
          placeholder={inherited[field] || t(`album.${field}`)}
          value={names[field]}
          spellCheck={false}
          onChange={(event) => editTracks([number], { [field]: event.target.value })}
        />
      ))}
    </div>
  );
}

/** Changes one field of all ticked tracks at once. */
function Several() {
  const { t } = useTranslation();
  const { picked, editTracks } = useStore();
  const [field, setField] = useState<Field>("artist");
  const [value, setValue] = useState("");
  return (
    <form
      className="mt-3 flex flex-wrap items-end gap-3 border-t border-line pt-3 text-sm"
      onSubmit={(event) => {
        event.preventDefault();
        editTracks(picked, { [field]: value });
      }}
    >
      <label>
        {t("disc.several")}
        <select
          className={`${input} block`}
          value={field}
          onChange={(event) => setField(event.target.value as Field)}
        >
          {FIELDS.map((field) => (
            <option key={field} value={field}>
              {t(`album.${field}`)}
            </option>
          ))}
        </select>
      </label>
      <label className="min-w-32 flex-1">
        {t("disc.value")}
        <input
          className={input}
          value={value}
          spellCheck={false}
          onChange={(event) => setValue(event.target.value)}
        />
      </label>
      <button type="submit" className={button} disabled={picked.length === 0}>
        {t("disc.apply", { count: picked.length })}
      </button>
    </form>
  );
}
