// The local model that decides which sentences need an answer. Its server is at
// the provider's usual address; a change applies from the next meeting.

import { useEffect, useState } from "react";
import { CheckCircle, Loader2, RefreshCw, Wifi, XCircle } from "lucide-react";
import { CLASSIFIER_TIMEOUT_SECONDS, CLASSIFIER_WINDOW_SECONDS } from "../lib/classifierConfig";
import { getClassifierDefaults, listModels, testLLMConnection } from "../lib/ipc";
import { connectionErrorText, filterChatModels } from "../lib/localModels";
import type { ClassifierDefaults, ClassifierProvider, ModelInfo } from "../lib/types";
import { useT } from "../i18n";
import { useConfigStore } from "../stores/configStore";
import { Button, Notice, Segmented, Select, SettingRow } from "../ui";
import { PromptCard } from "./PromptCard";
import { SettingsSection } from "./SettingsSection";
import { SliderRow } from "./SttWhisperTuning";

// Brand names stay as they are.
const PROVIDERS: { value: ClassifierProvider; label: string }[] = [
  { value: "lm_studio", label: "LM Studio" },
  { value: "ollama", label: "Ollama" },
];

const PROMPT_FIELDS = [
  { field: "prompt", text: "rules" },
  { field: "examples", text: "examples" },
] as const;

type Connection = { status: "idle" | "testing" | "success" } | { status: "error"; message: string };

/** Connection check and model pick. Remounted per provider, so nothing of one server shows for the other. */
function ServerRows() {
  const t = useT("settings-llm");
  const provider = useConfigStore((s) => s.classifier.provider);
  const model = useConfigStore((s) => s.classifier.model);
  const setClassifier = useConfigStore((s) => s.setClassifier);
  const [connection, setConnection] = useState<Connection>({ status: "idle" });
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [modelsLoading, setModelsLoading] = useState(false);
  const [modelsError, setModelsError] = useState("");

  const label = PROVIDERS.find((p) => p.value === provider)?.label ?? provider;
  const server = JSON.stringify({ provider_type: provider });

  async function testConnection() {
    setConnection({ status: "testing" });
    try {
      const reached = await testLLMConnection(server);
      setConnection(reached ? { status: "success" } : { status: "error", message: t("connection.failed") });
    } catch (err) {
      setConnection({ status: "error", message: connectionErrorText(err, t("connection.failed")) });
    }
  }

  async function loadModels() {
    setModelsLoading(true);
    setModelsError("");
    try {
      const all = await listModels(server);
      const chat = filterChatModels(all);
      setModels(chat);
      if (chat.length === 0) setModelsError(all.length > 0 ? t("model.noChatModels") : t("model.noModels"));
    } catch (err) {
      setModelsError(connectionErrorText(err, t("model.loadFailed")));
    } finally {
      setModelsLoading(false);
    }
  }

  const options = models.map((m) => ({ value: m.id, label: m.name }));
  // The saved model shows before the list is loaded.
  if (model && !models.some((m) => m.id === model)) options.unshift({ value: model, label: model });

  return (
    <>
      <SettingRow
        label={t("connection.test.label")}
        description={t("classifier.test.description")}
        help={{ body: t("connection.test.help", { provider: label }) }}
        layout="stacked"
      >
        <div className="flex flex-wrap items-center gap-2">
          <Button onClick={testConnection} disabled={connection.status === "testing"}>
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
      <SettingRow
        label={t("connection.load.label")}
        description={t("connection.load.description")}
        help={{ body: t("connection.load.help", { provider: label }) }}
        layout="stacked"
      >
        <Button onClick={loadModels} disabled={modelsLoading}>
          {modelsLoading ? <Loader2 className="h-3.5 w-3.5 animate-spin" /> : <RefreshCw className="h-3.5 w-3.5" />}
          {t("connection.load.button")}
        </Button>
      </SettingRow>
      <SettingRow
        label={t("model.label")}
        help={{ body: t("classifier.model.help"), defaultValue: t("classifier.model.default") }}
        layout="stacked"
      >
        <div>
          {options.length > 0 && (
            <Select
              label={t("model.label")}
              value={model || null}
              onChange={(id) => setClassifier({ model: id })}
              options={options}
              placeholder={t("model.placeholder")}
              filterable={options.length > 10}
              emptyText={t("model.filterEmpty")}
              className="w-full"
            />
          )}
          {(options.length === 0 || modelsError) && (
            <p className="text-xs text-muted-foreground">
              {modelsError || (modelsLoading ? t("model.loading") : t("model.loadHint"))}
            </p>
          )}
        </div>
      </SettingRow>
    </>
  );
}

