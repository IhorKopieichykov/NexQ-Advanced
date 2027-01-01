# Changing how questions are found

NexQ finds questions with a classifier: a small local model that gives every sentence of the other side a category. The code then decides from the category whether to answer and how. [ARCHITECTURE.md](ARCHITECTURE.md#the-meeting-pipeline) shows where this sits in the meeting pipeline.

The word lists in `src-tauri/resources/question-packs/` belong to the previous detector and no longer affect the app. Please don't add new ones.

## Where things are

| What | File |
| --- | --- |
| Categories, and how each one is answered | `src-tauri/src/intelligence/interview.rs` |
| Default rules, examples and reply format of the classifier | `src-tauri/src/pipeline/questions/classifier.rs` |
| Which sentences are judged, and again when | `src-tauri/src/pipeline/questions/queue.rs` |
| The list of questions, joining cut ones | `src-tauri/src/pipeline/questions/list.rs` |
| Queueing and running the answers | `src-tauri/src/live_answers/` |

## Changing the prompt

You can try new rules and examples without building anything: edit them in **Settings > Classifier LLM Providers** and click **Test Model**.

Keep the rules short and general. A small model gets worse when a prompt is fitted to single sentences. Then check the defaults against a real model, loaded in LM Studio (`qwen3.5-4b`, or another one of `evals/models.yaml`):

```bash
npm --prefix evals ci              # once
npm run evals -- classifier
npm run evals -- compare           # what got better or worse since the baseline
```

[evals/README.md](../evals/README.md) tells how to read the result and add a case.

## Adding a category

1. Add it to `Category` and `Category::ALL`, and to `needs_answer` if it needs no answer.
2. Say in `answer_rules` how it is answered.
3. Describe it in the classifier's `DEFAULT_PROMPT`. A test checks that every category is described there.
