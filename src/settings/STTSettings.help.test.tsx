// Every control on the speech-to-text tab has hover help, whichever engine is picked (no
// allowlist), and the tab passes axe. The catalog also keeps the exact words the shared libraries
// (Audio & Devices, the footer chips) still carry as constants.

import "@testing-library/jest-dom/vitest";
import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
// @ts-ignore node typings are not part of the app's tsconfig
import { readFileSync } from "node:fs";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { MeetingAudioConfig, STTProviderType } from "../lib/types";
import type * as IPC from "../lib/ipc";

const creds = vi.hoisted(() => ({ map: new Map<string, string>() }));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@tauri-apps/plugin-shell", () => ({ open: vi.fn() }));
vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({ set: async () => {}, get: async () => undefined, onKeyChange: async () => () => {} }),
}));
vi.mock("../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof IPC>()),
  hasApiKey: async (key: string) => creds.map.has(key),
  getApiKey: async (key: string) => creds.map.get(key) ?? null,
  storeApiKey: async () => {},
  deleteApiKey: async () => {},
  testSTTConnection: async () => true,
  testAzureMaiConnection: async () => true,
  listLocalSTTEngines: async () => [],
  getVocabularyUsage: async () => ({ total: 4, deepgram: 4, deepgram_model_supported: true, whisper: 4, ai: 4 }),
}));

import { DEEPGRAM_PRESETS, STTSettings } from "./STTSettings";
import { useConfigStore } from "../stores/configStore";
import { useMeetingStore } from "../stores/meetingStore";
import { useSttSetupStore } from "../stores/sttSetupStore";
import { expectHelpOnEveryControl } from "../test/helpCoverage";
import { expectNoAxeViolations } from "../test/axe";
import { findTitleAttributes } from "../test/titleAttr";
import { englishText, type Namespace } from "../i18n";
import { STT_ENGINES } from "../lib/sttEngines";

const en = (ns: Namespace, key: string) => englishText(ns, key);

const ALL = STT_ENGINES.map((e) => e.id);

function audio(provider: STTProviderType): MeetingAudioConfig {
  return {
    you: { role: "You", device_id: "default", is_input_device: true, stt_provider: provider },
    them: { role: "Them", device_id: "default", is_input_device: false, stt_provider: "deepgram" },
    recording_enabled: false,
  };
}

function use(provider: STTProviderType, extra: Record<string, unknown> = {}) {
  useConfigStore.setState({
    sttProvider: provider,
    sttLanguage: "en-US",
    meetingAudioConfig: audio(provider),
    verifiedCloudProviders: [],
    ...extra,
  });
}

beforeEach(() => {
  creds.map.clear();
  // The store outlives a test: start each one from the default Deepgram settings.
  useConfigStore.setState({ deepgramConfig: DEEPGRAM_PRESETS[0].config });
  useMeetingStore.setState({ audioMode: "online" });
  vi.spyOn(console, "warn").mockImplementation(() => {});
});
afterEach(() => {
  cleanup();
  useSttSetupStore.setState({ engines: null });
  vi.restoreAllMocks();
});

/** Wait for the credential check that every cloud engine does on first render. */
async function settled() {
  await waitFor(() => expect(screen.queryByText("Checking saved credentials…")).toBeNull());
}

