import { useEffect, useRef, useState } from "react";
import { useT } from "../i18n";
import { BackendError } from "../lib/backendMessage";
import { onRenderingSettingsChanged } from "../lib/events";
import { getRenderingSettings, restartApp, setRenderingDisabled } from "../lib/ipc";
import type { RenderingSettings } from "../lib/types";
import { Button, Notice, SettingRow, Switch } from "../ui";

export function RenderingSetting() {
  const t = useT("settings");
  const [settings, setSettings] = useState<RenderingSettings>();
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<"loadFailed" | "saveFailed" | "restartFailed" | BackendError>();
  const changes = useRef(0);

  useEffect(() => {
    let active = true;
    const subscription = onRenderingSettingsChanged((next) => {
      if (!active) return;
      changes.current += 1;
      setSettings(next);
    }).catch(() => undefined);
    void subscription.then(async () => {
      if (!active) return;
      const before = changes.current;
      try {
        const next = await getRenderingSettings();
        if (active && changes.current === before) setSettings(next);
      } catch {
        if (active && changes.current === before) setError("loadFailed");
      }
    });
    return () => {
      active = false;
      void subscription.then((unlisten) => unlisten?.());
    };
  }, []);

  async function save(disabled: boolean) {
    setBusy(true);
    setError(undefined);
    const before = changes.current;
    try {
      const next = await setRenderingDisabled(disabled);
      if (changes.current === before) setSettings(next);
    } catch (reason) {
      setError(reason instanceof BackendError ? reason : "saveFailed");
    } finally {
      setBusy(false);
    }
  }

  async function restart() {
    setBusy(true);
    setError(undefined);
    try {
      await restartApp();
    } catch (reason) {
      setError(reason instanceof BackendError ? reason : "restartFailed");
      setBusy(false);
    }
  }

  const label = t("general.rendering.label");
  return (
    <div>
      <SettingRow
        label={label}
        description={t("general.rendering.description")}
        help={{ body: t("general.rendering.help"), defaultValue: t("common:off") }}
      >
        <Switch
          aria-label={label}
          checked={settings?.saved ?? false}
          disabled={!settings || settings.overridden || busy}
          onChange={(disabled) => void save(disabled)}
        />
      </SettingRow>
      {settings?.overridden && <Notice text={t("general.rendering.overridden")} className="mt-2" />}
      {settings && !settings.overridden && settings.saved !== settings.applied && (
        <Notice
          className="mt-2"
          text={t("general.rendering.restartRequired")}
          actions={
            <Button size="sm" disabled={busy} onClick={() => void restart()}>
              {t("general.rendering.restartNow")}
            </Button>
          }
        />
      )}
      {error && (
        <Notice
          tone="danger"
          className="mt-2"
          text={error instanceof BackendError ? error.message : t(`general.rendering.${error}`)}
        />
      )}
    </div>
  );
}
