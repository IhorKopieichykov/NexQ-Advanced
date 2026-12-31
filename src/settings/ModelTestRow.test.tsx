import { act, cleanup, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it, vi } from "vitest";
import type { ModelTestEvent, ModelTestResult } from "../lib/types";

const ipc = vi.hoisted(() => ({ cancelModelTest: vi.fn(async () => {}) }));
vi.mock("../lib/ipc", async (orig) => ({ ...(await orig<typeof import("../lib/ipc")>()), ...ipc }));

import { expectNoAxeViolations } from "../test/axe";
import { expectHelpOnEveryControl } from "../test/helpCoverage";
import { ModelTestRow } from "./ModelTestRow";

/** A test whose model answers when told. */
function setup(props: Partial<Parameters<typeof ModelTestRow>[0]> = {}) {
  let tell!: (event: ModelTestEvent) => void;
  let finish!: (result: ModelTestResult) => void;
  let fail!: (error: unknown) => void;
  const run = vi.fn((_text: string, onEvent: (event: ModelTestEvent) => void) => {
    tell = onEvent;
    return new Promise<ModelTestResult>((resolve, reject) => {
      finish = resolve;
      fail = reject;
    });
  });
  const row = (target: string) => (
    <ModelTestRow target={target} help="Help" inputLabel="Test question" sample="What is a mutex?" run={run} {...props} />
  );
  const view = render(row("a"));
  return {
    run,
    container: view.container,
    unmount: view.unmount,
    retarget: () => view.rerender(row("b")),
    tell: (event: ModelTestEvent) => act(async () => tell(event)),
    finish: (result: Partial<ModelTestResult>) =>
      act(async () => finish({ first_token_ms: null, total_ms: 0, category: null, ...result })),
    fail: (error: unknown) => act(async () => fail(error)),
  };
}

const REQUEST: ModelTestEvent = { kind: "request", system: "My prompt", user: "My question" };
const press = (name: string) => userEvent.click(screen.getByRole("button", { name }));

afterEach(() => {
  cleanup();
  vi.clearAllMocks();
});

describe("ModelTestRow", () => {
  it("shows the request and the stopwatch at once, the reply as it comes, then the times", async () => {
    const test = setup();
    await press("Test Model");
    expect(test.run).toHaveBeenCalledWith("What is a mutex?", expect.any(Function));
    await test.tell(REQUEST);
    expect(screen.getByText("My prompt")).toBeInTheDocument();
    expect(screen.getByText("My question")).toBeInTheDocument();
    expect(screen.getByRole("timer")).toHaveTextContent("0.0 s");
    await act(() => new Promise((resolve) => setTimeout(resolve, 250)));
    expect(screen.getByRole("timer")).toHaveTextContent(/0\.[1-9] s/);

    await test.tell({ kind: "token", text: "A lo" });
    await test.tell({ kind: "token", text: "ck." });
    expect(screen.getByText("A lock.")).toBeInTheDocument();
    await test.finish({ first_token_ms: 810, total_ms: 3204 });
    expect(screen.getByRole("status")).toHaveTextContent("First words 0.81 s · total 3.20 s");
    expect(screen.queryByRole("timer")).not.toBeInTheDocument();
    expectHelpOnEveryControl(test.container);
    await expectNoAxeViolations(test.container);
  });

  it("sends the user's own text, and nothing when it is empty", async () => {
    const test = setup();
    const box = screen.getByRole("textbox", { name: "Test question" });
    await userEvent.clear(box);
    expect(screen.getByRole("button", { name: "Test Model" })).toBeDisabled();
    await userEvent.type(box, "  Why? ");
    await press("Test Model");
    expect(test.run).toHaveBeenCalledWith("Why?", expect.any(Function));
  });

  it("shows the error and the time, and keeps what came before it", async () => {
    const test = setup();
    await press("Test Model");
    await test.tell(REQUEST);
    await test.tell({ kind: "token", text: "A lo" });
    await test.fail("model not found");
    expect(screen.getByRole("alert")).toHaveTextContent("model not found");
    expect(screen.getByRole("status")).toHaveTextContent(/^Total/);
    expect(screen.getByText("A lo")).toBeInTheDocument();
    expect(screen.getByText("My prompt")).toBeInTheDocument();
  });

  it("says when the model wrote nothing", async () => {
    const test = setup();
    await press("Test Model");
    await test.finish({ total_ms: 500 });
    expect(screen.getByRole("alert")).toHaveTextContent("without any text");
  });

  it("stops, and ignores what still arrives", async () => {
    const test = setup();
    await press("Test Model");
    await press("Stop");
    expect(ipc.cancelModelTest).toHaveBeenCalledOnce();
    await test.tell({ kind: "token", text: "Late" });
    await test.fail("The request was cancelled.");
    expect(screen.getByRole("status")).toHaveTextContent(/^Stopped after/);
    expect(screen.queryByText("Late")).not.toBeInTheDocument();
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("another model stops the test and clears its result, but keeps the question", async () => {
    const test = setup();
    await userEvent.type(screen.getByRole("textbox"), " Why?");
    await press("Test Model");
    await test.tell(REQUEST);
    test.retarget();
    expect(ipc.cancelModelTest).toHaveBeenCalledOnce();
    expect(screen.queryByText("My prompt")).not.toBeInTheDocument();
    expect(screen.getByRole("textbox")).toHaveValue("What is a mutex? Why?");
  });

  it("leaving the screen stops a running test only", async () => {
    const test = setup();
    await press("Test Model");
    await test.finish({ total_ms: 1 });
    test.unmount();
    expect(ipc.cancelModelTest).not.toHaveBeenCalled();
    setup();
    await press("Test Model");
    cleanup();
    expect(ipc.cancelModelTest).toHaveBeenCalledOnce();
  });

  it("a paid request is sent only after a yes, every time", async () => {
    const test = setup({ paid: { provider: "OpenAI", model: "gpt" } });
    await press("Test Model");
    expect(screen.getByRole("alertdialog")).toHaveTextContent("OpenAI (gpt)");
    await press("Cancel");
    expect(test.run).not.toHaveBeenCalled();
    await press("Test Model");
    await press("Send");
    expect(test.run).toHaveBeenCalledOnce();
    await test.finish({ total_ms: 1 });
    await press("Test Model");
    expect(screen.getByRole("alertdialog")).toBeInTheDocument();
  });
});
