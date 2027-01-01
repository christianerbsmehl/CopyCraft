import { useTranslation } from "react-i18next";

import { useStore } from "../store";
import { clock } from "./clock";

const PIPS = 16;

/** How the damaged places get enough readings, one by one. At the end the grades count. */
export function Repair() {
  const { t } = useTranslation();
  const { disc, repair, rounds, result } = useStore();
  if (!disc || !repair) return null;
  const most = Math.max(1, ...rounds);
  const points = rounds.map((open, at) => {
    const x = rounds.length > 1 ? (at / (rounds.length - 1)) * 200 : 0;
    return `${x},${46 - (open / most) * 42}`;
  });

  return (
    <section
      aria-label={t("repair.title")}
      className="cut flex flex-col gap-3 border border-line bg-panel p-4"
    >
      <h2 className="font-sign text-lg font-semibold">{t("repair.title")}</h2>
      <div className="grid grid-cols-[auto_auto_1fr] items-end gap-6">
        <p className="font-sign tabular-nums">
          <span className="block text-3xl leading-none text-alert">{repair.open}</span>
          <span className="text-xs text-quiet">{t(result ? "repair.unsure" : "repair.open")}</span>
        </p>
        <p className="font-sign tabular-nums">
          <span className="block text-3xl leading-none text-settled">
            {t("repair.of", { done: repair.done, all: repair.places })}
          </span>
          <span className="text-xs text-quiet">{t(result ? "repair.equal" : "repair.places")}</span>
        </p>
        <svg
          role="img"
          aria-label={t("repair.curve")}
          viewBox="0 0 200 48"
          preserveAspectRatio="none"
          className="h-12 w-full overflow-visible"
        >
          <line x1="0" y1="47" x2="200" y2="47" stroke="var(--line)" />
          {points.length > 1 && (
            <polyline
              points={points.join(" ")}
              fill="none"
              stroke="var(--pink)"
              strokeWidth="2"
              vectorEffect="non-scaling-stroke"
            />
          )}
        </svg>
      </div>
      <ul className="flex flex-col text-sm tabular-nums">
        {repair.latest.map((place) => {
            const track = disc.tracks.findLast((track) => track.start <= place.from);
            const done = place.open === 0;
            return (
              <li
                key={place.from}
                className="grid grid-cols-[8.5rem_1fr_auto] items-center gap-3 border-t border-line py-1.5"
              >
                <span>
                  {t("repair.place", {
                    track: track?.number ?? 1,
                    time: clock(place.from - (track?.start ?? 0)),
                  })}
                </span>
                <span
                  role="img"
                  aria-label={t("repair.passes", { count: place.pass })}
                  className="flex h-3 items-stretch gap-0.5"
                >
                  {Array.from({ length: Math.min(PIPS, place.pass) }, (_, at) => (
                    <i key={at} className={`w-1.5 ${done ? "bg-settled" : "bg-alert"}`} />
                  ))}
                  {place.pass > PIPS && (
                    <b className="self-center pl-1 text-xs font-normal text-quiet">{place.pass}</b>
                  )}
                </span>
                <span className={done ? "text-settled" : "text-alert"}>
                  {done ? t(result ? "cell.repeated" : "repair.enough") : t(result ? "repair.doubt" : "repair.left", { count: place.open })}
                </span>
              </li>
            );
        })}
      </ul>
      <p className="text-xs text-quiet">{t("repair.caution")}</p>
    </section>
  );
}
