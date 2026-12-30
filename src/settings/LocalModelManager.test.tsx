import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LocalSTTEngineInfo, LocalSTTModelInfo, SpeedCheckResult } from "../lib/types";
import type * as IPC from "../lib/ipc";
import { expectHelpOnEveryControl } from "../test/helpCoverage";

const ipc = vi.hoisted(() => ({
  list: vi.fn(),
  importModel: vi.fn(),
  checkSpeed: vi.fn(),
  remove: vi.fn(),
  idle: vi.fn(),
}));
const dialog = vi.hoisted(() => ({ open: vi.fn() }));
const saved = vi.hoisted(() => new Map<string, unknown>());

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@tauri-apps/plugin-shell", () => ({ open: async () => {} }));
vi.mock("@tauri-apps/plugin-dialog", () => dialog);
vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({
    set: async (key: string, value: unknown) => void saved.set(key, value),
    get: async (key: string) => saved.get(key),
    onKeyChange: async () => () => {},
  }),
}));
vi.mock("../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof IPC>()),
  listLocalSTTEngines: () => ipc.list(),
  importCustomSTTModel: (path: string) => ipc.importModel(path),
  checkLocalModelSpeed: (engine: string, id: string) => ipc.checkSpeed(engine, id),
  deleteLocalSTTModel: (engine: string, id: string) => ipc.remove(engine, id),
  setModelIdleMinutes: (minutes: number) => ipc.idle(minutes),
}));

import { LocalModelManager } from "./LocalModelManager";
import { useConfigStore } from "../stores/configStore";
import { useMeetingStore } from "../stores/meetingStore";
import { DEFAULT_PICKER_PREFS } from "../lib/modelPicker";

function model(id: string, name: string, over: Partial<LocalSTTModelInfo> = {}, info: Partial<NonNullable<LocalSTTModelInfo["info"]>> = {}): LocalSTTModelInfo {
  return {
    id,
    engine: "ort_streaming",
    name,
    size_bytes: 100_000_000,
    accuracy_rating: 3,
    speed_rating: 3,
    is_downloaded: true,
    info: { license: "MIT", license_url: "https://example.com/l", ram_mb: 500, languages: [], ...info },
    ...over,
  };
}

const small = model("small", "Small English", { size_bytes: 50_000_000, accuracy_rating: 2, speed_rating: 5 });
const big = model("big", "Big Multilingual", { size_bytes: 900_000_000, accuracy_rating: 5, speed_rating: 2, is_downloaded: false }, {
  languages: ["en", "es", "ja"],
  ram_mb: 1500,
  benchmarks: [{ metric: "WER", dataset: "LibriSpeech test-clean", percent: 2.1, note: "greedy", source: "Model card", source_url: "https://example.com/card" }],
});
const nemo = model("nemo", "NeMo European", { engine: "parakeet_tdt", accuracy_rating: 4, speed_rating: 3 }, { languages: ["en", "de"] });
const mine = model("custom-nemo-ctc-mine-abc123", "mine", { custom: true, accuracy_rating: 0, speed_rating: 0 }, { languages: [], languages_known: false, license: "Unknown", license_url: "" });

function engines(...models: LocalSTTModelInfo[]): LocalSTTEngineInfo[] {
  return [{ engine: "ort_streaming", name: "ORT Streaming", description: "", models }];
}

const rows = () => screen.getAllByTestId("model-details").map((el) => el.closest("div.rounded-lg") as HTMLElement);
/** The kit Select is a combobox button with a popup list: open it, then pick the option. */
async function choose(name: string | RegExp, option: string) {
  await userEvent.click(screen.getByRole("combobox", { name }));
  await userEvent.click(await screen.findByRole("option", { name: option }));
}
const names = () => rows().map((row) => within(row).getAllByText(/./)[0].textContent);

beforeEach(() => {
  saved.clear();
  ipc.list.mockReset().mockResolvedValue(engines(big, small, nemo, mine));
  ipc.importModel.mockReset();
  ipc.checkSpeed.mockReset();
  ipc.remove.mockReset().mockResolvedValue(undefined);
  ipc.idle.mockReset().mockResolvedValue(undefined);
  dialog.open.mockReset();
  useConfigStore.setState({ modelPickerPrefs: DEFAULT_PICKER_PREFS, modelIdleMinutes: 10, activeModelPerEngine: {} });
  useMeetingStore.setState({ activeMeeting: null, meetingStarting: false });
});
afterEach(cleanup);

