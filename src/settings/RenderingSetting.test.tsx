import { cleanup, render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { RenderingSettings } from "../lib/types";
import { RenderingSetting } from "./RenderingSetting";

const ipc = vi.hoisted(() => ({
  getRenderingSettings: vi.fn<() => Promise<RenderingSettings>>(),
  setRenderingDisabled: vi.fn<(disabled: boolean) => Promise<RenderingSettings>>(),
  restartApp: vi.fn<() => Promise<void>>(),
}));
vi.mock("../lib/ipc", () => ipc);
vi.mock("../lib/events", () => ({ onRenderingSettingsChanged: async () => () => {} }));

const initial = { saved: false, applied: false, overridden: false };

beforeEach(() => {
  vi.resetAllMocks();
  ipc.getRenderingSettings.mockResolvedValue(initial);
  ipc.setRenderingDisabled.mockImplementation(async (saved) => ({ ...initial, saved }));
  ipc.restartApp.mockResolvedValue(undefined);
});
afterEach(cleanup);

async function openSetting() {
  render(<RenderingSetting />);
  const control = screen.getByRole("switch", { name: "Disable accelerated rendering" });
  await waitFor(() => expect(control).toBeEnabled());
  return control;
}

it("offers a restart after saving and removes the notice when the change is reversed", async () => {
  const user = userEvent.setup();
  const control = await openSetting();
  await user.click(control);
  expect(await screen.findByText("Restart NexQ to apply this change.")).toBeInTheDocument();
  expect(ipc.setRenderingDisabled).toHaveBeenLastCalledWith(true);
  expect(ipc.restartApp).not.toHaveBeenCalled();

  await user.click(control);
  await waitFor(() => expect(screen.queryByRole("button", { name: "Restart now" })).not.toBeInTheDocument());
  expect(control).toHaveAttribute("aria-checked", "false");
});

it("uses the existing restart command only when asked", async () => {
  const user = userEvent.setup();
  const control = await openSetting();
  await user.click(control);
  await user.click(await screen.findByRole("button", { name: "Restart now" }));
  expect(ipc.restartApp).toHaveBeenCalledOnce();
});

it("keeps the previous choice and reports a failed save", async () => {
  ipc.setRenderingDisabled.mockRejectedValue(new Error("disk full"));
  const control = await openSetting();
  await userEvent.click(control);
  expect(await screen.findByRole("alert")).toHaveTextContent("Couldn't save the rendering setting.");
  expect(control).toHaveAttribute("aria-checked", "false");
  expect(screen.queryByRole("button", { name: "Restart now" })).not.toBeInTheDocument();
});

it("explains when graphics options set at launch take precedence", async () => {
  ipc.getRenderingSettings.mockResolvedValue({ ...initial, overridden: true });
  render(<RenderingSetting />);
  expect(await screen.findByText("Graphics options set at launch override this setting.")).toBeInTheDocument();
  expect(screen.getByRole("switch")).toBeDisabled();
});
