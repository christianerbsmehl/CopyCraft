import i18n from "i18next";
import { initReactI18next } from "react-i18next";

import de from "./de.json";
import en from "./en.json";

const system = navigator.language.startsWith("de") ? "de" : "en";
const saved = localStorage.getItem("language");
const language = saved === "de" || saved === "en" ? saved : system;

void i18n.use(initReactI18next).init({
  resources: { de: { translation: de }, en: { translation: en } },
  lng: language,
  fallbackLng: "en",
  // React escapes already.
  interpolation: { escapeValue: false },
});

document.documentElement.lang = language;

export default i18n;
