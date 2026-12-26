import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const ipc = vi.hoisted(() => ({
  getClassifierDefaults: vi.fn(async () => ({ prompt: "Default rules", examples: "Default examples" })),
  setClassifierConfig: vi.fn(async () => {}),
  testLLMConnection: vi.fn(async (_provider: string): Promise<boolean> => true),
  listModels: vi.fn(async (_provider: string) => [
    { id: "small", name: "small" },
    { id: "nomic-embed-text", name: "nomic-embed-text" },
  ]),
}));
vi.mock("../lib/ipc", async (orig) => ({ ...(await orig<typeof import("../lib/ipc")>()), ...ipc }));
vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({ set: async () => {}, get: async () => undefined, onKeyChange: async () => () => {} }),
}));

import { DEFAULT_CLASSIFIER_CONFIG } from "../lib/classifierConfig";
import { useConfigStore } from "../stores/configStore";
import { expectNoAxeViolations } from "../test/axe";
import { expectHelpOnEveryControl } from "../test/helpCoverage";
import { ClassifierSettings } from "./ClassifierSettings";

const classifier = () => useConfigStore.getState().classifier;

async function open() {
  const view = render(<ClassifierSettings />);
  await act(async () => {});
  return view;
}

beforeEach(() => {
  useConfigStore.setState({ classifier: DEFAULT_CLASSIFIER_CONFIG, llmProvider: "ollama", llmModel: "" });
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("ClassifierSettings", () => {
  it("has hover help on every control and no axe violations", async () => {
    const user = userEvent.setup();
    const { container } = await open();
    await user.click(screen.getByRole("button", { name: "Edit Rules" }));
    expectHelpOnEveryControl(container);
    await expectNoAxeViolations(container);
  });

  it("checks the connection and picks a chat model of the chosen server", async () => {
    const user = userEvent.setup();
    await open();
    await user.click(screen.getByRole("button", { name: "Test Connection" }));
    expect(ipc.testLLMConnection).toHaveBeenCalledWith('{"provider_type":"lm_studio"}');
    expect(screen.getByText("Connected successfully")).toBeInTheDocument();

    await user.click(screen.getByRole("button", { name: "Load Models" }));
    await user.click(screen.getByRole("combobox", { name: "Available models" }));
    expect(screen.queryByRole("option", { name: "nomic-embed-text" })).not.toBeInTheDocument();
    await user.click(screen.getByRole("option", { name: "small" }));
    expect(classifier().model).toBe("small");
  });

  it("shows why the server was not reached", async () => {
    const user = userEvent.setup();
    await open();
    ipc.testLLMConnection.mockRejectedValueOnce("Connection test failed: refused");
    await user.click(screen.getByRole("button", { name: "Test Connection" }));
    expect(screen.getByRole("alert")).toHaveTextContent("refused");
    expect(screen.getByRole("button", { name: /^LM Studio,/ })).toHaveAccessibleName(/not running/);
  });

  it("shows the saved model without loading the list", async () => {
    useConfigStore.setState({ classifier: { ...DEFAULT_CLASSIFIER_CONFIG, model: "small" } });
    await open();
    expect(screen.getByRole("group", { name: "Selected model" })).toHaveTextContent("small");
    expect(screen.getByText("In use: LM Studio · small")).toBeInTheDocument();
    expect(ipc.listModels).not.toHaveBeenCalled();
  });

  it("another provider has its own model and results", async () => {
    useConfigStore.setState({ classifier: { ...DEFAULT_CLASSIFIER_CONFIG, model: "small" }, classifierLastModels: {} });
    const user = userEvent.setup();
    await open();
    await user.click(screen.getByRole("button", { name: "Test Connection" }));
    await user.click(screen.getByRole("button", { name: /^Ollama,/ }));
    expect(classifier()).toMatchObject({ provider: "ollama", model: "" });
    expect(screen.queryByText("Connected successfully")).not.toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: /^LM Studio,/ }));
    expect(classifier().model).toBe("small");
  });

  it.each([
    ["ollama", "a", "a", /OLLAMA_NUM_PARALLEL/],
    ["ollama", "a", "b", null],
    ["lm_studio", "a", "b", /Auto-Evict/],
    ["lm_studio", "a", "a", null],
    ["lm_studio", "a", "", null],
  ] as const)("on %s with models '%s' and '%s' for answers warns as expected", async (provider, model, llmModel, warning) => {
    useConfigStore.setState({
      classifier: { ...DEFAULT_CLASSIFIER_CONFIG, provider, model },
      llmProvider: provider,
      llmModel,
    });
    await open();
    if (warning) expect(screen.getByRole("alert")).toHaveTextContent(warning);
    else expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("saves only the user's own text and can reset it", async () => {
    const user = userEvent.setup();
    await open();
    const edit = async (text: string) => {
      await user.click(screen.getByRole("button", { name: "Edit Rules" }));
      const box = screen.getByRole("textbox");
      await user.clear(box);
      await user.type(box, text);
      await user.click(screen.getByRole("button", { name: "Save" }));
    };

    await edit("My rules");
    expect(classifier().prompt).toBe("My rules");
    await user.click(screen.getByRole("button", { name: "Reset Rules to default" }));
    expect(classifier().prompt).toBeNull();
    await edit("Default rules");
    expect(classifier().prompt).toBeNull();
  });
});