/** What the classifier's model and the answers' model on one local server do to each other. */
function SharedServerNotice() {
  const t = useT("settings-llm");
  const { provider, model } = useConfigStore((s) => s.classifier);
  const llmProvider = useConfigStore((s) => s.llmProvider);
  const llmModel = useConfigStore((s) => s.llmModel);

  if (llmProvider !== provider || !model || !llmModel) return null;
  const sameModel = model === llmModel;
  // Ollama queues the requests to one model; LM Studio may unload one model for another.
  if (provider === "ollama" && sameModel) {
    return <Notice tone="warning" text={t("classifier.warning.ollama")} help={t("classifier.warning.ollamaHelp")} />;
  }
  if (provider === "lm_studio" && !sameModel) {
    return <Notice tone="warning" text={t("classifier.warning.lmStudio")} />;
  }
  return null;
}

function Prompts() {
  const t = useT("settings-llm");
  const classifier = useConfigStore((s) => s.classifier);
  const setClassifier = useConfigStore((s) => s.setClassifier);
  const [defaults, setDefaults] = useState<ClassifierDefaults | null>(null);

  useEffect(() => {
    getClassifierDefaults()
      .then(setDefaults)
      .catch((e) => console.warn("[ClassifierSettings] Failed to read the default texts:", e));
  }, []);

  if (!defaults) return null;
  return (
    <SettingsSection title={t("classifier.prompts.title")}>
      {PROMPT_FIELDS.map(({ field, text }) => (
        <PromptCard
          key={field}
          label={t(`classifier.prompts.${text}.label`)}
          description={t(`classifier.prompts.${text}.description`)}
          help={t(`classifier.prompts.${text}.help`)}
          editHelp={t("classifier.prompts.editHelp")}
          value={classifier[field] ?? defaults[field]}
          canReset
          isModified={classifier[field] !== null}
          // The default text is not the user's own: it keeps following NexQ's.
          onSave={(value) => setClassifier({ [field]: value === defaults[field] ? null : value })}
          onReset={() => setClassifier({ [field]: null })}
        />
      ))}
    </SettingsSection>
  );
}

export function ClassifierSettings() {
  const t = useT("settings-llm");
  const classifier = useConfigStore((s) => s.classifier);
  const setClassifier = useConfigStore((s) => s.setClassifier);
  const seconds = (value: number) => t("classifier.seconds", { value });

  return (
    <div className="space-y-6">
      <SettingsSection title={t("classifier.server.title")} description={t("classifier.server.description")}>
        <SettingRow
          label={t("classifier.provider.label")}
          help={{ body: t("classifier.provider.help"), defaultValue: "LM Studio" }}
        >
          <Segmented
            label={t("classifier.provider.label")}
            value={classifier.provider}
            // Each server has its own models.
            onChange={(provider) => {
              if (provider !== classifier.provider) setClassifier({ provider: provider as ClassifierProvider, model: "" });
            }}
            options={PROVIDERS}
          />
        </SettingRow>
        <ServerRows key={classifier.provider} />
        <SharedServerNotice />
      </SettingsSection>

      <SettingsSection title={t("classifier.limits.title")}>
        <SliderRow
          label={t("classifier.window.label")}
          help={{ body: t("classifier.window.help"), defaultValue: seconds(60) }}
          value={classifier.window_seconds}
          display={seconds(classifier.window_seconds)}
          {...CLASSIFIER_WINDOW_SECONDS}
          onChange={(window_seconds) => setClassifier({ window_seconds })}
        />
        <SliderRow
          label={t("classifier.timeout.label")}
          help={{ body: t("classifier.timeout.help"), defaultValue: seconds(2) }}
          value={classifier.timeout_seconds}
          display={seconds(classifier.timeout_seconds)}
          {...CLASSIFIER_TIMEOUT_SECONDS}
          onChange={(timeout_seconds) => setClassifier({ timeout_seconds })}
        />
      </SettingsSection>

      <Prompts />
    </div>
  );
}
