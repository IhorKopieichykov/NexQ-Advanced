// Review-only: the "docs" profile of the browser stub (index.html?stub=1&docs=1, see sweepStub.ts), used to retake the
// Settings screenshots of the user guide. A clean, invented setup: no real device, account or app names, no keys.
//   - the speech engines on this PC are downloaded (Parakeet is the one in use), the cloud ones show their key state
//   - OpenAI (gpt-4o) answers, Ollama is running with two models, LM Studio is not, Claude (CLI) is signed in, the other CLI agents are not installed
//   - the Audio page shows a USB microphone and the laptop speakers; Translation is LLM translation into Spanish (OPUS-MT has models, not in use)
//   - Settings has a few saved choices (tone, format, noise preset, Interview scenario) so no page looks untouched
// Dev builds only: main.tsx loads sweepInstall behind import.meta.env.DEV, so none of this reaches a release.

import type { ModelTestEvent, ModelTestResult, SttTestEvent, SttTestResult } from "../lib/types";
import { NOT_HANDLED } from "./recognizeStub";

type Json = Record<string, unknown>;

const MB = 1_000_000;

/** Device names of the profile (the same lists answer `list_audio_devices`, see sweepStub.ts). */
export const DOCS_MIC = "Microphone (USB Audio Device)";
export const DOCS_SPEAKERS = "Speakers (Realtek(R) Audio)";

export const docsOn = (params: URLSearchParams): boolean => params.get("docs") === "1";

/** Keys the docs profile has "stored" (the value of `get_api_key` is a placeholder). */
const KEYS = new Set(["openai", "deepgram"]);

function modelOf(engine: string, id: string, name: string, bytes: number, accuracy: number, speed: number, downloaded: boolean) {
  return {
    definition: {
      engine, model_id: id, display_name: name, size_bytes: bytes, accuracy_rating: accuracy, speed_rating: speed,
      info: null, custom: false,
    },
    is_downloaded: downloaded,
  };
}

const ENGINES = [
  { engine: "parakeet_tdt", name: "Parakeet TDT", description: "Best accuracy, offline, multilingual", models: [modelOf("parakeet_tdt", "parakeet-tdt-0.6b-v3-int8", "Parakeet TDT 0.6B v3 (int8, best accuracy)", 466 * MB, 5, 3, true)] },
];

function opusModel(source: string, sourceName: string, target: string, targetName: string, downloaded: boolean, active: boolean) {
  return {
    definition: {
      model_id: `opus-mt-${source}-${target}`, display_name: `${sourceName} to ${targetName}`, source_lang: source, source_name: sourceName,
      target_lang: target, target_name: targetName, size_bytes: 310 * MB, encoder_url: "", decoder_url: "", tokenizer_url: "", config_url: "",
      quality_rating: 4, target_prefix: "",
    },
    is_downloaded: downloaded,
    is_active: active,
  };
}

const OPUS = [
  opusModel("en", "English", "es", "Spanish", true, true),
  opusModel("en", "English", "fr", "French", true, false),
  opusModel("en", "English", "de", "German", false, false),
  opusModel("es", "Spanish", "en", "English", false, false),
];

const LANGUAGES = [
  { code: "en", name: "English" }, { code: "es", name: "Spanish" }, { code: "fr", name: "French" }, { code: "de", name: "German" },
  { code: "pt", name: "Portuguese" }, { code: "ja", name: "Japanese" },
];

function cliStatus(kind: string) {
  const claude = kind === "claude_cli";
  return {
    kind, installed: claude, binary_path: claude ? "C:\\Users\\demo\\.local\\bin\\claude.exe" : null, version: claude ? "2.1.300" : null,
    auth: claude ? { logged_in: true, auth_method: "claude.ai", subscription_type: "pro", email: null, login: "subscription" } : null,
    npm_only: false, required_version: null, tested_release: null,
  };
}

const RAG_CONFIG = {
  enabled: true, embedding_model: "bge-m3", ollama_url: "http://localhost:11434", batch_size: 32, chunk_size: 512, chunk_overlap: 64,
  splitting_strategy: "recursive", top_k: 5, search_mode: "hybrid", similarity_threshold: 0.4, semantic_weight: 0.85, include_transcript: true,
  embedding_dimensions: 1024,
};

