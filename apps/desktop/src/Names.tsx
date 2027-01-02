import { useTranslation } from "react-i18next";

import type { ReleaseView } from "./ipc";
import { useStore } from "./store";

/** Editions of the album in the drive. Which one it is, only the owner can tell for sure (R-M3). */
export function Names() {
  const { t } = useTranslation();
  const { activity, source, names, release, known, lookup, result, name, setLookup } = useStore();
  const simulated = source?.kind === "simulated";
  if (activity === "ripping" || activity === "cancelling" || result) return null;
  const found = names?.kind === "found" ? names.releases : [];
  return (
    <section aria-label={t("names.title")} className="cut border border-line bg-panel p-4">
      <h2 className="mb-2 font-sign text-lg font-semibold">{t("names.title")}</h2>
      <div role="status" className="text-sm">
        {names?.kind === "failed" && (
          <>
            <p>{t("names.failed")}</p>
            <p className="text-xs break-words text-quiet" lang="en">
              {names.detail}
            </p>
          </>
        )}
        {names?.kind === "found" &&
          (found.length === 0 ? (
            <p>{t("names.unknown")}</p>
          ) : (
            <p>{t(names.exact ? "names.exact" : "names.similar", { count: found.length })}</p>
          ))}
      </div>
      {found.length > 0 && (
        <fieldset className="mt-2 max-h-80 overflow-y-auto" tabIndex={-1}>
          <legend className="sr-only">{t("names.choose")}</legend>
          {found.map((other) => (
            <label
              key={other.id}
              className="flex items-start gap-3 border-t border-line py-2 has-checked:text-cyan"
            >
              <input
                type="radio"
                name="release"
                className="mt-1 accent-cyan"
                checked={release === other.id}
                onChange={() => name(other.id)}
              />
              <Edition release={other} />
            </label>
          ))}
          <label className="flex items-center gap-3 border-t border-line py-2">
            <input
              type="radio"
              name="release"
              className="accent-cyan"
              checked={release === null}
              onChange={() => name(null)}
            />
            {t(known ? "names.known" : "names.neither")}
          </label>
        </fieldset>
      )}
      <label className="mt-2 flex items-center gap-2">
        <input
          type="checkbox"
          className="size-4 accent-cyan"
          checked={lookup && !simulated}
          disabled={simulated}
          aria-describedby="lookup-hint"
          onChange={(event) => setLookup(event.target.checked)}
        />
        {t("names.lookup")}
      </label>
      <p id="lookup-hint" className="mt-1 text-xs text-quiet">
        {t(simulated ? "options.ctdb_simulated" : "names.lookup_hint")}
      </p>
    </section>
  );
}

function Edition({ release }: { release: ReleaseView }) {
  const { t, i18n } = useTranslation();
  const { country, labels, medium_title, remark } = release;
  const { title, artist, barcode, date, medium, media } = release.album;
  const facts = [
    country === "XW"
      ? t("names.world")
      : country === "XE"
        ? t("names.europe")
        : country && place(country, i18n.language),
    date,
    ...labels,
    barcode && t("names.barcode", { barcode }),
    (media ?? 1) > 1 && t("names.medium", { medium, media }),
    medium_title,
    remark,
  ].filter(Boolean);
  return (
    <span className="min-w-0 break-words">
      <span className="block font-semibold">{title}</span>
      {artist && <span className="block text-sm text-text">{artist}</span>}
      <span className="block text-xs text-quiet">{facts.join(" · ")}</span>
    </span>
  );
}

function place(code: string, language: string) {
  try {
    return new Intl.DisplayNames([language], { type: "region" }).of(code) ?? code;
  } catch {
    return code;
  }
}
