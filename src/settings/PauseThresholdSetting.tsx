import { useConfigStore } from "../stores/configStore";
import { formatNumber, useT } from "../i18n";
import { SettingsSection } from "./SettingsSection";
import { SliderRow } from "./SettingRows";

const oneDecimal = (n: number) => formatNumber(n, { minimumFractionDigits: 1, maximumFractionDigits: 1 });

/** Start a new transcript line after this much silence. Applies to every engine. */
export function PauseThresholdSetting() {
  const t = useT("settings-stt");
  const pauseThresholdMs = useConfigStore((s) => s.pauseThresholdMs);
  const setPauseThresholdMs = useConfigStore((s) => s.setPauseThresholdMs);

  return (
    <SettingsSection>
      <SliderRow
        label={t("pause.label")}
        description={t("pause.description")}
        help={{ body: t("pause.help"), defaultValue: t("pause.default") }}
        value={pauseThresholdMs}
        display={t("pause.seconds", { value: oneDecimal(pauseThresholdMs / 1000) })}
        min={500}
        max={5000}
        step={100}
        lowLabel={t("pause.short")}
        highLabel={t("pause.long")}
        onChange={(v) => setPauseThresholdMs(Math.round(v))}
      />
    </SettingsSection>
  );
}
