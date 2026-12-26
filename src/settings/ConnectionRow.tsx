import { CheckCircle, Loader2, Wifi, XCircle } from "lucide-react";
import { useT } from "../i18n";
import { Button, SettingRow } from "../ui";

export type Connection = { status: "idle" | "testing" | "success" } | { status: "error"; message: string };

/** The "Test connection" row of a model tab: the button and what the last check found. */
export function ConnectionRow({
  provider,
  description,
  connection,
  disabled,
  onTest,
}: {
  /** The provider's name. */
  provider: string;
  description: string;
  connection: Connection;
  disabled?: boolean;
  onTest: () => void;
}) {
  const t = useT("settings-llm");
  return (
    <SettingRow
      label={t("connection.test.label")}
      description={description}
      help={{ body: t("connection.test.help", { provider }) }}
      layout="stacked"
    >
      <div className="flex flex-wrap items-center gap-2">
        <Button onClick={onTest} disabled={disabled || connection.status === "testing"}>
          {connection.status === "testing" ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <Wifi className="h-3.5 w-3.5" />}
          {t("connection.test.button")}
        </Button>
        {connection.status === "success" && (
          <div role="status" className="flex items-center gap-1 text-success">
            <CheckCircle className="h-3.5 w-3.5" aria-hidden />
            <span className="text-xs">{t("connection.success")}</span>
          </div>
        )}
        {connection.status === "error" && (
          <div role="alert" className="flex items-center gap-1 text-destructive">
            <XCircle className="h-3.5 w-3.5 shrink-0" aria-hidden />
            <span className="text-xs max-w-[360px]">{connection.message}</span>
          </div>
        )}
      </div>
    </SettingRow>
  );
}
