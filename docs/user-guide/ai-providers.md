# Choosing AI Providers

NexQ uses two types of AI providers: **Speech-to-Text (STT)** for transcription and **Large Language Models (LLM)** for AI assistance. This guide compares all available providers and helps you choose the right ones for your use case.

## STT Provider Comparison

![STT Providers settings panel](../../website/public/screenshots/docs/settings-stt-providers.webp)

NexQ transcribes meetings with three STT providers. Each channel ("You" and "Them") can use a different one.

| Provider | Runs | Cost | Languages | Best For |
|----------|------|------|-----------|----------|
| Parakeet TDT | On your PC | Free | 25 European languages, or English only with the small model | Privacy, offline use, no key |
| Deepgram Flux | Cloud | Pay per use | More than 50 (Flux Multilingual) or English (Flux) | Languages Parakeet doesn't cover, speech that switches languages |
| Cartesia | Cloud | Pay per second | 44 | Lines that end when the speaker finishes a thought |

Parakeet TDT has three models: **Parakeet TDT 0.6B v3** (466 MB, the default), **Orukeet** (464 MB, a fine-tune of v3 for the same 25 languages, licensed CC BY-SA 4.0) and **Parakeet CTC 110M** (100 MB, English only, for an older PC).

Recordings are a separate case: when you [add a recording](import-recordings.md), transcribe a meeting again or speak a [voice note](keyboard-shortcuts.md#voice-notes), Deepgram uses its Nova-3 model, whatever Flux model you picked for meetings. Cartesia takes live audio only.

### Choosing an STT Provider

**Start with Parakeet TDT 0.6B v3.** It is free, needs no key, works offline and keeps up with a meeting on most PCs. Your audio never leaves your computer. **Check speed on this PC** under the model tells you whether yours keeps up.

**Use Deepgram Flux** if your PC is too slow for a local model or your language isn't one of Parakeet's 25. Choose **Flux Multilingual** (the default) or **Flux** for English under Settings > STT Providers > Deepgram > Model. NexQ streams silence to Flux, which needs it to hear where a turn ends, so quiet time counts toward your Deepgram usage. Muting a channel closes its stream, so muted time costs nothing.

**Use Cartesia** if you want each transcript line to end where the speaker finishes a thought. It covers 44 languages, Russian and Ukrainian among them, and runs on a preview model that may change without notice. Cartesia bills every second of audio it receives while a channel is unmuted, silence included. Muting a channel closes its stream, so muted time costs nothing. To halve the cost, use Cartesia for "Them" and Parakeet for "You".

All three know when a speaker has finished, which **Auto-Answer** relies on. Flux and Cartesia report it themselves. For Parakeet, a small model on your PC judges it from the sound.

**For Ukrainian or Russian**, use Parakeet TDT 0.6B v3, Orukeet, Deepgram Flux Multilingual or Cartesia.

**For Vietnamese, Chinese, Japanese, Korean, Hindi, Arabic or Turkish**, use Deepgram Flux Multilingual or Cartesia. The included Parakeet models don't support these languages.

**To detect the spoken language**, choose **Auto-detect** under Settings > STT Providers > Transcription language or in Audio & Devices. It works with Parakeet TDT 0.6B v3, Orukeet, Deepgram Flux Multilingual and Cartesia. It doesn't work with Parakeet CTC 110M and Flux, which are English only. If a side set to Auto-detect uses one of those, NexQ shows a warning in settings, and that side isn't transcribed when a meeting starts. Pick a language or change the model for that side.

**For speech that switches languages mid-sentence**, such as Ukrainian with English technical terms, use **Deepgram Flux Multilingual** with **Auto-detect**.

### A different language for each side

When you and the others speak different languages, give each side its own. Open **Settings > Audio & Devices** and use the **Language** menu on each card: **You**, **Them**, or **Room** in an in-person meeting. The menu starts on **Default** (it names the current transcription language), which follows the shared **Transcription language** (Settings > STT Providers, and at the top of Audio & Devices), so nothing changes until you pick one.

For example, if you speak English and the others speak Spanish, leave You on **Default** (English) and set Them to **Spanish**. Each side's provider then listens in its own language. A side can also be set to **Auto-detect**, which needs a provider that can detect the language (see the list above); the other side keeps its own language.

Changing a side's language during a meeting briefly restarts transcription, the same as changing a provider, so you don't need to start a new meeting. The language hints on each card (for example, that Flux transcribes English only) follow that side's own language.

## LLM Provider Comparison

![Main LLM Providers settings panel](../../website/public/screenshots/docs/settings-llm-providers.webp)

NexQ supports 12 LLM providers. The LLM powers all AI features: Assist, What to Say, Shorten, Follow-Up, Recap, Ask Question, Meeting Summary, and Action Items.

| Provider | Type | Cost | Speed | Best For |
|----------|------|------|-------|----------|
| Ollama | Local | Free | Varies by model | Privacy, free, offline |
| OpenAI | Cloud | Pay per use | Fast | Best overall quality |
| Anthropic | Cloud | Pay per use | Fast | Nuanced, detailed responses |
| Groq | Cloud | Free tier | Very Fast | Speed, free tier |
| Google Gemini | Cloud | Free tier | Fast | Long context, multimodal |
| LM Studio | Local | Free | Varies by model | Local with GUI model management |
| OpenRouter | Cloud | Pay per use | Varies | Access to hundreds of models |
| Claude (subscription, Beta) | Local CLI | Included in your Claude plan | Fast | Using your own Claude Pro/Max login, no API key |
| Antigravity (subscription, Beta) | Local CLI | Included in your Google AI plan | Fast | Gemini (and other) models through your Google login, no API key |
| Codex (subscription, Beta) | Local CLI | Included in your ChatGPT plan | Fast | OpenAI models through your ChatGPT login, no API key |
| OpenCode (Beta, Windows only) | Local CLI | Your own provider account or key | Varies by model | Using the accounts and keys you already gave OpenCode |
| Custom | Configurable | Varies | Varies | Self-hosted or custom endpoints |

### Choosing an LLM Provider

**Start with Ollama** if you want free, private AI assistance. Install Ollama, pull a model, and NexQ connects automatically.

**Use OpenAI (GPT-4o)** if you want the best quality suggestions. GPT-4o provides the most accurate and contextually aware responses.

**Use Groq** if you want the fastest responses at no cost. Groq's free tier with Llama models provides fast inference with good quality.

**Use Claude (subscription, Beta)** if you already pay for Claude Pro or Max and want to use it without an API key. See the [Claude subscription guide](claude-subscription.md).

**Use Antigravity or Codex (subscription, Beta)** the same way if you pay for Google AI or ChatGPT. Install the CLI (Antigravity from antigravity.google, Codex with `npm i -g @openai/codex`), sign in once with the Log in button in Settings > Main LLM Providers, then pick Fast and Deep models there. NexQ fetches each CLI's current model list every time it starts. Notes folders and MCP servers from Personal Sources work with all three. Antigravity and Codex read your notes only through NexQ's own read-only notes tool, and they can't run commands, write files or search the web. Image attachments need Claude or OpenCode.

On macOS, NexQ looks for Codex on your PATH first and then in `~/.local/bin`, `/opt/homebrew/bin` and `/usr/local/bin`, so it also finds a standard install when you open NexQ from Finder or the Dock. An npm install is started through the native Codex program inside its package, so Node does not have to be on the PATH either.

**Use OpenCode (Beta, Windows only)** if you already use [OpenCode](https://opencode.ai) with your own provider accounts or API keys.

- **Install and sign in.** NexQ is tested with OpenCode 1.19.x and tells you if another release is installed, so install that one: `npm i -g opencode-ai@1.19`. Then run `opencode auth login` in a terminal and pick a provider. A provider key already set on this PC, such as `GEMINI_API_KEY`, also works, and that provider then bills you per use (NexQ says so next to its models). Your credentials stay with OpenCode: NexQ only looks at which providers are signed in, never at the keys. Then open Settings > Main LLM Providers, choose OpenCode and click Check connection. If it says "Needs OpenCode 1.19.x" or "Pick a model", see [Troubleshooting](troubleshooting.md#opencode-says-pick-a-model).
- **Pick the models yourself.** NexQ lists the models of the providers you are connected to, grouped by provider, each time it starts. Nothing is chosen for you: pick a Fast and a Deep model. OpenCode runs every model at its own effort level, so there is no effort setting.
- **No free cloud models.** OpenCode also offers some free models without signing in. NexQ does not offer them: [OpenCode's own page on its models](https://opencode.ai/docs/console/models) puts its free models there for OpenCode itself, and says some of them keep what you send to improve the model, which is not right for meeting transcripts. Models served by OpenCode itself (OpenCode Zen) are left out too, because their free tier can't be told from the paid one. They don't appear in NexQ even when OpenCode lists them.
- **Your OpenCode setup stays out of it.** NexQ runs OpenCode with its own empty settings, so your OpenCode config, plugins, MCP servers, skills and past sessions are not loaded and are not changed. OpenCode keeps nothing of your meeting: its sessions live in memory only, so no history of them is written anywhere. NexQ turns every OpenCode tool off except its own read-only notes tool and the MCP servers you allowed under Personal Sources, so OpenCode can't run commands, write files or open web pages for NexQ. NexQ assumes a 128k window for its models.
- **What it can't do yet.** It can't ask before running a tool, so tools that change things are off, as with Codex and Antigravity. Image attachments work only when your Fast model reads images (a text-only model is marked in the list). It works on Windows only.

**Use Anthropic (Claude)** if you prefer nuanced, well-reasoned responses, especially for complex or sensitive topics.

### The classifier: finding questions

Question cards and [Auto-Answer](interview-copilot.md#how-questions-are-found-and-answered) use a second, small model that decides which sentences need an answer. It runs on your PC in Ollama or LM Studio, whatever provider writes the answers, and is set in **Settings > Classifier LLM Providers** ([all settings](configuration.md#classifier-llm-providers)).

If the classifier and the answers use the same local server, they can slow each other down:

- **Ollama, one model for both**: requests wait for each other. Set `OLLAMA_NUM_PARALLEL` to one more than [Parallel answers](configuration.md#ai-actions), so `2` by default, and restart Ollama.
- **LM Studio, two models**: it may unload one to load the other. If answers are slow, turn off Auto-Evict in LM Studio's settings.

### Choosing a model for chat, notes and the brief

Live answers use the provider you set above. Three newer features can use a different one, so a slow, careful model for questions doesn't have to answer live:

- **[Workspace chat](workspace-chat.md)** has a **Model** picker in each chat. A new chat starts on your active provider and model (on your **Deep** model if the provider is a subscription). The list has every provider you have set up, including a custom server once its base URL is saved under **Settings > Main LLM Providers > Custom**, whichever provider is active. If the server doesn't list its models, the one you last used with it is offered.
- **[Live notes and the brief](live-notes-and-brief.md)** have their own **Model** in **Settings > Live Notes and Brief**. The default, **Automatic**, names the model it will use and is worked out again before every run, so switching your provider applies to the next run. With a subscription it is the CLI's fast tier. With OpenAI, Anthropic, Gemini or Groq it is a small model from your provider's own list once that list is known (fetched in the background), otherwise your active model. With OpenRouter it is chosen by listed price. With Ollama, LM Studio or a custom server it is your active model, so choose a smaller one yourself to spend less.
- **[Memory suggestions](talking-points.md#memory)** have their own model too, **Automatic** by default, while the summary written after each meeting (**Write a summary after each meeting** in **Settings > General**) uses the same model as the Summary tab and sends that meeting's transcript to it.

None of them switches to another provider if yours fails. They say what failed and let you choose. A live answer always goes first: on a local server (Ollama, LM Studio or a local custom server) it can stop a chat answer or hold back notes that use the same server.

Only the subscription providers and OpenCode (Claude, Codex, Antigravity, OpenCode) can read folders and use tools in a chat. Claude asks before a tool that could change something (version 2.1.328 or newer); Codex, Antigravity and OpenCode can't ask yet, so those tools are off for them. API and local models answer from the passages NexQ finds and can't use tools.

## Local vs Cloud Tradeoffs

| Factor | Local (Ollama, Parakeet, LM Studio) | Cloud (OpenAI, Deepgram, Cartesia) |
|--------|--------------------------------------|--------------------------------|
| **Privacy** | Data never leaves your machine | Data sent to provider servers |
| **Cost** | Free | Free tier or pay per use |
| **Setup** | Download and install models | Enter an API key |
| **Accuracy** | Good to Excellent (model dependent) | Excellent |
| **Speed** | Depends on hardware | Consistently fast |
| **Offline** | Works without internet | Requires internet |
| **Resource Usage** | High CPU/RAM during inference | Minimal local resources |

**Recommendation**: Use cloud providers for the best experience. Switch to local if privacy is a hard requirement or you need offline capability.

## Setting Up Ollama (Local LLM)

Ollama is the easiest way to run a local LLM. NexQ auto-detects it on startup.

1. Download and install Ollama from [ollama.ai](https://ollama.ai)
2. Open a terminal and pull a model:
   ```
   ollama pull llama3.2
   ```
3. Verify the model is available:
   ```
   ollama list
   ```
4. Launch NexQ. It auto-detects Ollama at `http://localhost:11434`
5. Open Settings > Main LLM Providers to verify the connection and select your model

The first reply can take longer while Ollama loads the model or thinks. The chat can keep running while the server sends data. If Ollama stops a reply before any text arrives, NexQ asks once more. If it stops after text has appeared, NexQ shows an error. Connection and read errors stay visible.

### The AI check when a meeting starts

A few seconds after a meeting starts, NexQ sends the selected AI one short test request ("Reply with OK.") in the background. It never delays recording or transcription, and it sends no transcript, workspace material or notes. For a local model in Ollama or LM Studio the request also loads the model into memory, so the first real answer comes faster. For a subscription CLI provider, NexQ checks the connection instead. Nothing shows when the AI answers.

If the AI does not answer, a message says why, for example that Ollama is not running, with a button to open the AI settings. A model that is still loading shows a softer "slow to load" note instead. The message goes away by itself once the AI answers, and you can close it at any time. If no AI or model is chosen yet, the check is skipped.

### Notices about models during a meeting

The meeting window tells you about two more problems, with a button to the right settings. Neither delays or stops the meeting:

- **A model isn't set up**: the classifier, the main LLM or both. The notice goes away once you pick a model. With Question Detection off, NexQ doesn't ask for a classifier.
- **The classifier isn't answering**: until it is back, every phrase is taken for a question. NexQ keeps trying, and the notice goes away once the classifier answers.

### Recommended Ollama Models

| Model | Size | Quality | Speed | Use Case |
|-------|------|---------|-------|----------|
| llama3.2 (3B) | ~2 GB | Good | Fast | Quick responses, lower-end hardware |
| llama3.1 (8B) | ~4.7 GB | Very Good | Medium | Best balance of quality and speed |
| mistral (7B) | ~4 GB | Very Good | Medium | Strong general-purpose performance |
| gemma2 (9B) | ~5.4 GB | Very Good | Medium | Good for summarization |

## Setting Up Parakeet (Local STT)

Parakeet transcribes on your PC, without sending audio anywhere.

1. Open Settings > STT Providers and select **Parakeet TDT**
2. Click **Download** on a model and wait for it to finish:

| Model | Size | Languages | When to choose it |
|-------|------|-----------|-------------------|
| Parakeet TDT 0.6B v3 | 466 MB | 25 European languages | The default choice |
| Orukeet | 464 MB | The same 25 | Meetings with several people: it misses fewer words there |
| Parakeet CTC 110M | 100 MB | English | An older PC or little disk space |

3. Click **Activate**
4. Click **Check speed on this PC** to see whether the model keeps up live
5. In **Settings > Audio & Devices**, choose Parakeet TDT for **You**, **Them** or both

### How the local models did on real audio

These numbers were measured by NexQ on 4 December 2026 with the live pipeline NexQ had then (voice detection, 15-second segments). Meetings now recognize a sentence several times before it becomes final, so today's results can differ. The test ran on a fast desktop PC (AMD Ryzen 9 9950X3D2, 16 cores), CPU only, with the models NexQ downloads. A laptop is slower, so treat the speed figures as the best case. They are not the accuracy figures the model authors published (those are in the model list). WER is the share of reference words that are wrong or missing: lower is better.

**Meeting-style English** from the [AMI Meeting Corpus](https://groups.inf.ed.ac.uk/ami/corpus/) (CC BY 4.0), headset mix, with the corpus's own manual transcripts as the reference. All four speakers are scored, including overlapping speech, so these WERs are higher than for clean read speech.

| Model | ES2008a (17 min) WER | IS1009a (14 min) WER | Speed, 4 threads (decode time / audio time) | Peak memory |
| --- | --- | --- | --- | --- |
| Parakeet TDT 0.6B v3 | 21.7 % | 31.7 % | 0.14 to 0.18 | 1.2 GB |
| Orukeet | 19.3 % | 22.6 % | 0.09 to 0.12 | 1.2 GB |

On the far-field microphone array of ES2008a, Parakeet v3 and Orukeet are equal (34.4 %). With two threads ES2008a runs at 0.18 (Parakeet v3) and 0.14 (Orukeet), still far faster than real time.

**Russian** from [FLEURS](https://huggingface.co/datasets/google/fleurs) Russian, test split (CC BY 4.0): 194 sentences, about 3,900 words, read speech.

| Model | WER | Speed (decode time / audio time) | Peak memory |
| --- | --- | --- | --- |
| Parakeet TDT 0.6B v3 | 11.5 % | 0.13 | 1.2 GB |
| Orukeet | 12.0 % | 0.11 | 1.2 GB |

Numbers written as digits count as errors when the reference spells them out (about 2 % of the words).

What this means in practice:

- **Orukeet vs Parakeet v3**: on meeting audio Orukeet misses fewer words, produces fewer almost-empty lines and is about 30 % faster. On Russian they are close.
- **Dropped text**: the INT8 files of both models can occasionally write almost nothing for a few seconds of clear speech. NexQ decodes such a piece again with a slightly different framing, but it does not rescue every case, so a missing sentence is still possible.

## Setting Up Cloud Providers (API Keys)

All cloud providers require an API key. Here is where to get them:

| Provider | Get API Key | Dashboard |
|----------|-------------|-----------|
| Deepgram | [deepgram.com](https://deepgram.com) | Console > API Keys |
| Groq | [groq.com](https://groq.com) | Console > API Keys |
| Cartesia | [play.cartesia.ai](https://play.cartesia.ai/keys) | API Keys |
| OpenAI | [platform.openai.com](https://platform.openai.com) | API Keys |
| Anthropic | [console.anthropic.com](https://console.anthropic.com) | API Keys |
| Google Gemini | [aistudio.google.com](https://aistudio.google.com) | Get API Key |
| OpenRouter | [openrouter.ai](https://openrouter.ai) | Keys |

### Entering API Keys in NexQ

1. Open Settings (`Ctrl+,`)
2. Navigate to the provider section (STT or LLM)
3. Select the provider from the dropdown
4. Paste your API key into the API Key field
5. Click **Test Connection** to verify
6. The key is stored securely in **Windows Credential Manager**, not in config files or plain text

### API Key Security

- Keys are stored in Windows Credential Manager, scoped to your Windows user account
- Keys persist across app updates
- To remove a key: Settings > Provider > Remove API Key
- You can also manage keys through Windows Settings > Credential Manager

## Any OpenAI-compatible API (DeepSeek example)

The Custom provider talks to any service that follows the OpenAI API, not only local servers. DeepSeek is one example:

1. Open Settings > Main LLM Providers and choose **Custom**.
2. Set **Base URL** to `https://api.deepseek.com`. NexQ adds `/chat/completions` and `/models` itself, so don't include them.
3. Set **Auth Type** to **Bearer Token** and paste your API key into the **Token** field. Cloud APIs refuse requests without it (a 401 or 403 from **Test Connection** usually means this is wrong).
4. Click **Test Connection**, then **Load Models** and pick a model from the list.
5. Click **Use Custom for AI responses**.

The same steps work for other OpenAI-compatible services: use the base URL from the service's documentation. If you would rather use one key for many models, choose the **OpenRouter** provider instead of Custom.

## Tips

- **Mix and match providers.** You can use different STT providers for "You" and "Them" channels, and a different LLM provider for AI assistance. For example: Parakeet for your microphone, Deepgram for system audio, and Ollama for LLM.
- **Start with free options.** Parakeet (STT) + Ollama (LLM) gives you a fully functional setup at zero cost.
- **Test connection before meetings.** Always click Test Connection after setting up a new provider to catch configuration issues early. **Test Model** and **Test Speech** go further: they show a real reply and what NexQ hears from you.
- **Monitor usage for paid providers.** Cloud providers charge per use. Check your dashboard regularly to avoid unexpected costs.
- **Groq has a free tier for the LLM.** Together with Parakeet for speech, it gives you fast answers without paying.

## Next Steps

- [Audio Setup Guide](audio-setup.md): Configure audio devices for optimal capture
- [Using Context Intelligence (RAG)](rag-context.md): Enhance AI responses with your documents
- [Configuration Guide](configuration.md): Detailed provider configuration options
- [Getting Started](getting-started.md): Quick setup walkthrough
