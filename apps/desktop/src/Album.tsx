import { useId } from "react";
import { useTranslation } from "react-i18next";

import { Cover } from "./Cover";
import type { AlbumView } from "./ipc";
import { useStore } from "./store";

type Texts = { [Key in keyof AlbumView]: AlbumView[Key] extends string ? Key : never }[keyof AlbumView];

const FIRST: Texts[] = ["artist", "title"];
const MORE: Texts[] = ["date", "genre", "performer", "composer", "label", "catalog_number", "barcode"];

const field = "w-full border border-line bg-page px-2 py-1.5";

/** Everything about the album can be changed here; the titles are in the list of tracks. */
export function Album() {
  const { t } = useTranslation();
  const { activity, disc, album, result, keepProblem, edit } = useStore();
  const comment = useId();
  if (!disc || activity === "ripping" || activity === "cancelling" || result) return null;
  const text = (key: Texts) => (
    <label key={key} className="min-w-0 text-sm text-quiet">
      {t(`album.${key}`)}
      <input
        className={`${field} text-base text-text`}
        value={album[key]}
        spellCheck={false}
        onChange={(event) => edit({ [key]: event.target.value })}
      />
    </label>
  );
  const number = (key: "medium" | "media") => (
    <label className="min-w-0 text-sm text-quiet">
      {t(`album.${key}`)}
      <input
        type="number"
        min={1}
        max={999}
        className={`${field} text-base text-text`}
        value={album[key] ?? ""}
        onChange={(event) => {
          const value = event.target.valueAsNumber;
          const fits = Number.isInteger(value) && value >= 1 && value <= 999;
          if (fits || event.target.value === "") edit({ [key]: fits ? value : null });
        }}
      />
    </label>
  );
  const grid = "grid gap-3 min-[30rem]:grid-cols-2";
  return (
    <section aria-label={t("album.panel")} className="cut border border-line bg-panel p-4">
      <h2 className="mb-2 font-sign text-lg font-semibold">{t("album.panel")}</h2>
      <Cover />
      <div className={grid}>{FIRST.map(text)}</div>
      <p className="mt-1 text-xs text-quiet">{t("album.several")}</p>
      <details className="mt-3">
        <summary className="cursor-pointer hover:text-cyan">{t("album.more")}</summary>
        <div className={`${grid} mt-2`}>
          {MORE.map(text)}
          <div className="grid grid-cols-2 gap-3">
            {number("medium")}
            {number("media")}
          </div>
        </div>
        <label htmlFor={comment} className="mt-3 block text-sm text-quiet">
          {t("album.comment")}
        </label>
        <textarea
          id={comment}
          rows={2}
          className={field}
          value={album.comment}
          onChange={(event) => edit({ comment: event.target.value })}
        />
      </details>
      {keepProblem && (
        <p role="alert" className="mt-2 text-sm text-alert">
          {t("album.not_kept", { reason: keepProblem })}
        </p>
      )}
    </section>
  );
}
