import { useEffect } from "react";
import { useTranslation } from "react-i18next";

import { editable, useStore } from "./store";

const button = "cut border border-line bg-panel px-3 py-1 text-sm [--cut:.5rem] hover:border-cyan";

/** A picture can be dropped anywhere in the window. */
export function useDrop() {
  useEffect(() => {
    const { drop } = useStore.getState();
    const over = (event: DragEvent) => {
      const files = event.dataTransfer?.types.includes("Files") ?? false;
      // Text may still be dragged into a field. Anything else would replace the whole page.
      const field = event.target instanceof Element && event.target.closest("input, textarea");
      if (!files && field) return;
      event.preventDefault();
      const wanted = files && editable(useStore.getState());
      if (event.type === "drop") {
        drop(false);
        const all = [...(event.dataTransfer?.files ?? [])];
        const file = all.find((file) => file.type.startsWith("image/")) ?? all[0];
        if (wanted && file) void useStore.getState().takeCover(file);
        return;
      }
      if (event.dataTransfer) event.dataTransfer.dropEffect = wanted ? "copy" : "none";
      if (useStore.getState().dropping !== wanted) drop(wanted);
    };
    const leave = (event: DragEvent) => {
      if (event.relatedTarget === null) drop(false);
    };
    window.addEventListener("dragover", over);
    window.addEventListener("drop", over);
    window.addEventListener("dragleave", leave);
    return () => {
      window.removeEventListener("dragover", over);
      window.removeEventListener("drop", over);
      window.removeEventListener("dragleave", leave);
    };
  }, []);
}

/** The front of the disc. It goes into the files and beside them. */
export function Cover() {
  const { t, i18n } = useTranslation();
  const { album, cover, coverProblem, coverNotKept, dropping } = useStore();
  const { takeCover, removeCover, forgetCover } = useStore();
  const picture = cover?.picture;
  const size = (bytes: number) =>
    new Intl.NumberFormat(i18n.language, {
      style: "unit",
      unit: bytes < 1e6 ? "kilobyte" : "megabyte",
      maximumFractionDigits: bytes < 1e5 || bytes >= 1e6 ? 1 : 0,
    }).format(bytes / (bytes < 1e6 ? 1e3 : 1e6));
  return (
    <div role="group" aria-label={t("cover.title")} className="mb-3 flex flex-wrap items-start gap-4">
      <div
        className={`flex size-36 shrink-0 items-center justify-center border ${
          dropping ? "border-cyan" : "border-line"
        } bg-page`}
      >
        {picture ? (
          <img
            src={picture.url}
            alt={album.title ? t("cover.of", { title: album.title }) : t("cover.title")}
            draggable={false}
            className="max-h-full max-w-full"
          />
        ) : (
          <p role="status" className="p-2 text-center text-sm text-quiet">
            {t(cover ? "cover.none" : "cover.searching")}
          </p>
        )}
      </div>
      <div className="flex min-w-0 flex-1 basis-48 flex-col items-start gap-2 text-sm">
        {picture && (
          <p className="text-quiet">
            {t("cover.size", { ...picture, file: size(picture.bytes) })}
            {cover.own && <> · {t("cover.own")}</>}
          </p>
        )}
        <div className="flex flex-wrap gap-2">
          <label className={`${button} cursor-pointer has-focus-visible:outline-2 has-focus-visible:outline-cyan`}>
            {t("cover.choose")}
            <input
              type="file"
              accept="image/jpeg,image/png"
              className="sr-only"
              onChange={(event) => {
                const file = event.target.files?.[0];
                if (file) void takeCover(file);
                // The same file can be chosen again.
                event.target.value = "";
              }}
            />
          </label>
          {picture && (
            <button type="button" className={button} onClick={() => void removeCover()}>
              {t("cover.remove")}
            </button>
          )}
          {cover?.own && album.release_id && (
            <button type="button" className={button} onClick={() => void forgetCover()}>
              {t("cover.search")}
            </button>
          )}
        </div>
        <p className="text-xs text-quiet">{t("cover.hint")}</p>
        {cover?.problem && (
          <p className="break-words">
            {t("cover.failed")}{" "}
            <span className="text-xs text-quiet" lang="en">
              {cover.problem}
            </span>
          </p>
        )}
        {coverProblem && (
          <p role="alert" className="text-alert">
            {t(`problem.${coverProblem.code}`)}
          </p>
        )}
        {coverNotKept && (
          <p role="alert" className="text-alert">
            {t("cover.not_kept", { reason: coverNotKept })}
          </p>
        )}
      </div>
    </div>
  );
}
