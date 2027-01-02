import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";

import type { CellState } from "../ipc";
import { useStore } from "../store";
import { Disc } from "./Disc";
import { BROKEN, SIZE } from "./look";
import { TrueDisc } from "./TrueDisc";

const STEPS = ["prepare", "first", "second", "correct", "finish"] as const;
const STEP_OF: Record<string, (typeof STEPS)[number]> = {
  prepare: "prepare",
  structure: "prepare",
  fast_pass: "first",
  verify: "first",
  second_pass: "second",
  refine: "correct",
  verify2: "correct",
  escalate: "correct",
  repair: "correct",
  finalize: "finish",
};

/** A drive that only has to start its motor is quicker than that. */
const SLOW = 10_000;

/** Whether the drive has kept us waiting for long. Windows can block it for minutes. */
function useSlow(waiting: boolean) {
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    if (!waiting) return;
    const timer = setTimeout(() => setSlow(true), SLOW);
    return () => {
      clearTimeout(timer);
      setSlow(false);
    };
  }, [waiting]);
  return slow;
}

/** The disc with what happens to it right now. */
export function Stage() {
  const { t } = useTranslation();
  const { activity, disc, notice, progress, state: now, result, cancel, finish, finishing, real, angle, damage, showReal } =
    useStore();
  const running = activity === "ripping" || activity === "cancelling";
  const state = t(`state.${now}`);
  const share = progress ? Math.floor((100 * progress.done) / Math.max(1, progress.total)) : 0;
  const step = STEP_OF[now] ?? "prepare";
  const reread = progress?.reread;
  const left = progress?.seconds_left ?? null;
  const waiting = activity === "scanning" || activity === "loading";
  const slow = useSlow(waiting);
  const label = running ? t("picture.running", { state, share }) : t("picture.idle");

  return (
    <section
      aria-label={t("picture.idle")}
      className="stage cut flex flex-col gap-4 border border-line p-4"
    >
      <div className="relative mx-auto w-full max-w-[28rem]">
        {real ? <TrueDisc label={label} /> : <Disc label={label} />}
        <div className="pointer-events-none absolute inset-0 grid place-content-center text-center font-sign">
          {waiting && (
            <p role="status" className="max-w-28 text-sm text-quiet">
              {t(activity === "scanning" ? "drive.scanning" : "disc.loading")}
            </p>
          )}
          {running && progress && (
            <p aria-hidden="true" className="tabular-nums">
              <span className="block text-4xl leading-none font-light">
                {reread ? reread.sectors : share}
                {!reread && <span className="text-lg text-quiet"> %</span>}
              </span>
              <span className="text-xs text-quiet">
                {reread
                  ? t("repair.open")
                  : progress.speed !== null && t("rip.speed", { speed: progress.speed })}
              </span>
            </p>
          )}
        </div>
      </div>

      {slow && (
        <p role="status" className="text-sm">
          {t("drive.slow")}
        </p>
      )}

      {disc && (
        <div className="flex items-start justify-between gap-4 text-xs text-quiet">
          <p>
            {real && damage.size === 0 && t("angle.none")}
            {real && damage.size > 0 && t(angle ? "angle.found" : "angle.unknown")}
          </p>
          <button
            type="button"
            aria-pressed={real}
            className="cut shrink-0 border border-line bg-panel px-2.5 py-1 text-sm text-text [--cut:.5rem] hover:border-cyan aria-pressed:border-cyan aria-pressed:text-cyan"
            onClick={() => showReal(!real)}
          >
            {t("angle.title")}
          </button>
        </div>
      )}

      {running && (
        <div className="flex flex-col gap-3">
          <ol aria-label={t("picture.steps")} className="grid grid-cols-5 gap-1 font-sign text-xs">
            {STEPS.map((name, at) => {
              const current = STEPS.indexOf(step);
              return (
                <li
                  key={name}
                  aria-current={at === current ? "step" : undefined}
                  className={`border-t-2 pt-1 ${
                    at === current
                      ? "border-cyan font-semibold text-text"
                      : at < current
                        ? "border-cyan text-quiet"
                        : "border-line text-quiet"
                  }`}
                >
                  {t(`step.${name}`)}
                </li>
              );
            })}
          </ol>
          <div className="flex items-end justify-between gap-4">
            <div className="min-w-0 flex-1">
              <h2 className="font-sign text-lg font-semibold">{state}</h2>
              {notice && <p className="text-sm">{t(`rip.${notice}`)}</p>}
              {progress && (
                <>
                  <progress className="my-1.5 h-1.5 w-full" max={100} value={share} aria-label={state} />
                  <p className="flex flex-wrap justify-between gap-x-4 text-sm text-quiet tabular-nums">
                    <span>{reread ? t("rip.reread", { ...reread }) : `${share} %`}</span>
                    {progress.speed !== null && (
                      <span>{t("rip.speed", { speed: progress.speed })}</span>
                    )}
                  </p>
                  {reread && left !== null && !finishing && (
                    <p className="text-sm text-quiet tabular-nums">
                      {t("rip.time_left", { minutes: Math.ceil(left / 60) })}
                    </p>
                  )}
                </>
              )}
            </div>
            <button
              type="button"
              className="cut border border-alert px-4 py-1.5 font-semibold text-alert [--cut:.6rem] hover:bg-line disabled:opacity-60"
              disabled={activity === "cancelling"}
              onClick={() => void cancel()}
            >
              {t(activity === "cancelling" ? "rip.cancelling" : "rip.cancel")}
            </button>
          </div>
          {step === "correct" && (
            <div className="flex items-center justify-between gap-4 border-t border-line pt-3">
              <p id="finish-hint" className="text-xs text-quiet">
                {t("rip.finish_hint")}
              </p>
              <button
                type="button"
                aria-describedby="finish-hint"
                className="cut shrink-0 border border-cyan px-4 py-1.5 font-semibold text-cyan [--cut:.6rem] hover:bg-line disabled:opacity-60"
                disabled={finishing || activity === "cancelling"}
                onClick={() => void finish()}
              >
                {t(finishing ? "rip.finishing" : "rip.finish")}
              </button>
            </div>
          )}
        </div>
      )}
      {disc && (running || result) && <Legend done={result !== null} />}
    </section>
  );
}

function Legend({ done }: { done: boolean }) {
  const { t } = useTranslation();
  const states: CellState[] = done
    ? ["confirmed", "repeated", "uncertain", "missing"]
    : ["read", "compared", "suspect", "reread", "settled"];
  return (
    <ul aria-label={t("picture.legend")} className="flex flex-wrap gap-x-4 gap-y-1 text-xs text-quiet">
      {states.map((state) => (
        <li key={state} className="flex items-center gap-1.5">
          <svg aria-hidden="true" width="12" height="14">
            {[0, 4, 8].map((x) => {
              const tall = 14 * SIZE[state];
              const fill = `var(--cell-${state})`;
              const top = (14 - tall) / 2;
              if (!BROKEN.has(state)) {
                return <rect key={x} x={x} y={top} width="3" height={tall} fill={fill} />;
              }
              return [top, 14 - top - tall * 0.36].map((y) => (
                <rect key={`${x} ${y}`} x={x} y={y} width="3" height={tall * 0.36} fill={fill} />
              ));
            })}
          </svg>
          {t(`cell.${state}`)}
        </li>
      ))}
    </ul>
  );
}
