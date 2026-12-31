// Settings > LLM: what Test Model sends, and when it warns about the cost.

import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { LLMProviderType } from "../lib/types";

vi.mock("@tauri-apps/api/event", () => ({ listen: async () => () => {} }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: async () => null }));
vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({ set: async () => {}, get: async () => undefined, onKeyChange: async () => () => {} }),
}));
vi.mock("./CliAgentSettings", () => ({ CliAgentSettings: () => null }));
vi.mock("./ThinkingSettings", () => ({ ThinkingSettings: () => null }));

const ipc = vi.hoisted(() => ({
  testLLMModel: vi.fn(async (_test: Record<string, unknown>) => ({ first_token_ms: 1, total_ms: 2, category: null })),
  setLLMProvider: vi.fn(async () => {}),
}));
vi.mock("../lib/ipc", async (orig) => ({
  ...(await orig<typeof import("../lib/ipc")>()),
  ...ipc,
  testLLMConnection: async () => false,
  hasApiKey: async () => true,
  getApiKey: async () => "fake-test-key",
  storeApiKey: async () => {},
}));

import { useConfigStore } from "../stores/configStore";
import { useScenarioStore } from "../stores/scenarioStore";
import { LLMSettings } from "./LLMSettings";

async function open(llmProvider: LLMProviderType, customLlmBaseUrl = "") {
  useConfigStore.setState({ llmProvider, llmModel: "small", lastModelByProvider: { openai: "gpt" }, customLlmBaseUrl, customLlmAuthType: "none" });
  render(<LLMSettings />);
  await act(async () => {});
}
const press = (name: string | RegExp) => userEvent.click(screen.getByRole("button", { name }));

beforeEach(() => {
  useScenarioStore.setState({ scenarioOverrides: { interview: { system_prompt: "My interview prompt" } } });
});
afterEach(() => {
  cleanup();
  vi.clearAllMocks();
  useScenarioStore.setState({ scenarioOverrides: {} });
});

describe("Test Model on the LLM tab", () => {
  it.each([
    ["ollama", "", false],
    ["lm_studio", "", false],
    ["custom", "http://localhost:8080/v1", false],
    ["custom", "https://api.example.com/v1", true],
    ["openai", "", true],
    ["groq", "", true],
  ] as const)("%s %s warns about the cost: %s", async (provider, url, warns) => {
    await open(provider, url);
    await press("Test Model");
    expect(screen.queryByRole("alertdialog") !== null).toBe(warns);
    expect(ipc.testLLMModel).toHaveBeenCalledTimes(warns ? 0 : 1);
  });

  it("sends the edited Interview prompt, and marks the example question", async () => {
    await open("ollama");
    await press("Test Model");
    expect(ipc.testLLMModel.mock.calls[0][0]).toMatchObject({ model: "small", sample: true, scenarioPrompt: "My interview prompt" });
    await userEvent.type(screen.getByRole("textbox", { name: "Test question" }), " And why?");
    await press("Test Model");
    expect(ipc.testLLMModel.mock.calls[1][0]).toMatchObject({ sample: false });
  });

  it("tests the provider on screen without making it the one in use", async () => {
    await open("ollama");
    await press(/^OpenAI,/);
    await press("Test Model");
    await press("Send");
    const sent = ipc.testLLMModel.mock.calls[0][0];
    expect(sent.model).toBe("gpt");
    expect(JSON.parse(sent.provider as string)).toMatchObject({ provider_type: "openai", api_key: "fake-test-key" });
    expect(ipc.setLLMProvider).not.toHaveBeenCalled();
    expect(useConfigStore.getState().llmProvider).toBe("ollama");
  });
});
