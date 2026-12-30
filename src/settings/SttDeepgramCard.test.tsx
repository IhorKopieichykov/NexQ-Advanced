// The Deepgram card of the STT tab: the model is picked from a grid of cards (what it is good at,
// price per minute), and every row sits in one flat list (no Advanced Settings submenu).
import { cleanup, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type * as IPC from "../lib/ipc";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@tauri-apps/plugin-shell", () => ({ open: async () => {} }));
vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({ set: async () => {}, get: async () => undefined, onKeyChange: async () => () => {} }),
}));
vi.mock("../lib/ipc", async (importOriginal) => ({
  ...(await importOriginal<typeof IPC>()),
  getVocabularyUsage: async () => ({ total: 3, deepgram: 3, ai: 3 }),
  listLocalSTTEngines: async () => [],
}));

import { DeepgramAdvancedSettings } from "./SttDeepgramCard";
import { DEFAULT_DEEPGRAM_CONFIG } from "../lib/deepgramConfig";
import { useConfigStore } from "../stores/configStore";
import { expectHelpOnEveryControl } from "../test/helpCoverage";
import { expectNoAxeViolations } from "../test/axe";

beforeEach(() => useConfigStore.setState({ deepgramConfig: DEFAULT_DEEPGRAM_CONFIG }));
afterEach(cleanup);

const grid = () => screen.getByRole("radiogroup", { name: "Model" });

describe("Deepgram model grid", () => {
  it("shows both models as cards with what they are good at and their price per minute", () => {
    render(<DeepgramAdvancedSettings />);
    expect(within(grid()).getAllByRole("radio")).toHaveLength(2);
    const multilingual = within(grid()).getByRole("radio", { name: /^Flux Multilingual/ });
    expect(multilingual).toHaveTextContent("Turn detection in 55 languages");
    expect(multilingual).toHaveTextContent("$0.0078/min");
    expect(multilingual).toBeChecked();
  });

  it("choosing a card sets the model and keeps the other settings", async () => {
    useConfigStore.setState({ deepgramConfig: { ...DEFAULT_DEEPGRAM_CONFIG, numerals: true, keyterms: ["NexQ"] } });
    render(<DeepgramAdvancedSettings />);
    const english = within(grid()).getByRole("radio", { name: /^FluxKnows/ });
    await userEvent.click(english);
    expect(english).toBeChecked();
    expect(useConfigStore.getState().deepgramConfig).toEqual({ model: "flux-general-en", profanity_filter: false, numerals: true, keyterms: ["NexQ"] });
  });

  it("has hover help on the Model row and on every card, and no accessibility violations", async () => {
    const { container } = render(<DeepgramAdvancedSettings />);
    expectHelpOnEveryControl(container);
    await expectNoAxeViolations(container);
  });
});

describe("Deepgram card: one flat list", () => {
  it("shows every row directly", async () => {
    render(<DeepgramAdvancedSettings />);
    expect(screen.queryByRole("button", { name: "Advanced Settings" })).toBeNull();
    expect(screen.queryByRole("button", { expanded: false })).toBeNull();
    expect(screen.getByText("Tell remote speakers apart")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Open Speakers & People" })).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Numerals" })).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Profanity Filter" })).toBeInTheDocument();
    expect(await screen.findByText(/Keyterms come from your Vocabulary/)).toBeInTheDocument();
  });
});