/** Saved choices of the profile, over `SWEEP_STORE`. */
export function docsStoreDefaults(params: URLSearchParams): Record<string, unknown> {
  if (!docsOn(params)) return {};
  return {
    sttProvider: "parakeet_tdt",
    sttLanguage: "en-US",
    llmProvider: "openai",
    llmModel: "gpt-4o",
    verifiedCloudProviders: ["openai", "deepgram"],
    contextStrategy: "local_rag",
    noisePreset: "quiet_office",
    confidenceThreshold: 0.7,
    confidenceHighlightEnabled: true,
    defaultScenarioId: "interview",
    meetingAudioConfig: {
      you: { role: "You", device_id: DOCS_MIC, is_input_device: true, stt_provider: "parakeet_tdt" },
      them: { role: "Them", device_id: DOCS_SPEAKERS, is_input_device: false, stt_provider: "parakeet_tdt" },
      recording_enabled: true,
    },
    ai_action_configs: {
      instructionPresets: { tone: "Professional", format: "bullets", length: "standard", opinion: null },
      customInstructions: "I lead a small product team. Keep answers short and name the source when you quote a document.",
    },
    // translation-config.json shares this store in the stub
    provider: "llm",
    targetLang: "es",
    sourceLang: "auto",
    displayMode: "inline",
    selectionToolbarEnabled: true,
    cacheEnabled: true,
  };
}

/** Test Model: the request, the whole reply, then the times. */
function modelTest(args: Json, user: string, text: string, result: ModelTestResult): ModelTestResult {
  const { onmessage } = args.onEvent as { onmessage: (event: ModelTestEvent) => void };
  onmessage({ kind: "request", system: "You help a candidate in a live job interview.", user });
  onmessage({ kind: "token", text });
  return result;
}

/** Test Speech: a sentence that grows, until Stop. */
let endSpeechTest = () => {};
function speechTest(args: Json): Promise<SttTestResult> {
  const { onmessage } = args.onEvent as { onmessage: (event: SttTestEvent) => void };
  const words = "What is the difference between a process and a thread?".split(" ");
  let said = 0;
  onmessage({ kind: "listening" });
  const timer = window.setInterval(() => {
    onmessage({ kind: "level", level: 0.1 + 0.1 * (said % 3), sound: true });
    if (said < words.length) onmessage({ kind: "line", id: "1", text: words.slice(0, ++said).join(" ") });
  }, 200);
  return new Promise((resolve) => {
    endSpeechTest = () => {
      window.clearInterval(timer);
      resolve({ limit_reached: false });
    };
  });
}

/** Answers what the Settings pages ask while the docs profile is on; anything else is left to the caller (`NOT_HANDLED`). */
export function docsStub(cmd: string, args: Json, params: URLSearchParams): unknown {
  if (!docsOn(params)) return NOT_HANDLED;
  switch (cmd) {
    case "has_api_key":
      return KEYS.has(args.provider as string);
    case "get_api_key":
      return KEYS.has(args.provider as string) ? "demo-placeholder-key-0000000000000000" : null;
    case "test_llm_connection": {
      let kind = "";
      try {
        kind = (JSON.parse(args.provider as string) as { provider_type?: string }).provider_type ?? "";
      } catch {
        kind = String(args.provider ?? "");
      }
      return kind === "ollama" || kind === "openai";
    }
    case "get_classifier_defaults":
      return { prompt: "Name the category of the TARGET sentence.", examples: "TARGET: What is a deadlock?" };
    case "test_classifier_model":
      return modelTest(args, `CONTEXT:\n(none)\n\nPREVIOUS: (none)\n\nTARGET: ${args.sentence}`, '{"category": "technical_knowledge", "continues": false}', {
        first_token_ms: null, total_ms: 420, category: "technical_knowledge",
      });
    case "test_llm_model":
      return modelTest(args, `## Detected Question\n${args.question}`, "A process has its own memory. Threads share the memory of their process.", {
        first_token_ms: 640, total_ms: 2850, category: null,
      });
    case "test_stt":
      return speechTest(args);
    case "stop_stt_test":
      return endSpeechTest();
    case "list_models": {
      const provider = args.provider as string;
      if (provider === "ollama") {
        return JSON.stringify([
          { id: "llama3.2:3b", name: "llama3.2:3b", provider, context_window: 131_072 },
          { id: "qwen3:8b", name: "qwen3:8b", provider, context_window: 40_960 },
        ]);
      }
      if (provider === "openai") {
        return JSON.stringify([
          { id: "gpt-4o", name: "gpt-4o", provider, context_window: 128_000 },
          { id: "gpt-4o-mini", name: "gpt-4o-mini", provider, context_window: 128_000 },
        ]);
      }
      return "[]";
    }
    case "cli_agent_status":
      return cliStatus(args.kind as string);
    case "list_local_stt_engines":
      return JSON.stringify(ENGINES);
    case "get_rag_config":
      return JSON.stringify(RAG_CONFIG);
    case "get_rag_status":
      return JSON.stringify({ total_files: 3, indexed_files: 3, total_chunks: 148, total_tokens: 61_200, last_indexed_at: new Date(Date.now() - 3_600_000).toISOString() });
    case "test_ollama_embedding_connection":
      return JSON.stringify({ connected: true, models: ["bge-m3"] });
    case "list_opus_mt_models":
      return JSON.stringify(OPUS);
    case "get_translation_languages":
      return LANGUAGES;
    case "get_export_folder":
      return { folder: null };
    default:
      return NOT_HANDLED;
  }
}
