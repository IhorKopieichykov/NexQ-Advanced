import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/plugin-store", () => ({
  load: async () => ({
    get: async () => undefined,
    set: async () => {},
    save: async () => {},
    onKeyChange: async () => () => {},
  }),
}));
vi.mock("../lib/ipc", async (orig) => ({
  ...(await orig<typeof import("../lib/ipc")>()),
  getActionConfigs: vi.fn(async () => {
    throw new Error("no backend in tests");
  }),
  updateActionConfigs: vi.fn(async () => {}),
  setCustomInstructions: vi.fn(async () => {}),
}));

import { AIActionsSettings } from "./AIActionsSettings";
import { PromptPreviewDialog } from "./PromptPreviewDialog";
import { useAIActionsStore } from "../stores/aiActionsStore";
import { useConfigStore } from "../stores/configStore";
import { expectHelpOnEveryControl } from "../test/helpCoverage";
import { expectNoAxeViolations } from "../test/axe";

function withCustomAction() {
  const { configs } = useAIActionsStore.getState();
  useAIActionsStore.setState({
    isLoaded: true,
    configs: {
      ...configs,
      instructionPresets: { tone: "Casual", format: "bullets", length: null, opinion: "add" },
      customInstructions: "I am a product manager.",
      actions: {
        ...configs.actions,
        Mine: {
          id: "Mine",
          name: "Mine",
          mode: "Mine",
          visible: true,
          systemPrompt: "Do my thing.",
          isDefaultPrompt: false,
          includeTranscript: true,
          includeRagChunks: true,
          includeCustomInstructions: true,
          includeDetectedQuestion: false,
          webSearch: true,
          transcriptWindowSeconds: 90,
          ragTopK: 7,
          temperature: 0.5,
          isBuiltIn: false,
        },
      },
    },
  });
}

beforeEach(() => {
  useConfigStore.setState({ llmProvider: "openai" });
  withCustomAction();
});

afterEach(cleanup);

describe("AI Actions settings: help on every control", () => {
  it("collapsed page", () => {
    const { container } = render(<AIActionsSettings />);
    expectHelpOnEveryControl(container, {});
  });

  it("has no Detected Question switch for Assist, which always gets the question", () => {
    render(<AIActionsSettings />);
    fireEvent.click(screen.getByRole("button", { name: "Show settings for Assist" }));
    expect(screen.getByRole("switch", { name: "RAG Chunks" })).toBeTruthy();
    expect(screen.queryByRole("switch", { name: "Detected Question" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show settings for Mine" }));
    expect(screen.getByRole("switch", { name: "Detected Question" })).toBeTruthy();
  });

  it("with an action open, its overrides open and the new action form", () => {
    const { container } = render(<AIActionsSettings />);
    fireEvent.click(screen.getByRole("button", { name: "Show settings for Mine" }));
    fireEvent.click(screen.getByRole("button", { name: "Override Defaults" }));
    fireEvent.click(screen.getByRole("button", { name: "Show settings for Assist" }));
    fireEvent.click(screen.getByRole("button", { name: "Add Custom Action" }));
    expect(screen.getByRole("combobox", { name: "Chunks to retrieve" })).toBeTruthy();
    expectHelpOnEveryControl(container, {});
  });

  it.each([
    ["claude_cli", "Claude"],
    ["antigravity_cli", "Antigravity"],
    ["codex_cli", "Codex"],
    ["opencode_cli", "OpenCode"],
  ] as const)("with %s active, the controls that do not apply are disabled and name it", (provider, name) => {
    useConfigStore.setState({ llmProvider: provider });
    const { container } = render(<AIActionsSettings />);
    fireEvent.click(screen.getByRole("button", { name: "Show settings for Mine" }));
    expectHelpOnEveryControl(container, {});
    // Temperature and transcript window on the page, web search in the open action.
    expect(screen.getAllByText(/^Not used with/).map((el) => el.textContent)).toEqual(Array(3).fill(`Not used with ${name} CLI`));
  });

  it("sets how many answers are written at once, one unless chosen otherwise", () => {
    // It is about every answer, so nothing else turns it off.
    useConfigStore.setState({ llmProvider: "claude_cli" });
    useAIActionsStore.getState().updateGlobalDefaults({ autoTrigger: false });
    render(<AIActionsSettings />);
    const slider = screen.getByRole("slider", { name: "Parallel answers" }) as HTMLInputElement;
    expect([slider.min, slider.max, slider.value, slider.disabled]).toEqual(["1", "5", "1", false]);
    fireEvent.change(slider, { target: { value: "3" } });
    expect(useAIActionsStore.getState().configs.globalDefaults.parallelAnswers).toBe(3);
  });

  it("has no axe violations", async () => {
    const { container } = render(<AIActionsSettings />);
    await expectNoAxeViolations(container);
  });
});

describe("Prompt preview dialog", () => {
  it("has help on its close button and shows English from the catalog", () => {
    const action = useAIActionsStore.getState().configs.actions.Assist;
    render(<PromptPreviewDialog isOpen onClose={() => {}} actionConfig={action} composedInstructions="Be brief." />);
    expect(screen.getByText("Prompt Preview")).toBeTruthy();
    expectHelpOnEveryControl(document.body, {});
  });
});
