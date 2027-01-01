import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";

import type { SpotView } from "../ipc";
import { useStore } from "../store";
import { clock } from "./clock";

const step =
  "cut border border-line bg-panel px-3 py-1 [--cut:.5rem] hover:border-cyan disabled:cursor-not-allowed disabled:opacity-50";

/** What the engine knows about one place, and why it got its grade. */
export function Spot() {
  const { t } = useTranslation();
  const { result, spot, ask } = useStore();
  if (!result || result.tracks.length === 0) return null;
  // From a place without trouble or from none at all, too.
  const previous = spot?.previous ?? null;
  const next = spot ? spot.next : result.first_spot;
  return (
    <section aria-label={t("spot.title")} className="cut border border-line bg-panel p-4">
      <div className="flex flex-wrap items-center gap-3">
        <h2 className="mr-auto font-sign text-lg font-semibold">{t("spot.title")}</h2>
        {result.spots > 0 && (
          <>
            <button
              type="button"
              className={step}
              disabled={previous === null}
              onClick={() => previous !== null && void ask(previous, 0)}
            >
              {t("spot.previous")}
            </button>
            <button
              type="button"
              className={step}
              disabled={next === null}
              onClick={() => next !== null && void ask(next, 0)}
            >
              {t("spot.next")}
            </button>
          </>
        )}
      </div>
      <div role="status">
        {spot ? (
          <Details spot={spot} all={result.spots} />
        ) : (
          <p className="mt-2">{t("spot.none")}</p>
        )}
      </div>
      <p className="mt-3 text-xs text-quiet">{t("spot.hint")}</p>
    </section>
  );
}

function Details({ spot, all }: { spot: SpotView; all: number }) {
  const { t } = useTranslation();
  const sectors = spot.to - spot.from;
  const list = (group: "reason" | "note", codes: string[]) => (
    <ul>
      {codes.map((code) => (
        <li key={code}>{t(`${group}.${code}`)}</li>
      ))}
    </ul>
  );
  return (
    <>
      <p className="mt-2 font-semibold">
        {spot.number === null
          ? t("spot.calm")
          : t("spot.number", { number: spot.number, all })}
      </p>
      <dl className="mt-1 grid grid-cols-[auto_1fr] gap-x-5 text-sm tabular-nums">
        <Row name={t("spot.time")}>
          {t("repair.place", { track: spot.track, time: clock(spot.start) })}
          <span className="block text-xs text-quiet">
            {sectors === 1
              ? t("spot.sector", { from: spot.from })
              : t("spot.sectors", { from: spot.from, to: spot.to - 1 })}
          </span>
        </Row>
        <Row name={t("disc.result")}>
          <ul className="flex flex-wrap gap-x-4">
            {spot.grades.map(([state, count]) => (
              <li key={state} style={{ color: `var(--cell-${state})` }}>
                {sectors === 1 ? t(`cell.${state}`) : `${t(`cell.${state}`)}: ${count}`}
              </li>
            ))}
          </ul>
        </Row>
        <Row name={t("spot.readings")}>
          {spot.readings === null
            ? t("spot.equal")
            : spot.readings[0] === spot.readings[1]
              ? t("spot.each", { count: spot.readings[0] })
              : t("spot.between", { least: spot.readings[0], most: spot.readings[1] })}
        </Row>
        <Row name="C2">
          {spot.reported === 0 ? t("spot.silent") : t("spot.reported", { count: spot.reported })}
        </Row>
        {spot.reasons.length > 0 && (
          <Row name={t("spot.reason")}>{list("reason", spot.reasons)}</Row>
        )}
        {spot.notes.length > 0 && <Row name={t("spot.note")}>{list("note", spot.notes)}</Row>}
      </dl>
    </>
  );
}

function Row({ name, children }: { name: string; children: ReactNode }) {
  return (
    <div className="col-span-2 grid grid-cols-subgrid border-t border-line py-1.5">
      <dt className="text-quiet">{name}</dt>
      <dd>{children}</dd>
    </div>
  );
}
