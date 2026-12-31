# NexQ Architecture

This document explains how NexQ is put together, for contributors who want to find their way around the code. For setup and day-to-day commands, see [DEVELOPMENT.md](DEVELOPMENT.md).

## Overview

NexQ is a [Tauri 2](https://v2.tauri.app/) desktop app made of two processes:

- **Rust backend** (`src-tauri/src/`, tokio async runtime): audio capture, speech-to-text, LLM streaming, prompt assembly, RAG, translation, SQLite, credentials, tray and updater.
- **React frontend** (`src/`, React 18 + TypeScript + Vite, rendered in WebView2 on Windows and WKWebView on macOS): all UI and the state in Zustand stores.

They talk over Tauri IPC: the frontend **invokes commands** and the backend **emits events**.

```mermaid
flowchart LR
  subgraph Frontend["Frontend (React, one instance per window)"]
    UI[Components] --> Stores[Zustand stores]
    Hooks[Hooks] --> Stores
    IPC[lib/ipc.ts]
    EV[lib/events.ts]
  end
  subgraph Backend["Backend (Rust, tokio)"]
    CMD[commands/*] --> STATE[AppState managers]
    STATE --> AUDIO[audio] & STT[stt] & INTEL[intelligence] & LLM[llm] & RAG[rag] & DB[(SQLite)] & CRED[credentials]
  end
  UI --> IPC -- "invoke()" --> CMD
  STATE -- "app_handle.emit()" --> EV --> Hooks
```

## Windows

Defined in `src-tauri/tauri.conf.json`, both loading the same frontend bundle:

| Label | Size | Purpose |
|---|---|---|
| `launcher` | 900x650 in the config; opens at min(1180x740, 92% of the work area) the first time, then where you left it | Main window: workspaces (list, chat and Library), meeting details, settings, setup |
| `overlay` | 500x700 | In-meeting window: always on top, transparent, the dockable panels (transcript, assistant, notes, brief, talking points and more) |

Both windows remember their size and place (`src/lib/windowPlacement.ts` and `placementController.ts`: a place per set of monitors (told apart by each monitor's bounds and scale, not by work areas), the last six kept, maximised included; never saved while hidden, minimised or while the monitors change, and always clamped to a connected monitor; `windowReset.ts` and the tray item put both back on one screen). Each window runs its **own JavaScript context with its own store instances**. State that must be shared crosses windows through backend events (for example `transcript_changed`, `nexq:meeting_ended`) and through settings persisted by the backend. A detached Dev Log window (`?view=devlog`) can also be opened from the overlay. A system tray (`src-tauri/src/tray/`) controls meetings and windows.

## The meeting pipeline

```mermaid
flowchart LR
  MIC[Mic: You] --> CAP[audio capture + VAD]
  SYS[System audio: Them] --> CAP
  CAP --> REC[recorder: WAV]
  CAP --> STTR[STT router]
  STTR --> ACC[segment accumulator]
  ACC --> TR[live transcript: lines and speakers]
  TR -- "transcript_changed" --> FE[Windows: transcript as shown]
  FE -- "edit_live_transcript" --> TR
  TR --> SQL[(SQLite)]
  STTR --> SEN[sentences]
  SEN -- "Them" --> CLS[classifier: local LLM]
  CLS --> Q[questions + answer queue] -- "live_question_queue" --> FE
  Q --> PB[prompt assembly + context / RAG]
  FE -- "generate_assist" --> PB
  TR --> PB
  PB --> LLMR[LLM router] -- "llm_stream_*" --> FE
```

1. **Audio capture** (`src-tauri/src/audio/`). Two independent parties: the microphone ("You", `mic_capture.rs`) and system output ("Them", `system_capture.rs`, a cpal loopback stream; WASAPI on Windows). Audio is resampled (`resampler.rs`), gated by voice activity detection (`vad.rs`), optionally recorded to WAV (`recorder.rs`) and measured for level meters (`audio_level` events). Each party has its own mute flag in `AppState`; muting stops STT but not recording or levels. Each side runs on its own thread (`capture_supervisor.rs`) that owns its stream and reopens it, on the chosen device or else the default one, when cpal reports the device lost or changed; it reports `audio_capture_status` events (and `audio_capture_stopped` once every side has stopped) and never touches the recorder, STT or the other side.
2. **Speech-to-text** (`src-tauri/src/stt/`). Providers implement the `STTProvider` trait (`provider.rs`) and are created per party by `factory.rs`; `catalog.rs` holds what is known about the providers and their models. Parakeet TDT lives in `stt/local/`, Deepgram and Cartesia in `stt/cloud/`; model downloads are handled by `stt/local/downloads/`. Every provider sends the same events (`SttEvent`): a transcript line, interim or final, and the state of the speaker's turn. Deepgram Flux and Cartesia report turns themselves; for Parakeet (`local/parakeet/`) `local/buffered/`, described below, works them out. Recordings (`src-tauri/src/import/`) and voice notes (`src-tauri/src/voice_note/`) don't use the meeting providers: they run Parakeet with the plain segmenter (`local/clips.rs`) or send the file to Deepgram's Nova-3.

   In a meeting `local/buffered/` recognizes the open turn again and again, so the model can still correct itself. Silero VAD finds speech and pauses, Parakeet writes the text, Smart Turn judges by the sound whether the speaker has finished, and `transcriber.rs` decides:

   - **A sentence is ready** once words follow it and its end stays in place for two runs, or three if its words changed or Smart Turn said "not finished" there. Its audio is then cut off.
   - **At a pause** the last sentence goes on at once if Smart Turn says "finished" and the text ends with a mark. A question also goes on after 1 s of silence.
   - **The turn ends** after 0.6 s of silence in the first case, otherwise after 4 s.
   - **A long sentence** is cut at a pause from 15 s on, without ending it; 30 s is the hard limit.

3. **Segmentation.** `pipeline/side/segment_accumulator.rs` merges partial results into paragraphs using the configurable pause threshold, and hands every line, interim or final, to its side's subscribers (`pipeline/side/subscribers.rs`): the live transcript, the intelligence engine and the live helpers.
4. **Live transcript** (`src-tauri/src/transcript/`). The backend owns the running meeting's transcript and speakers; the windows only show them. `lines.rs` has the rules for interim and final lines, `people.rs` the names and voice matches, `mod.rs` who a line is shown as (the voice heard, then the user's corrections and joined people), and `saving.rs` what is saved and when. `live.rs` is the shared copy every side writes into. None of it knows about Tauri or the database: `commands/live_transcript_commands.rs` connects them. A window loads everything once with `get_live_transcript`, follows the numbered `transcript_changed` events (`src/lib/liveTranscript.ts` loads again when one was missed) and sends what the user does with the speakers as `edit_live_transcript`. A line is saved as soon as it is final, and again when it grows or goes to someone else. The speakers are saved when the meeting ends. If a line can't be saved then, the meeting stays open.
5. **Questions** (`src-tauri/src/pipeline/`). `meeting.rs` turns both sides' speech into sentences with the talk before them. While Question Detection is on, the other side's sentences go to the classifier, a local model in Ollama or LM Studio, which gives each a category and says whether it continues the previous one. The model judges only the meaning; the code decides what follows from it.
   - `questions/queue.rs` judges one sentence at a time and tells when the classifier stops answering. A failed call counts as "answer it": an extra answer is better than a missed question.
   - `questions/list.rs` holds the meeting's questions, joins the pieces of a cut one and keeps the order of the answers.
   - `live_answers/` answers them. `queue.rs` is plain state: what waits, what runs and what comes next. What the user asks for goes before the questions and stops nothing. `dispatcher.rs` starts the next answer whenever fewer run than Parallel answers allows, and each runs as a task of its own (`run.rs`), with its own request id, cancel token (`intelligence/generations.rs`) and outcome. An automatic answer is limited to 10 s and 512 tokens. In the log, every line an answer writes starts with its name, such as `<s3/1f2e3d4c>`: the question or action and the start of the request id. The commands of the windows are in `commands/question_queue_commands.rs`. The windows only show the state they get with `live_question_queue`; `live_answer_finished` tells how an answer ended.
   - `intelligence/interview.rs` has the categories and, for the built-in Interview scenario, what each one changes in the prompt: instructions, documents, earlier answers.

   How to change the categories or the prompt is in [Changing how questions are found](contributing-question-detection.md).
6. **Intelligence** (`src-tauri/src/intelligence/`). `context_scope.rs` resolves which part of the transcript an action uses; `context_builder.rs` and `prompt_templates.rs` assemble the prompt from the transcript, the active scenario (pushed by the frontend with `set_active_scenario`), loaded documents and RAG results. User actions (Assist, What to Say, Recap, Ask, summaries, action items and so on) all go through the `generate_assist` command. The old word-list detector (`question_detector.rs`, `question_packs.rs`) is no longer used.
7. **LLM** (`src-tauri/src/llm/`). Providers implement a common streaming trait (`provider.rs`) behind a router (`llm/mod.rs`): OpenAI-compatible endpoints (`openai_compat.rs`, used for OpenAI, Groq, LM Studio and OpenRouter), Anthropic, Gemini (plus `gemini_cache.rs` for Gemini Context Cache), Ollama, and custom endpoints (`custom.rs`, SSE or NDJSON). Tokens stream to the UI as `llm_stream_start`, `llm_stream_token`, `llm_stream_thinking`, `llm_stream_sources`, `llm_stream_end` and `llm_stream_error`, scoped by request id so concurrent requests and cancellation (`cancel_generation`) stay separate.
8. **Claude CLI provider** (`src-tauri/src/llm/cli_agent/`). Uses the user's own Claude subscription by running the local `claude` CLI as a persistent hidden child process speaking the stream-json protocol (`session.rs`, `protocol.rs`), with tools disabled (`command.rs`). `manager.rs` keeps warm per-meeting sessions and sends only transcript deltas; `detect.rs` finds the CLI and checks the login; `routing.rs` decides when to fall back. Status is reported through `agent_session_status` and `agent_fallback` events.

## Supporting subsystems

| Module | Responsibility |
|---|---|
| `rag/` | Local RAG: documents split into sections and blocks by the shape of their lines (`outline.rs`), live transcripts by size (`chunker.rs`), embeddings through Ollama (`embedder.rs`), SQLite FTS5 keyword search (`fts_store.rs`), cosine-similarity vectors (`vector_store.rs`), hybrid `search.rs`, and live transcript indexing. Progress is reported with `rag_index_progress` and never blocks the UI. |
| `context/` | Loading context documents (PDF with a fallback extractor, DOCX, TXT, MD) and token counting. |
| `translation/` | Translation router: DeepL, Google, Microsoft, LLM-based, and offline OPUS-MT models. |
| `db/` | SQLite via rusqlite (`nexq.db`), with versioned migrations in `migrations.rs`. Tables cover meetings, transcript segments, speakers, bookmarks, action items, topic sections, translations, meeting chat, context resources and RAG sections/chunks/embeddings. |
| `credentials/` | API keys in the OS credential store: Windows Credential Manager (`windows_cred.rs`); macOS Keychain (`macos_keychain.rs`); the Secret Service on Linux (`linux_secret_service.rs`). Keys never go into settings files or the database. |
| `commands/` | One module per feature area exposing `#[command]` functions; all are registered in `lib.rs`. |
| `tray/` | Tray icon, menu and tooltip state. |
| `commands/updater_commands.rs` | Discord-style updater: background download, Ed25519-verified install on quit, never during a meeting. |
| `commands/stealth_commands.rs` | Stealth mode: keeps every NexQ window out of screen capture (`WDA_EXCLUDEFROMCAPTURE` on Windows, `NSWindowSharingNone` on macOS). |

## Workspaces, search, chat and the live helpers

Workspaces group meetings, chats and material (documents, folders, MCP servers, talking points, memory). The pieces below are separate modules. `lib.rs` wires them together, and `AppState` holds the ones that need a slot (for example the chat hub).

| Module | Responsibility |
|---|---|
| `workspace/` | The workspace data layer. `store.rs` has the CRUD (create, clone, archive, delete, default, order, items). `rules.rs` is the one place for the sharing rules (keep separate, include General, who may borrow). `scope.rs` turns them into an `EffectiveScope`: the documents, folders, servers and talking points one meeting or chat may use. Every consumer (prompt assembly, RAG, folders, tools, search, chat) filters by it before ranking. `meetings.rs` holds a meeting's home and borrowed workspaces and moves meetings. `documents.rs` and `library.rs` keep the document text cache and the list of what the library holds. `sources_seed.rs` files folders and servers (which live in the webview's plugin store) into General once, and on explicit adds. `access.rs`, `restart.rs` and `derived.rs` decide what a change takes away, restart sessions (revocations at once, additions coalesced) and delete what was made from material that left. `purge.rs` deletes or moves everything a meeting or workspace owns, recordings included. `runtime.rs` resolves a request's scope from `AppState` and fails closed. `reveal.rs` shows a library file in the file manager (the Windows shell API, with the path confined to its folder). `talking_points.rs` and `memory.rs` store the user's notes and approved facts. `types.rs` mirrors `src/lib/types.ts`. |
| `db/health.rs`, `db/integrity.rs`, `db/readers.rs`, `commands/db_recovery_commands.rs` | Opening the database safely. `health.rs` looks at `nexq.db` without changing it. A damaged, newer, locked or not-upgradable file is never created over, upgraded or overwritten: the app starts without it and shows a recovery screen. It lists the copies it can open and check, restores one (or starts empty) by putting the old files aside under new names, and finishes an interrupted recovery at the next start. `integrity.rs` runs `PRAGMA quick_check` read-only, at most once a day and never during a meeting, and reports damage without changing anything. `readers.rs` keeps read-only connections so reads on the live path never wait for the transcript writer. |
| `db/workspace_migrations.rs` | Schema steps v9 to v15 (workspaces, search, chat, notes, talking points, brief, memory). All pending steps run in one transaction recorded in `schema_steps`. A failure rolls back, is recorded and shown, and the app runs without workspaces. Before the first run on a database with data, it copies the database to `nexq-before-workspaces.db` (removed after 14 days). |
| `workspace_search/` | The local search index. `passages.rs` cuts transcripts, documents and talking points into passages. `crawler.rs` and `safe_open.rs` read folders (limits on size, file count and names; no links followed; no secret-looking files). `indexer.rs` is a low-priority background service that pauses during meetings and uses its own SQLite connections. `search.rs` ranks with FTS5 BM25, a recency boost for transcripts and a limit per source. `cards.rs` keeps one card per meeting: the user's summary when there is one, else a local extract (title, date, key terms, a few lines) made without AI. `context_plan.rs` is the context ladder that decides what one question sends (instructions, memory, pinned items, meeting summaries or extracts, passages, conversation) within a token budget. `cjk.rs` handles Chinese, Japanese and Korean text. There are no embeddings here. |
| `workspace_chat/` | Workspace chat. `engine.rs` builds the context, runs the question through `ai_runs`, streams `workspace_chat_*` events and saves only answered pairs. `hub.rs` holds the request guard, session fingerprints and the indexer. `approval.rs` connects chat sessions to tool approval. `files.rs` writes the private transcript files a CLI chat may read. `scope_adapter.rs` turns an `EffectiveScope` into what search and the ladder take. `provenance.rs` stores, with every answer, what it rests on (meetings, documents, folders, servers, memory, earlier answers), and `guard.rs` checks it against the chat's current scope while an answer runs and before a stored answer is sent again, saved or added to the instructions. |
| `workspace_memory/` | One model call after a meeting proposes up to 8 memory items. Nothing is saved until the user approves it. |
| `ai_runs/` | The one service every chat, notes, brief and memory call goes through. Each run has its own provider instance (`create_provider`) or its own CLI session scope (`SessionScope::Workspace`, `Notes`, `Brief`), a kind, model and effort, a cancel token and usage. Errors are typed and never fall back to another provider. `gate.rs` (`LiveGate`) gives live answers priority without a lock. `windows.rs` finds a model's real context window. `chat_events.rs` ties tool activity lines and tool questions to the answer a chat is writing. `models.rs` caches each API provider's model list. |
| `live_common.rs`, `live_notes/`, `live_brief/` | The pure cores of live notes and the brief: the notes document and its protection rules, the operation parser, trigger state machines, the topic-change detector, the sheet validator, prompts and engines. Time, the model call, events and saving are injected, so they run in tests with fakes. |
| `live_runtime/` | The running side: one actor per meeting and feature, fed from the transcript path without blocking it, calling the model through `ai_runs`. Holds the settings of notes, brief and memory suggestions. `state.rs` is the one state both panels show (`off`, `waiting`, `on`, `running`, `paused`, `capped`, `error`, `finished`, plus what the person may do next). `cheapest.rs` decides what "Automatic" means for a provider: a subscription's fast tier, a small model from a short table when the provider's own model list is known (`ai_runs/models.rs` keeps it, fetched in the background and refreshed daily), the lowest listed price among suitable models on OpenRouter, else the active model. It is resolved again before every run, and the label says "cheapest" only when that is true. The brief runs only where the workspace's own switch is on. Notes record how they ended (`covered`, `limit`, `error`, `plan_limit`, `paused`, `manual`, `out_of_time`, `stopped`, `interrupted`, `other_meeting`) and the range they never covered, worked out from what was saved, so "Update notes" and "Keep going" also work on a finished meeting (passes over the saved transcript, never while another meeting is live, cancelled by a delete or a stop). A move of Automatic from a local to an online provider is reported in the state. |
| `live_eval/` | Test-time evals for notes, brief and memory: scripted conversations, fixtures of model outputs, a scorer and a one-hour simulation. Nothing here runs in the app. |
| `prompt_data.rs` | The one way text we don't control (transcripts, documents, notes, memory, titles) goes into a prompt: fenced with a random marker, with look-alike control text neutralised. |
| `llm/cli_agent/approval.rs` | Tool approval for workspace chat. A pure policy decides per call: run, ask or deny. Asking needs Claude 2.1.328 or newer. Codex and Antigravity can't ask, so the tools that would ask are off for them. A question not answered in 60 seconds is denied. |
| `llm/cli_agent/transcripts.rs` | Private, read-only folders of meeting transcripts for CLI chats, under `%LOCALAPPDATA%\NexQ\chat-transcripts`. One per chat session, removed when it closes and at start. |
| `store_guard.rs` | Checks the settings files (`config.json`, `nexq-settings.json`, `translation-config.json`) before the store plugin loads them. A damaged file is kept aside and the last good `.bak` copy is put back. Good copies are refreshed at start and every 10 minutes. |
| `contract.rs`, `text_kit.rs` | `contract.rs` checks the messages between the webview and Rust against one set of JSON examples in `src/contracts/fixtures/`, from both sides. `text_kit.rs` holds the token estimate, CJK test and stopword list shared by search, prompt budgets and the live engines. |
| `app_paths.rs` | Where NexQ keeps its files, from one place, derived from the app identifier so a test build never touches the real app's folders. |
| `commands/workspace_commands.rs`, `workspace_chat_commands.rs`, `live_commands.rs` | The IPC for the modules above. A change that takes material away goes through `change_and_restart`, which restarts the sessions that used it. |

### Meeting window docking

The meeting window is a dock (`src/overlay/dock/`). The layout is a tree of splits and tab stacks. A pure reducer (`layoutReducer.ts`) keeps its invariants: every panel exists once, docked or hidden, there are no empty nodes, and sizes stay above their minimum. `layoutGeometry.ts` turns the tree and the window size into rectangles. When a split doesn't fit along its axis it wraps, and when that doesn't fit either it merges into tabs. Panels live in one flat layer and are moved, never re-mounted, so state survives a layout change. Drag and drop uses pointer events only.

### AppState

`src-tauri/src/state.rs` defines `AppState`, managed by Tauri and injected into commands as `State<'_, AppState>`. It holds one slot per subsystem (`database`, `audio`, `stt`, `llm`, `intelligence`, `context`, `credentials`, `rag`, `translation`, models and more), mostly as `Arc<Mutex<...>>`, plus lock-free atomics for hot paths such as per-party mute flags and the pause threshold. Managers are created during setup in `lib.rs`; most initialization failures are logged and leave the slot empty rather than crashing the app.

## Frontend

| Path | Contents |
|---|---|
| `src/lib/types.ts` | Every TypeScript type. **Must mirror the Rust structs**: a mismatch silently breaks serialization. |
| `src/lib/ipc.ts` | Typed wrapper for every Tauri command. Components never call `invoke()` directly. |
| `src/lib/events.ts` | Typed listeners for every backend event. |
| `src/stores/` | Zustand stores, one per domain: config, meeting, transcript, stream, call log, context, RAG, speakers, bookmarks, action items, translation, updater and others. |
| `src/hooks/` | `useXxx` hooks that own side effects and event subscriptions (transcript, speech recognition, STT status, updater, shortcuts). |
| `src/launcher/`, `src/overlay/`, `src/settings/`, `src/calllog/`, `src/context/` | Feature UIs. |
| `src/workspace/` | The launcher's home: workspace list, Library, chat (`chat/`), dialogs and the scope helpers. |
| `src/talking-points/` | The note editor (TipTap), the prompter, and the local voice-following and "said it" logic (`follow/`). |
| `src/overlay/dock/` | The dockable meeting window. `backing.ts` (next to it) works out, from the theme's real colours, how much backing the see-through window needs for its text and icons to stay readable at every transparency step. |
| `src/live-notes/`, `src/live-brief/`, `src/memory/` | Panels and stores for live notes, the brief and workspace memory. |
| `src/models/`, `src/voiceprint/` | The shared model picker, and the waveform marks and context graph. |
| `src/components/` | shadcn/ui primitives and shared components (status bar, toasts, audio player). |
| `src/demo/` | Demo mode with scripted scenarios for screenshots and onboarding. |

Styling is Tailwind CSS with shadcn/ui and CSS custom properties for theming.

## Persistence at a glance

| What | Where |
|---|---|
| Meetings, transcripts, AI history, RAG index | `nexq.db` in the app data directory |
| Downloaded STT and translation models | `models/` in the app data directory |
| Recordings | `recordings/` in the app data directory |
| Settings and preferences | `nexq-settings.json`, `config.json` and `translation-config.json` (Tauri store plugin), each with a `.bak` copy |
| Workspaces, chats, notes, brief, talking points, memory, search index | `nexq.db` |
| Copy of the database from before the workspaces upgrade | `nexq-before-workspaces.db`, removed after 14 days |
| Old database files put aside by a recovery, and when the last damage check ran | `nexq.db.damaged-<number>`, `db-integrity.json` (kept outside the database it checks) |
| API keys | OS credential store |

The app data directory is `%APPDATA%\com.nexq.app` on Windows, `~/Library/Application Support/com.nexq.app` on macOS and `~/.local/share/com.nexq.app` on Linux. Recordings (`recordings/`) and copied context documents (`context/`) are kept in it on every OS; up to 3.7, macOS and Linux kept them in `~/.config/com.nexq.app/recordings` and `~/.nexq/context`, and `folder_move.rs` moves them in once at start (`app_paths::legacy_moves` names the old folders).

## Adding things

- **A new command:** see [CONTRIBUTING.md](../CONTRIBUTING.md#adding-a-tauri-command).
- **A new STT provider:** add a variant to `STTProviderType` in `stt/provider.rs` (and its string id), implement `STTProvider` in `stt/local/` or `stt/cloud/`, create it in `stt/factory.rs`, describe it in `stt/catalog.rs`, mirror the type in `src/lib/types.ts`, and add it to the STT settings UI.
- **A new LLM provider:** add a variant in `llm/mod.rs`, implement the provider trait from `llm/provider.rs` (or reuse `openai_compat.rs` if the API is OpenAI-compatible), mirror the type in `types.ts`, and add settings UI.
