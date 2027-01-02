import { open } from "@tauri-apps/plugin-dialog";
import { useEffect, type ReactNode } from "react";
import { useTranslation } from "react-i18next";

import { Album } from "./Album";
import { useDrop } from "./Cover";
import { Repair } from "./disc/Repair";
import { Spot } from "./disc/Spot";
import { Stage } from "./disc/Stage";
import { Files } from "./Files";
import type { DriveView, Problem, Source, UnfinishedView } from "./ipc";
import { Names } from "./Names";
import { useStore } from "./store";
import { Tracks } from "./Tracks";

const button =
  "cut border border-line bg-panel px-3 py-1.5 [--cut:.5rem] hover:border-cyan disabled:cursor-not-allowed disabled:opacity-50";
const primary =
  "cut bg-accent px-5 py-2 font-sign text-lg font-bold text-on-accent [--cut:.8rem] hover:bg-text hover:text-page disabled:cursor-not-allowed disabled:opacity-50";
const field = "w-full border border-line bg-page px-2 py-1.5 disabled:opacity-50";

export function App() {
  const { t } = useTranslation();
  const begin = useStore((state) => state.begin);
  const busy = useStore((state) => state.activity !== "idle");
  const problem = useStore((state) => state.problem);
  const { look, language, show, speak } = useStore();
  useEffect(() => void begin(), [begin]);
  useDrop();
  return (
    <main className="mx-auto flex max-w-[80rem] flex-col gap-4 p-4" aria-busy={busy}>
      <header className="flex flex-wrap items-center gap-x-6 gap-y-3">
        <h1 className="wordmark font-sign text-2xl font-bold">CopyCraft</h1>
        <DriveBar />
        <div className="flex gap-2">
          <select
            aria-label={t("look.language")}
            className="cut border border-line bg-panel px-2 py-1.5 [--cut:.5rem]"
            value={language}
            onChange={(event) => speak(event.target.value === "de" ? "de" : "en")}
          >
            <option value="de">Deutsch</option>
            <option value="en">English</option>
          </select>
          <button
            type="button"
            className={button}
            aria-label={t("look.switch", { now: t(`look.${look}`) })}
            onClick={() => show(look === "dark" ? "light" : "dark")}
          >
            {t(`look.${look}`)}
          </button>
        </div>
      </header>
      {problem && <ProblemNote problem={problem} />}
      <div className="grid items-start gap-4 min-[56rem]:grid-cols-[minmax(0,5fr)_minmax(0,6fr)]">
        <Stage />
        <div className="flex min-w-0 flex-col gap-4">
          <ResultPanel />
          <Spot />
          <Repair />
          <Names />
          <Album />
          <Tracks />
          <OutputPanel />
        </div>
      </div>
    </main>
  );
}

interface PanelProps {
  title: string;
  className?: string;
  children: ReactNode;
}

function Panel({ title, className = "", children }: PanelProps) {
  return (
    <section aria-label={title} className="cut border border-line bg-panel p-4">
      <h2 className={`mb-2 font-sign text-lg font-semibold ${className}`}>{title}</h2>
      {children}
    </section>
  );
}

function ProblemNote({ problem }: { problem: Problem }) {
  const { t } = useTranslation();
  return (
    <div role="alert" className="cut border border-alert bg-panel p-4">
      <p className="font-semibold text-alert">{t(`problem.${problem.code}`)}</p>
      <p className="mt-1 text-sm break-words text-quiet" lang="en">
        {problem.detail}
      </p>
    </div>
  );
}

const fileName = (path: string) => path.split(/[\\/]/).pop() ?? path;
const sourceKey = (source: Source) => JSON.stringify(source);

