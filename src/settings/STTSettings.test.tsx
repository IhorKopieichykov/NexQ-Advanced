import { cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { MeetingAudioConfig } from "../lib/types";
import type * as IPC from "../lib/ipc";

const keys = vi.hoisted(() => ({
  saved: new Map<string, string>(),
  has: vi.fn(),
  get: vi.fn(),
  sttTest: vi.fn(),
  store: vi.fn(),
  delete: vi.fn(),
}));

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({ set: async () => {}, get: async () => undefined, onKeyChange: async () => () => {} }),
}));
vi.mock("../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof IPC>()),
  hasApiKey: (provider: string) => keys.has(provider),
  getApiKey: (provider: string) => keys.get(provider),
  storeApiKey: (provider: string, key: string) => keys.store(provider, key),
  deleteApiKey: (provider: string) => keys.delete(provider),
  testSTTConnection: (provider: string) => keys.sttTest(provider),
  listLocalSTTEngines: async () => [],
}));

import { STTSettings } from "./STTSettings";
import { useConfigStore } from "../stores/configStore";
import { useMeetingStore } from "../stores/meetingStore";

// Each setting row is a group labelled like its input, so the label queries ask for the input.
const INPUT = { selector: "input" };

const config: MeetingAudioConfig = {
  you: { role: "You", device_id: "default", is_input_device: true, stt_provider: "parakeet_tdt", local_model_id: "parakeet-tdt-ctc-110m-int8" },
  them: { role: "Them", device_id: "default", is_input_device: false, stt_provider: "deepgram" },
  recording_enabled: false,
};

beforeEach(() => {
  keys.saved.clear();
  keys.has.mockReset().mockImplementation(async (provider: string) => keys.saved.has(provider));
  keys.get.mockReset().mockImplementation(async (provider: string) => keys.saved.get(provider) ?? null);
  keys.sttTest.mockReset().mockResolvedValue(true);
  keys.store.mockReset().mockImplementation(async (provider: string, key: string) => {
    keys.saved.set(provider, key);
  });
  keys.delete.mockReset().mockImplementation(async (provider: string) => {
    keys.saved.delete(provider);
  });
  useMeetingStore.setState({ audioMode: "online" });
  useConfigStore.setState({
    sttLanguage: "auto",
    sttProvider: "deepgram",
    meetingAudioConfig: config,
    deepgramConfig: { ...useConfigStore.getState().deepgramConfig, model: "flux-general-multi" },
    verifiedCloudProviders: [],
  });
});
afterEach(cleanup);

it("opens on the provider You uses and names the side that can't detect the language", () => {
  render(<STTSettings />);
  // Not the stored sttProvider ("deepgram"): the You side runs the English Parakeet.
  const warning = screen.getByText(
    "Auto-detect doesn't work with Parakeet CTC 110M, used for You. " +
    "Choose Parakeet TDT 0.6B v3, Deepgram Flux Multilingual or Cartesia for that side, or pick a language."
  );
  expect(warning).toBeInTheDocument();
  expect(screen.getByRole("combobox", { name: /Transcription language/i })).toHaveAccessibleDescription(warning.textContent!);
});

