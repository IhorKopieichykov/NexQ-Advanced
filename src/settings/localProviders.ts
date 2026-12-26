// The two servers that run models on this computer, and whether they answer: what the
// Main LLM and Classifier tabs share about them.

import { useEffect, useRef, useState } from "react";
import { testLLMConnection } from "../lib/ipc";
import type { useT } from "../i18n";
import type { StatusTone } from "./ProviderCard";

export type LocalProvider = "ollama" | "lm_studio";
export type LocalReach = "checking" | "up" | "down";

export const LOCAL_PROVIDERS: LocalProvider[] = ["ollama", "lm_studio"];
/** Brand names stay as they are. */
export const LOCAL_PROVIDER_NAMES: Record<LocalProvider, string> = { ollama: "Ollama", lm_studio: "LM Studio" };

export const isLocalProvider = (provider: string): provider is LocalProvider =>
  (LOCAL_PROVIDERS as string[]).includes(provider);

/** A local server that doesn't answer this fast is treated as not running. */
const REACH_TIMEOUT_MS = 3000;

/** The status of a local server's card. `t` is the "settings-llm" one. */
export function localStatus(t: ReturnType<typeof useT>, reach: LocalReach): { label: string; tone: StatusTone } {
  if (reach === "checking") return { label: t("status.checking"), tone: "checking" };
  return reach === "up" ? { label: t("status.ready"), tone: "ok" } : { label: t("status.notRunning"), tone: "warn" };
}

/** Where the server has to run, in words. `t` is the "settings-llm" one. */
export const localHint = (t: ReturnType<typeof useT>, provider: LocalProvider): string =>
  provider === "ollama" ? t("local.ollama") : t("local.lmStudio");

/**
 * Whether the local servers answer: asked once when the panel opens (the same call as
 * Test Connection, with a short time limit) and kept for its lifetime. The setter is for
 * the results of a manual check.
 */
export function useLocalReach() {
  const [reach, setReach] = useState<Record<LocalProvider, LocalReach>>({ ollama: "checking", lm_studio: "checking" });
  const checked = useRef(false);

  useEffect(() => {
    if (checked.current) return;
    checked.current = true;
    let alive = true;
    for (const p of LOCAL_PROVIDERS) {
      let timer: ReturnType<typeof setTimeout> | undefined;
      const timeout = new Promise<boolean>((resolve) => {
        timer = setTimeout(() => resolve(false), REACH_TIMEOUT_MS);
      });
      Promise.race([testLLMConnection(JSON.stringify({ provider_type: p })).catch(() => false), timeout])
        // A manual Test Connection that finished first wins: only fill in a still-unknown status.
        .then((ok) =>
          alive && setReach((prev) => (prev[p] === "checking" ? { ...prev, [p]: ok ? "up" : "down" } : prev)),
        )
        .finally(() => clearTimeout(timer));
    }
    return () => {
      alive = false;
      checked.current = false;
    };
  }, []);

  return [reach, setReach] as const;
}
