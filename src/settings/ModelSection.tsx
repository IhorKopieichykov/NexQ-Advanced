import type { ReactNode } from "react";
import { Loader2, RefreshCw } from "lucide-react";
import { useT } from "../i18n";
import { Button, Select, SettingRow, type SelectOption } from "../ui";
import { SettingsSection } from "./SettingsSection";

/**
 * The "Model" block of a model tab: the saved model, which shows without asking the server,
 * and the server's list to pick another one from.
 */
export function ModelSection({
  provider,
  saved,
  savedLabel,
  savedHelp,
  options,
  value,
  onSelect,
  onLoad,
  loading,
  loadDisabled,
  error,
  catalog,
  children,
}: {
  /** The provider's name. */
  provider: string;
  /** "" when none is saved. */
  saved: string;
  savedLabel: string;
  savedHelp: string;
  /** The loaded list; empty before it is asked for. */
  options: SelectOption[];
  value: string;
  onSelect: (model: string) => void;
  onLoad: () => void;
  loading: boolean;
  loadDisabled?: boolean;
  error: string;
  /** A provider's own way to pick, in place of the select. */
  catalog?: ReactNode;
  /** Rows under the list (a warning). */
  children?: ReactNode;
}) {
  const t = useT("settings-llm");
  const listLabel = t("connection.load.label");
  const hint = !catalog && options.length === 0 && !error;

  return (
    <SettingsSection title={t("model.title")}>
      <SettingRow label={savedLabel} help={{ body: savedHelp }}>
        <span className="ui-body break-all text-foreground">{saved || t("model.none")}</span>
      </SettingRow>
      <SettingRow
        label={listLabel}
        description={t("connection.load.description")}
        help={{ body: t("connection.load.help", { provider }) }}
        layout="stacked"
      >
        <div className="flex flex-col items-start gap-2">
          <Button onClick={onLoad} disabled={loading || loadDisabled}>
            {loading ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <RefreshCw className="h-3.5 w-3.5" />}
            {t("connection.load.button")}
          </Button>
          {!catalog && options.length > 0 && (
            <Select
              label={listLabel}
              value={value || null}
              onChange={onSelect}
              options={options}
              placeholder={t("model.placeholder")}
              filterable={options.length > 10}
              emptyText={t("model.filterEmpty")}
              className="w-full"
            />
          )}
          {(hint || error) && (
            <p className="text-xs text-muted-foreground">
              {error || (loading ? t("model.loading") : t("model.loadHint"))}
            </p>
          )}
        </div>
      </SettingRow>
      {catalog && <div>{catalog}</div>}
      {children}
    </SettingsSection>
  );
}
