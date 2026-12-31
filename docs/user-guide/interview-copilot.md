# How to Use NexQ as Your Interview Copilot

![NexQ Interview Copilot overlay](../../website/public/screenshots/Interview.png)

NexQ can act as your real-time interview copilot: transcribing both sides of the conversation, surfacing AI-powered suggestions, and referencing your resume or job description on the fly.

## Prerequisites

- NexQ installed and running ([Getting Started](getting-started.md))
- An STT provider configured ([AI Providers Guide](ai-providers.md))
- An LLM provider configured ([AI Providers Guide](ai-providers.md))
- For question cards and Auto-Answer: Ollama or LM Studio with a small model ([the classifier](ai-providers.md#the-classifier-finding-questions))
- Headphones (required to prevent echo)

## Setting Up for an Interview

### 1. Choose Your STT Provider

Open Settings (`Ctrl+,`) > Speech-to-Text and configure providers for both channels:

- **Parakeet TDT**: runs on your PC, free, no key, 25 European languages. The best place to start.
- **Deepgram Flux**: online, more than 50 languages. Requires an API key from [deepgram.com](https://deepgram.com).
- **Cartesia**: online, 44 languages. Requires an API key from [play.cartesia.ai](https://play.cartesia.ai/keys).

Set the "You" channel (mic) and the "Them" channel (system audio) independently. For interviews, using the same provider for both channels works well.

### 2. Choose Your LLM Provider

Open Settings > Main LLM Providers and configure one of these:

- **Ollama with llama3.2**: local, private, free. Your conversation data never leaves your machine. Best for privacy-sensitive interviews.
- **OpenAI GPT-4o**: cloud, highest quality suggestions. Best when you want the most accurate and nuanced AI assistance.

### 3. Choose the Classifier

Open Settings > Classifier LLM Providers, choose **Ollama** or **LM Studio**, click **Load Models** and pick a small model. It finds the interviewer's questions. Without it there are no question cards and no automatic answers, but `Space` still works. All its settings are in the [Configuration Guide](configuration.md#classifier-llm-providers).

### 4. Select the Interview Scenario

![AI Scenarios settings panel](../../website/public/screenshots/docs/settings-ai-scenarios.webp)

In NexQ Settings, select the **Interview** scenario. This configures the AI prompts to focus on interview-specific assistance: follow-up suggestions, answer framing, and conversational guidance.

### 5. Load Your Resume and Job Description

Use Context Intelligence (RAG) to give the AI background about you and the role:

1. Open the [workspace](workspaces.md) you will start the interview in. A workspace just for the job search keeps these files apart from your other meetings
2. In the **Library** on the right, click **Choose files**
3. Select your resume PDF, the job description, and any company research notes
4. Wait for indexing to complete (progress is shown in the Library)
5. The AI now has context about your background and the role you are interviewing for

After the interview, ask the [workspace chat](workspace-chat.md) things like "What did they ask about my last job?" across all your interviews. Your own [talking points](talking-points.md) can sit in the meeting window as a panel.

See [Using Context Intelligence (RAG)](rag-context.md) for more details on document loading.

## Positioning the Overlay

When the meeting starts, the overlay window (500x700, always-on-top, transparent) appears. Position it carefully:

- Place it **near your webcam** but slightly to the side
- Resize it to a comfortable reading size: you should be able to read suggestions without squinting
- The overlay shows in screen shares like any other window until you turn on **Hide from screen share**, and hiding does not make NexQ undetectable. Some interviews forbid AI help: check that yours allows it
- Turn on **Hide from screen share** (`Ctrl+Shift+H`, `⌘⇧H` on macOS) before the call. Besides keeping NexQ out of the share, the overlay's cursor stays a plain arrow, and NexQ leaves the taskbar (Windows) or the Dock and Cmd+Tab (macOS). On macOS 14 and later, run a test share first: some recorders can still capture NexQ. Turn it off afterwards from the dashboard header
- Use `Ctrl+B` to toggle between the launcher and overlay windows

## During the Interview

1. **Start the meeting** with `Ctrl+M` before the interview begins
2. NexQ transcribes both sides in real-time: your mic captures your voice, and system audio captures the interviewer
3. **Questions appear as cards** and Auto-Answer answers them in the order they were asked
4. Press **Space** to manually trigger AI Assist at any moment for an instant analysis of the current conversation
5. Use the number keys for specific AI modes. A key works only while its action is on in Settings > AI Actions, and a new install has only Assist on:
   - `1`: What to Say (suggests your next response)
   - `2`: Shorten (condenses the discussion)
   - `3`: Follow-Up (generates follow-up questions)
   - `4`: Recap (summarizes the conversation so far)
   - `5`: Ask Question (free-form query)

### How questions are found and answered

Everything the other side says is split into sentences. A small AI model on your PC, the **classifier**, reads each one together with the last minute of the conversation and decides whether it needs an answer. It judges the meaning, so it also finds questions without a question mark ("Walk me through your last project") and leaves out greetings, explanations and "Can you hear me?". There are no word lists: how well it works in your language depends on the model you pick. Your own sentences are only context.

A question appears as a card in the overlay. If the speech engine cut one question in two, NexQ joins the pieces on one card.

**Auto-Answer** is on by default and answers the cards on its own; turn it off in Settings > AI Actions to pick which ones to answer yourself.

- **In order.** Questions are answered in the order they were asked, one at a time unless you choose more.
- **Several at once.** **Parallel answers** in Settings > AI Actions sets how many answers are written at the same time, from 1 to 5. Questions asked close together then don't wait for each other. Your AI server or provider has to take that many requests at once, and each answer may come more slowly. You can change it during a meeting.
- **Yours first.** Press `Space`, or click a question or an action, at any time. It goes ahead of the questions that wait and starts as soon as there is room; an answer already being written is finished first. A waiting request has a card with its place in the queue, and you can take it out there.
- **Stop** on a card ends that answer only.
- **Short.** An automatic answer stops after 10 seconds or 512 tokens. An answer you ask for yourself is not cut off this way.
- **The question went on.** If the interviewer adds to a question while it is being answered, NexQ drops that answer and answers the complete question.

In the built-in Interview scenario the classifier also tells NexQ what kind of question it is. Questions about you and your work are answered from your documents; general theory, system design and coding questions are answered without them.

If the classifier can't be reached, NexQ takes every phrase for a question rather than miss one, and a notice in the meeting window tells you. See [Questions Are Missed or Everything Is Answered](troubleshooting.md#questions-are-missed-or-everything-is-answered).

### Ask about lines you pick

A question may not show up as a card, or it may run across several lines, or you may want to go back to something said a minute ago. Pick the lines in the transcript and ask about exactly those.

- **Pick a line**: hover it and click the small circle at its left edge (it is also reachable with `Tab`), or `Ctrl`-click (`Cmd`-click on macOS) the line. `Shift`-click picks everything from the last line you picked to this one; `Ctrl+Shift`-click adds that range. A plain click or drag still selects text for copying.
- **Ask at once**: double-click a line to pick it and run Assist on it.
- **Choose the action**: once something is picked, a bar appears at the bottom of the transcript with the count and **Assist**, **Say**, **F/U** and **Ask**. In Ask, type your own question about the lines. The Assist, Say and F/U keys (`Space`, `1`, `3` by default) and the assistant's own buttons do the same, and so does the Assist-from-any-app shortcut. `Esc` or the close button clears the pick.
- **What the AI sees**: the lines you picked, quoted as what was said (not as instructions), together with the usual meeting context, your transcript scope, and your Knowledge and Tools pills. The answer carries an **About 3 selected lines** chip; click it to scroll back to those lines.
- **Limits**: up to 40 lines and about 8,000 characters per question. NexQ tells you when you reach them. New speech never joins a picked line, and lines you picked stay picked while the conversation moves on. A line that is still being transcribed can't be picked yet.

**Important**: use NexQ in an interview only where AI help is allowed, and tell the interviewer you are transcribing.

## After the Interview

1. Press `Ctrl+M` to end the meeting
2. **Review the full transcript** in the Launcher: every word from both sides is saved
3. Check the **AI Call Log** sidebar for all AI suggestions that were generated during the session
4. **Export or copy** the transcript for your notes or follow-up preparation
5. The meeting summary includes key discussion points, questions asked, and action items. If something is missing, the **AI** menu in the meeting details can **Generate summary**, **Extract action items** or **Suggest bookmarks**

## Tips

- **Do a dry run first.** Test your full setup (audio, STT, LLM, overlay position) before the real interview. Run a mock session with a friend or a YouTube video.
- **Mute desktop notifications.** Turn on Windows Focus Assist or Do Not Disturb mode to prevent popups during the interview.
- **Use headphones.** This is not optional: speakers cause echo that feeds your voice back into the "Them" channel, confusing transcription.
- **Load focused documents.** A 2-page resume and a 1-page job description work better than dumping 50 pages of content. Smaller, relevant documents produce better AI context.
- **Test your models.** Use **Test Speech** in Settings > STT Providers, and **Test Model** in Settings > Classifier LLM Providers and Settings > Main LLM Providers.
- **Test your audio devices.** Use the Test button in Settings > Audio to verify both mic and system audio are working before the interview starts.

## Next Steps

- [Audio Setup Guide](audio-setup.md): Detailed audio device configuration
- [AI Providers Guide](ai-providers.md): Compare all STT and LLM providers
- [Using Context Intelligence (RAG)](rag-context.md): Advanced document loading
- [Keyboard Shortcuts](keyboard-shortcuts.md): Full shortcut reference