describe("STT settings: help on every control (no allowlist)", () => {
  for (const provider of ALL) {
    it(`${provider}`, async () => {
      use(provider);
      const { container } = render(<STTSettings />);
      await settled();
      expectHelpOnEveryControl(container, {});
    });
  }

  it("a saved key shows Clear, and a typed key shows Save & Test", async () => {
    creds.map.set("deepgram", "dg-key");
    use("deepgram");
    const { container } = render(<STTSettings />);
    await screen.findByRole("button", { name: "Clear" });
    expectHelpOnEveryControl(container, {});
    fireEvent.change(screen.getByLabelText("API Key", { selector: "input" }), { target: { value: "dg-new" } });
    await screen.findByRole("button", { name: "Save & Test" });
    expect(screen.queryByRole("button", { name: "Clear" })).toBeNull();
    expectHelpOnEveryControl(container, {});
  });

  it("Deepgram shows every row in one flat list, and with Flux", async () => {
    use("deepgram");
    const { container } = render(<STTSettings />);
    await settled();
    await screen.findByText(/Keyterms come from your Vocabulary/);
    expect(screen.getByText("Dictation")).toBeInTheDocument();
    expectHelpOnEveryControl(container, {});

    useConfigStore.setState({ deepgramConfig: { ...useConfigStore.getState().deepgramConfig, model: "flux-general-en" } });
    await waitFor(() => expect(screen.getByText(/Flux tells NexQ/)).toBeInTheDocument());
    expect(screen.queryByText("Dictation")).toBeNull();
    expectHelpOnEveryControl(container, {});
  });

  it("Deepgram has no Advanced Settings button, and Edit vocabulary has hover help", async () => {
    use("deepgram");
    const { container } = render(<STTSettings />);
    await settled();
    expect(screen.queryByRole("button", { name: "Advanced Settings" })).toBeNull();
    expect(screen.getByText("Dictation")).toBeInTheDocument();
    await screen.findByText(/Keyterms come from your Vocabulary/);
    const edit = screen.getByRole("button", { name: "Edit vocabulary" });
    expect(edit).toHaveAttribute("data-has-tooltip");
    expectHelpOnEveryControl(container, {});
  });

  it("Deepgram with endpointing off", async () => {
    use("deepgram", { deepgramConfig: { ...useConfigStore.getState().deepgramConfig, endpointing: null } });
    const { container } = render(<STTSettings />);
    await settled();
    expect(screen.getByText(/the server's default endpointing/)).toBeInTheDocument();
    expectHelpOnEveryControl(container, {});
  });

  it("Auto-detect warnings", async () => {
    const english = { ...audio("parakeet_tdt"), you: { ...audio("parakeet_tdt").you, local_model_id: "parakeet-tdt-ctc-110m-int8" } };
    use("parakeet_tdt", { sttLanguage: "auto", meetingAudioConfig: english });
    const { container } = render(<STTSettings />);
    await settled();
    expect(screen.getByText(/Auto-detect doesn't work with Parakeet CTC 110M/)).toBeInTheDocument();
    expectHelpOnEveryControl(container, {});
  });

  it("the Needs setup notice for a side that cannot run", async () => {
    useSttSetupStore.setState({ engines: [{ engine: "parakeet_tdt", name: "Parakeet TDT", description: "", models: [] }] });
    use("parakeet_tdt");
    const { container } = render(<STTSettings />);
    const alert = await screen.findByRole("alert");
    expect(alert).toHaveTextContent("Needs setup. Download the model or choose a provider.");
    expect(alert).toHaveTextContent("You (Parakeet TDT):");
    expectHelpOnEveryControl(container, {});
  });

  it("the language list, open", async () => {
    use("deepgram");
    render(<STTSettings />);
    await settled();
    await userEvent.click(screen.getByRole("combobox", { name: "Transcription language" }));
    expect(await screen.findByRole("listbox", { name: "Transcription language" })).toBeInTheDocument();
    expect(screen.getByRole("option", { name: "Auto-detect" })).toBeInTheDocument();
  });
});

describe("STT settings: axe", () => {
  for (const provider of ALL) {
    it(`${provider} has no violations`, async () => {
      use(provider);
      const { container } = render(<STTSettings />);
      await settled();
      await expectNoAxeViolations(container);
    });
  }
});

describe("STT settings: no title attribute, words in the catalog", () => {
  it("none of the STT tab files uses a title attribute", () => {
    for (const file of [
      "STTSettings.tsx",
      "SttDeepgramCard.tsx",
      "SettingRows.tsx",
      "PauseThresholdSetting.tsx",
    ]) {
      const source = readFileSync(`src/settings/${file}`, "utf8");
      expect(findTitleAttributes(source), file).toEqual([]);
    }
  });

  it("the catalog says the same as the shared libraries' own catalog words", () => {
    expect(en("settings-stt", "setup.body")?.split(". ")[0]).toBe(en("audio", "setup.block"));
    expect(en("settings-stt", "setup.title")).toBe("Needs setup.");
  });

  it("every engine card has a description and a help text", () => {
    for (const provider of ALL) {
      expect(en("settings-stt", `provider.${provider}.description`), provider).toBeTruthy();
      expect(en("settings-stt", `provider.${provider}.help`), provider).toBeTruthy();
    }
  });
});
