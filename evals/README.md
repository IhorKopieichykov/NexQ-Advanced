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
  tags: [follow-up, short]      # optional
  talk:                         # optional: what was said before, `ago` seconds earlier
    - { who: them, ago: 15, text: "Have you worked with databases?" }
    - { who: you, ago: 8, text: "Yes, I prefer PostgreSQL to MongoDB." }
  previous: "Have you worked with databases?" # optional: the last sentence of Them
  target: "Why?"                # the sentence to judge
  expect:
    category: [technical_experience, technical_knowledge] # every category that fits
```

The repository is public: use made-up people, companies and projects only.

## How it works

```text
cases/*.yaml -> runner -> promptfoo -> bridge -> NexQ's code -> model
                             |
                          checks -> results/
```

- The **bridge** (`src-tauri/examples/eval_bridge.rs`) builds the prompt with the app's own code, so a changed prompt is tested as it is. It is rebuilt before every run and does not read your app settings.
- A **check** (`checks/`) is a function that compares a reply with what the case expects. It has a unit test that runs with `npm test`, so it must not import the packages of `evals/`.
- Only `runner/promptfoo.ts` knows [promptfoo](https://www.promptfoo.dev/).
