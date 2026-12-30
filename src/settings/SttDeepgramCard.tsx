// The Deepgram settings card of the STT tab: the model, and how it writes. Speakers and keyterms are not
// set here (one setting for every engine).

import { useConfigStore } from "../stores/configStore";
import { formatNumber, useT } from "../i18n";
import { SettingRow } from "../ui";
import { cn } from "../lib/utils";
import { DEEPGRAM_MODELS } from "../lib/deepgramConfig";
import type { DeepgramConfig } from "../lib/types";
import { TruncatedText } from "../ui/TruncatedText";
import { SettingsSection } from "./SettingsSection";
import { KeytermsFromVocabularyRow } from "./KeytermsFromVocabularyRow";
import { SpeakersLinkRow } from "./SpeakersLinkRow";
import { ToggleRow } from "./SettingRows";

export function DeepgramAdvancedSettings() {
  const t = useT("settings-stt");
  const deepgramConfig = useConfigStore((s) => s.deepgramConfig);
  const setDeepgramConfig = useConfigStore((s) => s.setDeepgramConfig);

  const update = (change: Partial<DeepgramConfig>) => setDeepgramConfig({ ...deepgramConfig, ...change });
  const price = (n: number) => t("deepgram.perMin", { price: formatNumber(n, { minimumFractionDigits: 4, maximumFractionDigits: 4 }) });

  return (
    <SettingsSection title={t("deepgram.title")}>
      <SettingRow
        layout="stacked"
        label={t("deepgram.model.label")}
        help={{ body: t("deepgram.model.help"), defaultValue: t("deepgram.model.default") }}
      >
        <div role="radiogroup" aria-label={t("deepgram.model.label")} className="grid grid-cols-1 gap-1.5 sm:grid-cols-2">
          {DEEPGRAM_MODELS.map((m) => {
            const selected = deepgramConfig.model === m.id;
            return (
              <button
                key={m.id}
                type="button"
                role="radio"
                aria-checked={selected}
                data-model={m.id}
                onClick={() => update({ model: m.id })}
                className={cn(
                  "ui-focus flex min-w-0 flex-col items-start rounded-lg border px-3 py-2 text-left transition-all",
                  selected
                    ? "border-primary bg-primary/10 ring-1 ring-primary/20"
                    : "border-border/30 hover:border-border/60 hover:bg-accent/40",
                )}
              >
                <TruncatedText text={m.label} className={cn("max-w-full text-xs font-semibold", selected ? "text-primary" : "text-foreground")} />
                <span className="ui-meta mt-0.5 text-muted-foreground/80">{t(`deepgram.model.desc.${m.id}`)}</span>
                <span className="ui-meta mt-0.5 font-mono text-info">{price(m.costPerMin)}</span>
              </button>
            );
          })}
        </div>
      </SettingRow>

      <div className="rounded-lg border border-info/20 bg-info/5 px-3 py-2">
        <p className="text-xs text-foreground/90">{t("deepgram.flux.main")}</p>
        <p className="ui-meta mt-1 text-muted-foreground/80">{t("deepgram.flux.caveat")}</p>
      </div>

      {/* Keyterms come from the Vocabulary (one list for every engine) */}
      <KeytermsFromVocabularyRow />

      <SpeakersLinkRow />
      <ToggleRow
        label={t("deepgram.numerals.label")}
        description={t("deepgram.numerals.description")}
        help={{ body: t("deepgram.numerals.help"), defaultValue: t("deepgram.numerals.default") }}
        checked={deepgramConfig.numerals}
        onChange={(numerals) => update({ numerals })}
      />
      <ToggleRow
        label={t("deepgram.profanity.label")}
        description={t("deepgram.profanity.description")}
        help={{ body: t("deepgram.profanity.help"), defaultValue: t("deepgram.profanity.default") }}
        checked={deepgramConfig.profanity_filter}
        onChange={(profanity_filter) => update({ profanity_filter })}
      />
    </SettingsSection>
  );
}