describe("sort and filter", () => {
  it("lists Recommended first by default", async () => {
    render(<LocalModelManager />);
    await screen.findByText("Small English");
    expect(names()).toEqual(["Big Multilingual", "NeMo European", "Small English", "mine"]);
  });

  it("sorts as asked and remembers the choice", async () => {
    render(<LocalModelManager />);
    await screen.findByText("Small English");
    await choose("Sort", "Size");
    expect(names()).toEqual(["Small English", "NeMo European", "mine", "Big Multilingual"]);
    await waitFor(() => expect(saved.get("modelPickerPrefs")).toMatchObject({ sort: "size" }));
    await choose("Sort", "Name");
    expect(names()).toEqual(["Big Multilingual", "mine", "NeMo European", "Small English"]);
  });

  it("filters by language (Multilingual and a language) and downloaded only", async () => {
    render(<LocalModelManager />);
    await screen.findByText("Small English");
    await choose("Language", "Multilingual");
    expect(names()).toEqual(["Big Multilingual", "NeMo European"]);
    await choose("Language", "Japanese");
    expect(names()).toEqual(["Big Multilingual"]);
    await choose("Language", "Any");

    await userEvent.click(screen.getByRole("switch", { name: "Downloaded only" }));
    expect(names()).not.toContain("Big Multilingual");
    expect(screen.getByRole("status")).toHaveTextContent("3 shown");
    await userEvent.click(screen.getByRole("button", { name: "Clear filters" }));
    expect(names()).toHaveLength(4);
  });

  it("shows what the saved choice was when the page opens", async () => {
    useConfigStore.setState({ modelPickerPrefs: { sort: "name", language: "any", downloadedOnly: true } });
    render(<LocalModelManager />);
    await screen.findByText("Small English");
    expect(names()).toEqual(["mine", "NeMo European", "Small English"]);
    expect(screen.getByRole("combobox", { name: "Sort" })).toHaveTextContent("Name");
    expect(screen.getByRole("switch", { name: "Downloaded only" })).toBeChecked();
  });
});