function DriveBar() {
  const { t } = useTranslation();
  const { drives, source, activity, scan, choose } = useStore();
  const busy = activity !== "idle";
  const simulated: DriveView[] =
    source?.kind === "simulated" ? [{ source, name: fileName(source.path), problem: null }] : [];
  const all = [...(drives ?? []), ...simulated];

  const label = ({ source, name }: DriveView) => {
    if (source.kind === "simulated") return t("drive.simulated", { name });
    return name ? `${source.letter}: ${name}` : t("drive.unusable", { letter: source.letter });
  };
  const simulate = async () => {
    const filters = [{ name: t("drive.filter"), extensions: ["toml"] }];
    const path = await open({ filters });
    if (typeof path === "string") await choose({ kind: "simulated", path });
  };

  return (
      <div className="flex min-w-0 flex-1 flex-wrap items-center gap-2">
        <select
          aria-label={t("drive.choose")}
          className={`${field} min-w-0 flex-1 basis-56`}
          disabled={busy || all.length === 0}
          value={source ? sourceKey(source) : ""}
          onChange={(event) => {
            const drive = all.find((drive) => sourceKey(drive.source) === event.target.value);
            if (drive) void choose(drive.source);
          }}
        >
          {source === null && <option value="">{drives?.length === 0 ? t("drive.none") : ""}</option>}
          {all.map((drive) => (
            <option key={sourceKey(drive.source)} value={sourceKey(drive.source)}>
              {label(drive)}
            </option>
          ))}
        </select>
        <button type="button" className={button} disabled={busy} onClick={() => void scan()}>
          {t("drive.scan")}
        </button>
        <button type="button" className={button} disabled={busy} onClick={() => void simulate()}>
          {t("drive.simulate")}
        </button>
      </div>
  );
}

function ResultPanel() {
  const { t } = useTranslation();
  const { warnings, result, back } = useStore();
  if (!result && warnings.length === 0) return null;
  return (
    <Panel
      title={result ? t(`ending.${result.ending}`) : t("rip.warnings")}
      className={result ? "ignite" : ""}
    >
      {result && (
        <div className="flex flex-col gap-2 break-words">
          {result.unreadable ? (
            <p>{t("ending.unreadable")}</p>
          ) : (
            result.failure && <p lang="en">{result.failure}</p>
          )}
          {result.unfinished && <p>{t("unfinished.kept")}</p>}
          {result.log && <p className="text-sm">{t("ending.log", { path: result.log })}</p>}
          {result.log_problem && <p>{t("ending.no_log", { reason: result.log_problem })}</p>}
          {result.library_problem && (
            <p>{t("ending.not_remembered", { reason: result.library_problem })}</p>
          )}
          {result.cover_problem && <p>{t("ending.no_cover", { reason: result.cover_problem })}</p>}
          <button type="button" className={`${primary} self-start`} onClick={back}>
            {t("rip.again")}
          </button>
        </div>
      )}
      {warnings.length > 0 && (
        <ul className="mt-2 list-disc pl-5 text-sm text-quiet">
          {warnings.map((warning, index) => (
            <li key={index}>{t(`warning.${warning.code}`, warning.values)}</li>
          ))}
        </ul>
      )}
    </Panel>
  );
}

