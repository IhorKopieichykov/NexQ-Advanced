# Model evals

They measure how well the models do their work with NexQ's own prompts. They need a running model and are separate from `npm test` and `cargo test`.

Covered so far: the category the classifier gives to a sentence.

## Running

You need Node 22.22.2+, 24.15+ or 26+, Rust, and the model of `models.yaml` loaded in its server (by default `qwen3.5-4b` in LM Studio).

```bash
npm --prefix evals ci                            # once
npm run evals -- classifier                      # every case
npm run evals -- classifier --tag short          # only some: --set, --tag, --case
npm run evals -- classifier --repeat 3           # ask each case three times
npm run evals -- classifier --model qwen-local   # a model of models.yaml
```

The summary is printed and saved to `evals/results/<time>-classifier/`:

- `summary.md`: how many replies were right, and which were wrong
- `run.json`: for every case the message sent, the reply, the checks and the time, and also the code version, the model and the prompt

A wrong reply is a result, so the command still ends with code 0. Code 1 means that the run did not work, for example because the model could not be reached.

## Adding a case

Add it to a file in `cases/classifier/`. No code is needed.

```yaml
- id: followup-why-databases-en # never changes: runs are compared by it
  set: work                     # work: to tune prompts on; control: only to check the totals
  lang: en                      # en, ru or uk
  tags: [follow-up, short]      # optional, from the list below
  talk:                         # optional: what was said before, `ago` seconds earlier
    - { who: them, ago: 15, text: "Have you worked with databases?" }
    - { who: you, ago: 8, text: "Yes, I prefer PostgreSQL to MongoDB." }
  previous: "Have you worked with databases?" # the last sentence of them in the talk, if there is one
  target: "Why?"                # the sentence to judge
  expect:
    category: [technical_experience] # every category that fits
    continues: false            # optional: true when the target is the rest of `previous`, cut in two
```

Put it in the file of its first category. The two `talk-*.yaml` files are the exception: each holds one interview, sentence by sentence. `continues` is kept with the cases, but not checked yet.

What to expect when it is not obvious:

- A short follow-up has the category of the question it follows: "Why?" after a question about the candidate's work is `technical_experience`.
- A question with two parts, one of them about the candidate's own work, is `technical_experience`.
- A question that was dropped before its topic was named ("So, could you, um...") needs no answer: name all four categories without one. With a topic ("Have you ever used Kafka for...") it has the category of that topic.
- Name two categories only when both really fit, as for "How do you run migrations?": the candidate's own work or general knowledge. A loose expectation hides mistakes.

| Tag | Meaning | Cases |
| --- | --- | --- |
| `short` | one to four words | 86 |
| `cut` | the recognizer cut the sentence, or the speaker dropped it | 30 |
| `follow-up` | makes sense only after the question before it | 46 |
| `topic-change` | the talk before is about something else | 21 |
| `number` | a number read out | 21 |
| `request` | asks without a question mark | 19 |
| `system-description` | a system is being described | 29 |
| `several-questions` | several questions in a row | 6 |
| `long-talk` | more than a minute of talk before it | 12 |
| `monologue` | the interviewer talks at length | 13 |
| `misheard` | a name the recognizer got wrong | 10 |
| `taken-back` | the interviewer drops the question | 6 |
| `two-parts` | two questions in one sentence | 6 |
| `in-prompt` | stands in the classifier's prompt word for word, so never in `control` | 5 |

The repository is public: use made-up people, companies and projects only.

## What the cases cover

260 cases on 2027-01-01, counted by the first category they expect:

| Category | en | ru | uk | work | control | All |
| --- | --- | --- | --- | --- | --- | --- |
| `hr_behavioral` | 17 | 9 | 9 | 25 | 10 | 35 |
| `technical_experience` | 22 | 10 | 12 | 22 | 22 | 44 |
| `technical_knowledge` | 16 | 6 | 6 | 16 | 12 | 28 |
| `system_design` | 19 | 2 | 3 | 18 | 6 | 24 |
| `live_coding` | 9 | 3 | 4 | 9 | 7 | 16 |
| `statement` | 32 | 8 | 8 | 33 | 15 | 48 |
| `logistics` | 7 | 2 | 4 | 7 | 6 | 13 |
| `small_talk` | 6 | 3 | 2 | 7 | 4 | 11 |
| `noise` | 30 | 5 | 6 | 35 | 6 | 41 |
| **All** | 158 | 48 | 54 | 172 | 88 | 260 |

## How it works

```text
cases/*.yaml -> runner -> promptfoo -> bridge -> NexQ's code -> model
                             |
                          checks -> results/
```

- The **bridge** (`src-tauri/examples/eval_bridge.rs`) builds the prompt with the app's own code, so a changed prompt is tested as it is. It is rebuilt before every run and does not read your app settings.
- A **check** (`checks/`) is a function that compares a reply with what the case expects. It has a unit test that runs with `npm test`, so it must not import the packages of `evals/`.
- Only `runner/promptfoo.ts` knows [promptfoo](https://www.promptfoo.dev/).