it("checks the Them side too, and says nothing when both can detect the language", () => {
  useConfigStore.setState({
    meetingAudioConfig: { ...config, you: { ...config.you, stt_provider: "deepgram", local_model_id: undefined }, them: { ...config.them, stt_provider: "parakeet_tdt", local_model_id: "parakeet-tdt-ctc-110m-int8" } },
  });
  render(<STTSettings />);
  expect(screen.getByText(/doesn't work with Parakeet CTC 110M, used for Them \(set in Audio & Devices\)\. Choose /)).toBeInTheDocument();
  expect(screen.queryByText(/used for You/)).toBeNull();

  cleanup();
  useConfigStore.setState({ meetingAudioConfig: { ...config, you: { ...config.you, stt_provider: "deepgram", local_model_id: undefined } } });
  render(<STTSettings />);
  expect(screen.queryByText(/Auto-detect doesn't work/)).toBeNull();
  expect(screen.getByText("Flux Multilingual follows a conversation that switches languages.")).toBeInTheDocument();
});

const deepgramYou: MeetingAudioConfig = { ...config, you: { ...config.you, stt_provider: "deepgram", local_model_id: undefined } };

it("judges the You provider by the language You is transcribed in", () => {
  const flux = { ...useConfigStore.getState().deepgramConfig, model: "flux-general-en" };
  // Shared Ukrainian, but You has its own English: Flux is fine.
  useConfigStore.setState({
    sttLanguage: "uk-UA",
    deepgramConfig: flux,
    meetingAudioConfig: { ...deepgramYou, you: { ...deepgramYou.you, language: "en-US" } },
  });
  render(<STTSettings />);
  expect(screen.queryByText(/Flux transcribes English only/)).toBeNull();

  // Shared English, but You has its own Ukrainian: not fine.
  cleanup();
  useConfigStore.setState({
    sttLanguage: "en-US",
    meetingAudioConfig: { ...deepgramYou, you: { ...deepgramYou.you, language: "uk-UA" } },
  });
  render(<STTSettings />);
  expect(screen.getByText("Flux transcribes English only. Switch to Flux Multilingual for this language.")).toBeInTheDocument();

  // Without a language of its own, the shared one counts, as before.
  cleanup();
  useConfigStore.setState({ sttLanguage: "uk-UA", meetingAudioConfig: deepgramYou });
  render(<STTSettings />);
  expect(screen.getByText("Flux transcribes English only. Switch to Flux Multilingual for this language.")).toBeInTheDocument();
});

it("keeps the Cartesia line and the other provider hints", () => {
  useConfigStore.setState({
    sttLanguage: "es-ES",
    meetingAudioConfig: { ...config, you: { ...config.you, stt_provider: "cartesia" } },
  });
  render(<STTSettings />);
  expect(screen.getByText("Cartesia is told the language you pick, and detects it on its own with Auto-detect.")).toBeInTheDocument();
  cleanup();
  useConfigStore.setState({ sttLanguage: "de-DE" });
  render(<STTSettings />);
  expect(screen.queryByText(/Cartesia doesn't cover this language/)).toBeNull();
  cleanup();
  useConfigStore.setState({
    sttLanguage: "vi-VN",
    meetingAudioConfig: { ...config, you: { ...config.you, stt_provider: "parakeet_tdt" } },
  });
  render(<STTSettings />);
  expect(screen.getByText(/The included Parakeet models do not support Vietnamese/)).toBeInTheDocument();
});

it("says which sides are transcribed in a language of their own, under the shared picker", () => {
  useConfigStore.setState({ sttLanguage: "en-US" });
  render(<STTSettings />);
  expect(screen.queryByText(/set in Audio & Devices\.$/)).toBeNull();

  cleanup();
  useConfigStore.setState({
    meetingAudioConfig: { ...config, them: { ...config.them, language: "es-ES" } },
  });
  render(<STTSettings />);
  expect(screen.getByText("Them: Spanish, set in Audio & Devices.")).toBeInTheDocument();
  expect(screen.queryByText(/^You: .*, set in/)).toBeNull();

  cleanup();
  useConfigStore.setState({
    meetingAudioConfig: {
      ...config,
      you: { ...config.you, language: "en-GB" },
      them: { ...config.them, language: "es-ES" },
    },
  });
  render(<STTSettings />);
  expect(screen.getByText("You: British English, set in Audio & Devices.")).toBeInTheDocument();
  expect(screen.getByText("Them: Spanish, set in Audio & Devices.")).toBeInTheDocument();

  // In-person meetings transcribe the room only.
  cleanup();
  useMeetingStore.setState({ audioMode: "in_person" });
  render(<STTSettings />);
  expect(screen.getByText("Room: Spanish, set in Audio & Devices.")).toBeInTheDocument();
  expect(screen.queryByText(/^You: .*, set in/)).toBeNull();
});

it("warns about a side that picked Auto-detect itself, though the shared language is fixed", () => {
  useConfigStore.setState({
    sttLanguage: "en-US",
    meetingAudioConfig: { ...config, you: { ...config.you, language: "auto" } },
  });
  render(<STTSettings />);
  const warning = screen.getByText(/Auto-detect doesn't work with Parakeet CTC 110M, used for You\./);
  expect(warning).toBeInTheDocument();
  expect(screen.getByRole("combobox", { name: /Transcription language/i })).toHaveAccessibleDescription(warning.textContent!);
  // The language-switching tip belongs to the shared Auto-detect only.
  expect(screen.queryByText(/Flux Multilingual follows|For speech that switches/)).toBeNull();
});

it("keeps the language-switching tip for the shared Auto-detect and drops a warning for a side that picked a language", () => {
  useConfigStore.setState({
    sttLanguage: "auto",
    meetingAudioConfig: { ...config, you: { ...config.you, language: "en-US" } },
  });
  render(<STTSettings />);
  // You (Parakeet CTC) has its own language, so Auto-detect doesn't concern it; Them runs Deepgram Flux Multilingual.
  expect(screen.queryByText(/Auto-detect doesn't work/)).toBeNull();
  expect(screen.getByText("For speech that switches languages mid-conversation, use Deepgram Flux Multilingual.")).toBeInTheDocument();
});

it("still reads back stored keys of the cloud providers", async () => {
  keys.saved.set("deepgram", "deepgram-key");
  useConfigStore.setState({
    meetingAudioConfig: {
      ...config,
      you: { ...config.you, stt_provider: "deepgram", local_model_id: undefined },
    },
  });

  render(<STTSettings />);
  await waitFor(() => expect(screen.getByLabelText("API Key", INPUT)).toHaveValue("deepgram-key"));
  expect(keys.get).toHaveBeenCalledWith("deepgram");
});

/** Opens the page on Deepgram and tests a typed key. */
async function saveAndTest(key: string) {
  useConfigStore.setState({ meetingAudioConfig: deepgramYou });
  const user = userEvent.setup();
  render(<STTSettings />);
  await waitFor(() => expect(screen.getByLabelText("API Key", INPUT)).toBeEnabled());
  await user.type(screen.getByLabelText("API Key", INPUT), key);
  await user.click(screen.getByRole("button", { name: "Save & Test" }));
}

it("keeps a key that passed the test", async () => {
  await saveAndTest("dg-key");
  await waitFor(() => expect(useConfigStore.getState().verifiedCloudProviders).toContain("deepgram"));
  expect(keys.saved.get("deepgram")).toBe("dg-key");
});

it("does not keep a key that failed the test", async () => {
  keys.sttTest.mockResolvedValue(false);
  await saveAndTest("wrong");
  await waitFor(() => expect(keys.delete).toHaveBeenCalledWith("deepgram"));
  expect(keys.saved.has("deepgram")).toBe(false);
  expect(useConfigStore.getState().verifiedCloudProviders).not.toContain("deepgram");
});

it("does not claim Parakeet is ready when its model is missing", () => {
  render(<STTSettings />);
  const card = screen.getByRole("button", { name: /Parakeet TDT/ });
  expect(within(card).getByText("No Model")).toBeInTheDocument();
  expect(screen.getByText("Parakeet TDT models")).toBeInTheDocument();
});
