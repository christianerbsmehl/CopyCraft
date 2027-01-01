import { useEffect } from "react";
import { useTranslation } from "react-i18next";

import { useStore } from "./store";

const input = "w-full min-w-0 border border-line bg-page px-2 py-1 disabled:opacity-50";

/** What the files will be called, and how that is decided. */
export function Files({ busy }: { busy: boolean }) {
  const { t } = useTranslation();
  const { disc, album, folder, format, naming, usual, placeholders, plan, picked } = useStore();
  const { settingsProblem, planFiles, setNaming } = useStore();
  useEffect(() => {
    const wait = setTimeout(() => void planFiles(), 150);
    return () => clearTimeout(wait);
  }, [disc, album, folder, format, naming, planFiles]);
  if (!naming) return null;
  const files = plan?.files.filter((file) => picked.includes(file.track)) ?? [];
  const known = placeholders.map((name) => `{${name}}`).join(" ");
  const scheme = (key: "scheme" | "various") => (
    <label className="text-sm">
      {t(`files.${key}`)}
      <input
        className={`${input} text-base`}
        value={naming[key]}
        disabled={busy}
        spellCheck={false}
        aria-describedby="scheme-hint"
        onChange={(event) => setNaming({ ...naming, [key]: event.target.value })}
      />
    </label>
  );
  return (
    <div>
      {plan?.problem && (
        <p role="alert" className="text-alert">
          {t(`scheme.${plan.problem.code}`, { name: `{${plan.problem.name}}` })}
        </p>
      )}
      {files[0] && (
        <p className="[overflow-wrap:anywhere]">
          <span className="text-sm text-quiet">{t("files.first")} </span>
          {files[0].path}
        </p>
      )}
      {plan?.folder_missing && <p className="mt-1 text-sm text-quiet">{t("files.missing")}</p>}
      <details className="mt-2">
        <summary className="cursor-pointer hover:text-cyan">{t("files.names")}</summary>
        <div className="mt-2 flex flex-col gap-3">
          {scheme("scheme")}
          {scheme("various")}
          <p id="scheme-hint" className="text-xs text-quiet">
            {t("files.hint")} {known}
          </p>
          <fieldset disabled={busy}>
            <legend className="text-sm">{t("files.replace")}</legend>
            <div className="mt-1 grid grid-cols-3 gap-2 min-[30rem]:grid-cols-5">
              {naming.replace.map(([from, to], at) => (
                <label key={from} className="flex items-center gap-2">
                  <span className="w-3 shrink-0 text-center">{from}</span>
                  <input
                    className={input}
                    aria-label={t("files.instead", { from })}
                    value={to}
                    spellCheck={false}
                    onChange={(event) => {
                      const replace = [...naming.replace];
                      replace[at] = [from, event.target.value];
                      setNaming({ ...naming, replace });
                    }}
                  />
                </label>
              ))}
            </div>
            <label className="mt-3 flex items-center gap-2">
              <input
                type="checkbox"
                className="size-4 accent-cyan"
                checked={naming.underscores}
                onChange={(event) => setNaming({ ...naming, underscores: event.target.checked })}
              />
              {t("files.underscores")}
            </label>
          </fieldset>
          {usual && (
            <button
              type="button"
              className="cut self-start border border-line bg-panel px-3 py-1.5 text-sm [--cut:.5rem] hover:border-cyan disabled:opacity-50"
              disabled={busy}
              onClick={() => setNaming(usual)}
            >
              {t("files.usual")}
            </button>
          )}
          {files.length > 0 && (
            <ul aria-label={t("files.preview")} className="text-sm [overflow-wrap:anywhere]">
              {files.map(({ track, path }) => (
                <li key={track}>{path}</li>
              ))}
            </ul>
          )}
        </div>
      </details>
      {settingsProblem && (
        <p role="alert" className="mt-2 text-sm text-alert">
          {t("files.not_kept", { reason: settingsProblem })}
        </p>
      )}
    </div>
  );
}