function UnfinishedNote({ found }: { found: UnfinishedView }) {
  const { t, i18n } = useTranslation();
  const { activity, picked, rip } = useStore();
  const busy = activity !== "idle";
  const when =
    found.saved_at === null
      ? ""
      : new Date(found.saved_at * 1000).toLocaleString(i18n.language, {
          dateStyle: "medium",
          timeStyle: "short",
        });
  return (
    <div role="status" className="flex flex-col gap-2 border-t border-line pt-4">
      <p className="font-semibold">{t(`unfinished.${found.state}`)}</p>
      {found.state === "ready" && (
        <>
          <p className="text-sm">
            {t("unfinished.progress", { when, read: found.read, confirmed: found.confirmed })}
          </p>
          <p className="text-xs text-quiet">{t("unfinished.hint")}</p>
        </>
      )}
      {found.state !== "other_disc" && (
        <div className="flex flex-wrap justify-end gap-3">
          <button
            type="button"
            className={button}
            disabled={busy || picked.length === 0}
            onClick={() => void rip("discard")}
          >
            {t("unfinished.discard")}
          </button>
          {found.state === "ready" && (
            <button
              type="button"
              className={primary}
              disabled={busy}
              onClick={() => void rip("resume")}
            >
              {t("unfinished.resume")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}

function OutputPanel() {
  const { t } = useTranslation();
  const { activity, source, disc, picked, folder, format, effort, ctdb, result } = useStore();
  const schemeProblem = useStore((state) => state.plan?.problem != null);
  const { repairOrder, unfinished, set, lookForUnfinished, rip } = useStore();
  const simulated = source?.kind === "simulated";
  const idle = activity === "idle" && !result;
  useEffect(() => {
    if (!idle) return;
    const wait = setTimeout(() => void lookForUnfinished(), 250);
    return () => clearTimeout(wait);
  }, [folder, disc, idle, lookForUnfinished]);
  if (!disc || result || activity === "ripping" || activity === "cancelling") return null;
  const busy = activity !== "idle";
  const browse = async () => {
    const path = await open({ directory: true, defaultPath: folder || undefined });
    if (typeof path === "string") set({ folder: path });
  };
  return (
    <Panel title={t("options.title")}>
      <form
        className="flex flex-col gap-4"
        onSubmit={(event) => {
          event.preventDefault();
          if (unfinished === null) void rip();
        }}
      >
        <div className="flex items-end gap-3">
          <label className="flex-1">
            {t("options.folder")}
            <input
              className={field}
              value={folder}
              disabled={busy}
              spellCheck={false}
              onChange={(event) => set({ folder: event.target.value })}
            />
          </label>
          <button type="button" className={button} disabled={busy} onClick={() => void browse()}>
            {t("options.browse")}
          </button>
        </div>
        <Files busy={busy} />
        <div>
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              className="size-4 accent-cyan"
              checked={ctdb && !simulated}
              disabled={busy || simulated}
              aria-describedby="ctdb-hint"
              onChange={(event) => set({ ctdb: event.target.checked })}
            />
            {t("options.ctdb")}
          </label>
          <p id="ctdb-hint" className="mt-1 text-xs text-quiet">
            {t(simulated ? "options.ctdb_simulated" : "options.ctdb_hint")}
          </p>
        </div>
        <div>
          <label className="flex items-center gap-2">
            <input
              type="checkbox"
              className="size-4 accent-cyan"
              checked={repairOrder === "first" && ctdb && !simulated}
              disabled={busy || simulated || !ctdb}
              aria-describedby="repair-hint"
              onChange={(event) => set({ repairOrder: event.target.checked ? "first" : "last" })}
            />
            {t("options.repair")}
          </label>
          <p id="repair-hint" className="mt-1 text-xs text-quiet">
            {t("options.repair_hint")}
          </p>
        </div>
        <div className="flex flex-wrap items-end gap-3">
          <label>
            {t("options.format")}
            <select
              className={field}
              value={format}
              disabled={busy}
              onChange={(event) => set({ format: event.target.value === "wav" ? "wav" : "flac" })}
            >
              <option value="flac">FLAC</option>
              <option value="wav">WAV</option>
            </select>
          </label>
          <label>
            {t("options.effort")}
            <select
              className={field}
              value={effort}
              disabled={busy}
              onChange={(event) => set({ effort: event.target.value as typeof effort })}
            >
              {(["fast", "thorough", "persistent"] as const).map((level) => (
                <option key={level} value={level}>
                  {t(`options.${level}`)}
                </option>
              ))}
            </select>
          </label>
          {unfinished === null && (
            <button
              type="submit"
              className={`${primary} ml-auto`}
              disabled={busy || picked.length === 0 || folder.trim() === "" || schemeProblem}
            >
              {t("rip.start")}
            </button>
          )}
        </div>
        {unfinished && <UnfinishedNote found={unfinished} />}
      </form>
    </Panel>
  );
}
