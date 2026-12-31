// The local model that decides which sentences need an answer. Its server is at
// the provider's usual address; a change applies from the next meeting.

import { useEffect, useState } from "react";
import { Server } from "lucide-react";
import { CLASSIFIER_TIMEOUT_SECONDS, CLASSIFIER_WINDOW_SECONDS } from "../lib/classifierConfig";
import { getClassifierDefaults, listModels, testClassifierModel, testLLMConnection } from "../lib/ipc";
import { connectionErrorText, filterChatModels } from "../lib/localModels";
import type { ClassifierDefaults, ModelInfo, ModelTestResult } from "../lib/types";
import { useT } from "../i18n";
import { useConfigStore } from "../stores/configStore";
import { Notice } from "../ui";
import { ConnectionRow, type Connection } from "./ConnectionRow";
import { InUseBanner } from "./InUseBanner";
import { LOCAL_PROVIDER_NAMES, LOCAL_PROVIDERS, localHint, localStatus, useLocalReach, type LocalProvider } from "./localProviders";
import { ModelSection } from "./ModelSection";
import { ModelTestRow } from "./ModelTestRow";
import { PromptCard } from "./PromptCard";
import { ProviderCard } from "./ProviderCard";
import { SettingsSection } from "./SettingsSection";
import { SliderRow } from "./SettingRows";

/** What the test offers to send; English, like the prompts. */
const SAMPLE_SENTENCE = "Can you explain how an index speeds up a query?";

const PROMPT_FIELDS = [
  { field: "prompt", text: "rules" },
  { field: "examples", text: "examples" },
] as const;

/** Connection check of the chosen server. Remounted per provider, so one server's result never shows for the other. */
function ClassifierConnection({ onReached }: { onReached: (provider: LocalProvider, up: boolean) => void }) {
  const t = useT("settings-llm");
  const provider = useConfigStore((s) => s.classifier.provider);
  const [connection, setConnection] = useState<Connection>({ status: "idle" });

  async function testConnection() {
    setConnection({ status: "testing" });
    try {
      const reached = await testLLMConnection(JSON.stringify({ provider_type: provider }));
      onReached(provider, reached);
      setConnection(reached ? { status: "success" } : { status: "error", message: t("connection.failed") });
    } catch (err) {
      onReached(provider, false);
      setConnection({ status: "error", message: connectionErrorText(err, t("connection.failed")) });
    }
  }

  return (
    <ConnectionRow
      provider={LOCAL_PROVIDER_NAMES[provider]}
      description={localHint(t, provider)}
      connection={connection}
      onTest={testConnection}
    />
  );
}

/** The model block of the chosen server. Remounted per provider, as its list is that server's. */
function ClassifierModel() {
  const t = useT("settings-llm");
  const provider = useConfigStore((s) => s.classifier.provider);
  const model = useConfigStore((s) => s.classifier.model);
  const setClassifier = useConfigStore((s) => s.setClassifier);
  const [models, setModels] = useState<ModelInfo[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");

  async function loadModels() {
    setLoading(true);
    setError("");
    try {
      const all = await listModels(JSON.stringify({ provider_type: provider }));
      const chat = filterChatModels(all);
      setModels(chat);
      if (chat.length === 0) setError(all.length > 0 ? t("model.noChatModels") : t("model.noModels"));
    } catch (err) {
      setError(connectionErrorText(err, t("model.loadFailed")));
    } finally {
      setLoading(false);
    }
  }

  return (
    <ModelSection
      provider={LOCAL_PROVIDER_NAMES[provider]}
      saved={model}
      savedLabel={t("model.selected.label")}
      savedHelp={t("classifier.model.help")}
      options={models.map((m) => ({ value: m.id, label: m.name }))}
      value={model}
      onSelect={(id) => setClassifier({ model: id })}
      onLoad={loadModels}
      loading={loading}
      error={error}
    >
      <ModelTestRow
        target={model}
        help={t("classifier.test.help")}
        inputLabel={t("classifier.test.sentence")}
        sample={SAMPLE_SENTENCE}
        disabled={!model}
        run={(sentence, onEvent) => testClassifierModel(useConfigStore.getState().classifier, sentence, onEvent)}
        verdict={(result) => <TestVerdict result={result} />}
      />
      <SharedServerNotice />
    </ModelSection>
  );
}

/** What a meeting would make of the tested reply. */
function TestVerdict({ result }: { result: ModelTestResult }) {
  const t = useT("settings-llm");
  const timeout = useConfigStore((s) => s.classifier.timeout_seconds);
  return (
    <>
      {result.category ? (
        <p className="text-xs text-foreground">{t("classifier.test.category", { category: result.category })}</p>
      ) : (
        <p role="alert" className="text-xs text-destructive">{t("classifier.test.unreadable")}</p>
      )}
      {result.total_ms > timeout * 1000 && (
        <p role="status" className="text-xs text-warning">
          {t("classifier.test.slow", { limit: t("classifier.seconds", { value: timeout }) })}
        </p>
      )}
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
  const [reach, setReach] = useLocalReach();
  const seconds = (value: number) => t("classifier.seconds", { value });
  const inUse = t("banner.inUse", { provider: LOCAL_PROVIDER_NAMES[classifier.provider] });

  return (
    <div className="space-y-6">
      <InUseBanner
        title={`${inUse} · ${classifier.model || t("banner.noModel")}`}
        note={classifier.model ? t("classifier.banner.sorting") : t("classifier.banner.setupHint")}
      />

      <SettingsSection title={t("classifier.providers.title")} description={t("classifier.providers.description")}>
        <div className="grid grid-cols-4 gap-2.5">
          {LOCAL_PROVIDERS.map((provider) => (
            <ProviderCard
              key={provider}
              name={LOCAL_PROVIDER_NAMES[provider]}
              icon={<Server className="h-3.5 w-3.5 text-muted-foreground" />}
              detail={t(`providers.${provider}.description`)}
              help={t(`providers.${provider}.help`)}
              status={localStatus(t, reach[provider])}
              // Picking a card here is using it: there is no separate "Use" step.
              inUse={classifier.provider === provider}
              viewing={classifier.provider === provider}
              onClick={() => setClassifier({ provider })}
            />
          ))}
        </div>
        <ClassifierConnection
          key={classifier.provider}
          onReached={(provider, up) => setReach((prev) => ({ ...prev, [provider]: up ? "up" : "down" }))}
        />
      </SettingsSection>

      <ClassifierModel key={classifier.provider} />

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
