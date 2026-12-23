import { useCallback, useEffect, useState } from "react";

export type AppearancePreference = "system" | "light" | "dark";

export const APPEARANCES: readonly Readonly<{ id: AppearancePreference; label: string }>[] = [
  { id: "system", label: "System" },
  { id: "light", label: "Light" },
  { id: "dark", label: "Dark" },
];

const STORAGE_KEY = "termloop-teams.appearance";

function readPreference(): AppearancePreference {
  try {
    const value = window.localStorage.getItem(STORAGE_KEY);
    return value === "light" || value === "dark" ? value : "system";
  } catch {
    return "system";
  }
}

function systemAppearance(): "light" | "dark" {
  return window.matchMedia?.("(prefers-color-scheme: light)").matches ? "light" : "dark";
}

function apply(preference: AppearancePreference): void {
  document.documentElement.dataset.appearance = preference === "system" ? systemAppearance() : preference;
}

/** Light/dark follows the system unless the viewer picks one; the choice
    stays in this browser only. */
export function useAppearance(): [AppearancePreference, (next: AppearancePreference) => void] {
  const [preference, setPreference] = useState<AppearancePreference>(readPreference);
  useEffect(() => {
    apply(preference);
    if (preference !== "system" || !window.matchMedia) return;
    const query = window.matchMedia("(prefers-color-scheme: light)");
    const listener = () => apply("system");
    query.addEventListener("change", listener);
    return () => query.removeEventListener("change", listener);
  }, [preference]);
  const choose = useCallback((next: AppearancePreference) => {
    setPreference(next);
    try {
      if (next === "system") window.localStorage.removeItem(STORAGE_KEY);
      else window.localStorage.setItem(STORAGE_KEY, next);
    } catch {
      // Storage can be unavailable (private mode); the choice then lasts the visit.
    }
  }, []);
  return [preference, choose];
}
