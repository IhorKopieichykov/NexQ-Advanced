// What the screens that pick a model from a server share.

import type { ModelInfo } from "./types";

// Known embedding-only models: they cannot answer.
const EMBEDDING_ONLY_PATTERNS = [
  "all-minilm", "mxbai-embed", "nomic-embed", "bge-",
  "text-embedding", "snowflake-arctic-embed", "jina-embeddings",
];

export function filterChatModels(models: ModelInfo[]): ModelInfo[] {
  return models.filter(
    (m) => !EMBEDDING_ONLY_PATTERNS.some((p) => m.id.toLowerCase().includes(p))
  );
}

/** Tauri rejects with the backend's text as a plain string, not an Error. */
export function connectionErrorText(err: unknown, fallback: string): string {
  const raw = typeof err === "string" ? err : err instanceof Error ? err.message : "";
  return raw.replace(/^Connection test failed:\s*/, "").trim() || fallback;
}