describe("adding your own model", () => {
  it("tests the chosen folder, then lists the model", async () => {
    dialog.open.mockResolvedValue("D:/models/my-onnx");
    ipc.importModel.mockResolvedValue({ engine: "parakeet_tdt", model_id: "x", name: "my-onnx", kind: "NeMo CTC" });
    render(<LocalModelManager />);
    await screen.findByText("Small English");
    await userEvent.click(screen.getByRole("button", { name: /Add model folder/ }));
    expect(dialog.open).toHaveBeenCalledWith(expect.objectContaining({ directory: true }));
    await waitFor(() => expect(ipc.importModel).toHaveBeenCalledWith("D:/models/my-onnx"));
    await waitFor(() => expect(ipc.list).toHaveBeenCalledTimes(2));
  });

  it("cancelling the dialog does nothing, and a refusal is shown in words", async () => {
    dialog.open.mockResolvedValueOnce(null);
    render(<LocalModelManager />);
    await screen.findByText("Small English");
    await userEvent.click(screen.getByRole("button", { name: /Add model folder/ }));
    expect(ipc.importModel).not.toHaveBeenCalled();

    dialog.open.mockResolvedValueOnce("D:/junk");
    ipc.importModel.mockRejectedValueOnce("NexQ did not find a model it can run in this folder.");
    await userEvent.click(screen.getByRole("button", { name: /Add model folder/ }));
    expect(await screen.findByRole("alert")).toHaveTextContent("did not find a model it can run");
    await userEvent.click(screen.getByRole("button", { name: "Dismiss" }));
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("is not offered during a meeting", async () => {
    useMeetingStore.setState({ meetingStarting: true });
    render(<LocalModelManager />);
    await screen.findByText("Small English");
    expect(screen.getByRole("button", { name: /Add model folder/ })).toBeDisabled();
  });

  it("an added model can be removed, and says it is yours with nothing published", async () => {
    render(<LocalModelManager />);
    await screen.findByText("mine");
    const row = rows().find((r) => within(r).queryByText("mine"))!;
    expect(within(row).getByText("Yours")).toBeInTheDocument();
    expect(within(row).getByText("Languages: Unknown")).toBeInTheDocument();
    expect(within(row).getByTestId("model-accuracy")).toHaveTextContent(/Published accuracy.*not published/);
    await userEvent.click(within(row).getByRole("button", { name: "Remove model" }));
    await waitFor(() => expect(ipc.remove).toHaveBeenCalledWith("ort_streaming", "custom-nemo-ctc-mine-abc123"));
  });
});

describe("benchmark details", () => {
  it("shows the published number with its dataset and a link to the source", async () => {
    render(<LocalModelManager />);
    await screen.findByText("Big Multilingual");
    const row = rows().find((r) => within(r).queryByText("Big Multilingual"))!;
    const accuracy = within(row).getByTestId("model-accuracy");
    expect(accuracy).toHaveTextContent("WER 2.1% LibriSpeech clean (greedy) · Model card");
    expect(within(accuracy).getByRole("link", { name: "Model card" })).toHaveAttribute("href", "https://example.com/card");
    expect(within(row).getByText("1.5 GB memory per side")).toBeInTheDocument();
  });
});

describe("check speed on this PC", () => {
  const result = (over: Partial<SpeedCheckResult>): SpeedCheckResult => ({
    engine: "ort_streaming",
    model_id: "small",
    rtf: 0.15,
    audio_secs: 23.6,
    decode_secs: 3.5,
    load_secs: 2,
    verdict: "keeps_up_live",
    ...over,
  });
  const smallRow = () => rows().find((r) => within(r).queryByText("Small English"))!;

  it("says the model keeps up live, with the measured number", async () => {
    ipc.checkSpeed.mockResolvedValue(result({}));
    render(<LocalModelManager />);
    await screen.findByText("Small English");
    await userEvent.click(within(smallRow()).getByRole("button", { name: "Check speed on this PC" }));
    expect(ipc.checkSpeed).toHaveBeenCalledWith("ort_streaming", "small");
    const status = await within(smallRow()).findByRole("status");
    expect(status).toHaveTextContent("Keeps up live");
    expect(status).toHaveTextContent("RTF 0.15");
    expect(within(smallRow()).getByRole("button", { name: "Check again" })).toBeInTheDocument();
  });

  it("says when it is too slow for live here", async () => {
    ipc.checkSpeed.mockResolvedValue(result({ rtf: 1.3, decode_secs: 30.7, verdict: "too_slow_for_live" }));
    render(<LocalModelManager />);
    await screen.findByText("Small English");
    await userEvent.click(within(smallRow()).getByRole("button", { name: "Check speed on this PC" }));
    expect(await within(smallRow()).findByRole("status")).toHaveTextContent("Too slow for live here");
  });

  it("shows the backend's refusal, and is not available for a model that was not downloaded", async () => {
    ipc.checkSpeed.mockRejectedValue("Not while a meeting is running");
    render(<LocalModelManager />);
    await screen.findByText("Small English");
    await userEvent.click(within(smallRow()).getByRole("button", { name: "Check speed on this PC" }));
    expect(await within(smallRow()).findByRole("alert")).toHaveTextContent("Not while a meeting is running");
    const bigRow = rows().find((r) => within(r).queryByText("Big Multilingual"))!;
    expect(within(bigRow).queryByRole("button", { name: "Check speed on this PC" })).toBeNull();
  });

  it("is disabled during a meeting", async () => {
    useMeetingStore.setState({ activeMeeting: { id: "m" } as never });
    render(<LocalModelManager />);
    await screen.findByText("Small English");
    const button = within(smallRow()).getByRole("button", { name: "Check speed on this PC" });
    expect(button).toBeDisabled();
    expect(button.parentElement).toHaveAttribute("data-has-tooltip");
    fireEvent.mouseEnter(button.parentElement!);
    expect(await screen.findByRole("tooltip")).toHaveTextContent("Not during a meeting");
  });
});

describe("help on every control", () => {
  it("each button, switch, list and link of the model manager has hover help or is a known name", async () => {
    const { container } = render(<LocalModelManager />);
    await screen.findByText("Small English");
    expectHelpOnEveryControl(container, { allow: [/^Model card$/, /^MIT$/, /^Unknown$/] });
  });
});

describe("free idle models", () => {
  it("offers 5, 10, 30 minutes and Never, shows the saved choice, and applies a change", async () => {
    render(<LocalModelManager />);
    await screen.findByText("Small English");
    const select = screen.getByRole("combobox", { name: /Free models kept in memory/ });
    expect(select).toHaveTextContent("10 minutes");
    await userEvent.click(select);
    expect((await screen.findAllByRole("option")).map((o) => o.textContent)).toEqual(["5 minutes", "10 minutes", "30 minutes", "Never"]);
    await userEvent.click(screen.getByRole("option", { name: "Never" }));
    expect(useConfigStore.getState().modelIdleMinutes).toBe(0);
    await waitFor(() => expect(saved.get("modelIdleMinutes")).toBe(0));
    await waitFor(() => expect(ipc.idle).toHaveBeenCalledWith(0));
  });
});
