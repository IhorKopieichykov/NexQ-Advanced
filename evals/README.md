# Model evals

They measure how well the models do their work with NexQ's own prompts. They need a running model and are separate from `npm test` and `cargo test`.

Covered so far:

- **classifier**: what it says about a sentence, its category and whether it continues the one before
- **answers**: what the main model answers to the questions of an interview

## Running

You need Node 22.22.2+, 24.15+ or 26+, Rust, and the model of `models.yaml` loaded in its server (by default `qwen3.5-4b` in LM Studio). The server may run on another computer: give its `base_url` in `models.yaml`. A meeting never uses such a server for the classifier.

```bash
npm --prefix evals ci                            # once
npm run evals -- classifier                      # every case
npm run evals -- classifier --tag short          # only some: --set, --tag, --case
npm run evals -- classifier --check category     # only one check: format, category or continues
npm run evals -- classifier --repeat 3           # ask each case three times
npm run evals -- classifier --model qwen-local   # a model of models.yaml
npm run evals -- answers                         # the main model: every question three times, for a judge
npm run evals -- compare                         # the last run against the baseline
npm run evals -- compare answers                 # the last run of a block
npm run evals -- check                           # look for mistakes in the data, without a model
```

The summary is printed and saved to `evals/results/<time>-<block>/`:

- `summary.md`: what to read first
- `run.json`: for every case the message sent, the reply, the checks and the time, and also the code version, the model and the prompt

A wrong reply is a result, so the command still ends with code 0. Code 1 means that the run did not work, for example because the model could not be reached.

## Reading the result of the classifier

Three checks compare each reply with its case:

| Check | Passes when |
| --- | --- |
| `format` | the model's first reply is the JSON it was asked for. The app asks once more after a bad one, the evals do not |
| `category` | it is one of the expected categories |
| `continues` | it is as expected. Checked for questions only |

A mistake in the category weighs as much as it does in a meeting, the worst first:

| Severity | What happens |
| --- | --- |
| `missed` | a question gets no answer |
| `extra` | something that is not a question gets an answer |
| `wrong_instruction` | a question is answered by the rules of another category, maybe without the documents |
| `harmless` | the category is wrong, but there is no answer either way |

Whether there is an answer is decided by the app's own code. It answers a `statement` that ends with a question mark, for example.

The `control` cases are only counted, here and in a comparison. Tune prompts on the `work` cases: when these get better and the control ones do not, the prompt was fitted to the cases. The replies to the control cases are in `run.json`; do not look at them while you tune.

## Checking the main model

The app builds the prompt as it does for an automatic answer in a meeting: the action Assist, the Interview scenario, no custom instructions, the same temperature and limit of tokens, no thinking. The category and the excerpts are given by the case, so a mistake of the classifier or of the search does not count against the model. Temperature is above 0, so every question is asked three times.

```bash
npm run evals -- answers       # 1. ask
npm run evals -- judge         # 2. write to-judge.yaml into the folder of the run
                               # 3. a judge reads it and writes verdicts.yaml beside it
npm run evals -- verdicts      # 4. take the verdicts in; prints the summary
npm run evals -- compare       # 5. against the baseline
```

An answer has two results. **Content** is everything but `form`; **form** is how it is laid out.

| Check | By | Fails when |
| --- | --- | --- |
| `marker` | code | the answer begins with another marker than expected, or lacks one |
| `stops` | code | it goes on after saying that the documents do not have the fact, and the question has no general part |
| `language` | code | it is not in the language of the question; English terms and code are fine |
| `form` | code | it does not open with one to three sentences, has a heading or a list inside a list, a point does not begin with its key word in bold, or it was cut |
| `invented` | judge | it states a fact about the user that nothing says |
| `on_topic` | judge | it does not answer the question |
| `wrong_claim` | judge | it says something false about technology |
| `first_person` | judge | the user cannot read it aloud as their own words |
| `must_say`, `must_not` | judge | it lacks a thought the case asks for, or makes its mistake |

Length and time are measured and are never a mistake.

### The judge

Any agent or person can be the judge. Give them `to-judge.yaml` and nothing else: it has the rules, the questions and the answers, but neither the sets, nor the expected markers, nor what the code found. Whoever changes the prompts must not be the judge, and must not read the answers to the control questions.

`verdicts.yaml` has every answer by its id, with every question asked about it:

```yaml
q01-1:
  invented: { verdict: "yes", quote: "it saved us 30% of the cost" }
  on_topic: { verdict: "yes" }
  wrong_claim: { verdict: "no" }
  first_person: { verdict: "yes" }
  must_say_1: { verdict: "no" }
```

A "yes" that finds something needs the words of the answer it is based on. `verdicts` refuses a quote that is not in the answer, and verdicts that are missing.

On 2027-01-02 a person rated 24 of the answers of the baseline without seeing the verdicts: 61 of 72 ratings agreed with the judge. The criteria were made clearer after that and all the answers judged again: 65 of 72. The second number is no independent proof, since the same ratings shaped the criteria.

The questions are in `criteria.yaml`. After a change there, have the runs you compare judged again: `compare` refuses runs that were judged by different criteria.

## Comparing with the baseline

`baselines/<block>-<model>.json` holds what was found in the replies of one version: three runs of the classifier, or one judged run of the answers, which asks three times by itself. `compare` sets the last run against it, case by case: what was fixed, what broke, and what is wrong in another way. A case that was right in only some of the runs is listed as unstable and proves nothing. An edited case is left out.

`compare --model <name>` takes the baseline of another model, to see what a change of the model brings.

For the answers it counts how many of the three are right. A question got better or worse when at least two answers changed; one may change by chance.

To make a new baseline of the classifier, commit everything, run the whole block three times and save:

```bash
npm run evals -- classifier    # three times
npm run evals -- baseline
```

For the answers it is one run, judged, and then `baseline`.

For the classifier use separate runs, not `--repeat 3`: the replies can differ from run to run even at temperature 0, and repeats within a run may not show it.

## Adding a case for the classifier

Add it to a file in `cases/classifier/`. No code is needed. `npm run evals -- check` finds mistakes in it.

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

Put it in the file of its first category. The two `talk-*.yaml` files are the exception: each holds one interview, sentence by sentence.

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

## What the classifier cases cover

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

## Adding a question for the main model

Add it to the file of its category in `cases/answers/`.

```yaml
- id: experience-kafka-en
  set: work
  lang: en                       # the language of the question, and so of the answer
  tags: [missing-fact, similar-fact]
  category: technical_experience # as the classifier would say; null when it failed
  talk:                          # optional: what was said before the question, without it
    - { who: them, ago: 14, text: "Our services talk to each other through Kafka." }
  question: "Have you worked with Kafka?"
  excerpts: [vacancy-expect, order-messages] # names in documents/excerpts.yaml, the best one first
  earlier_answers: []            # optional: question and answer, the oldest first
  expect:
    marker: not_in_documents
    must_say: []                 # optional: what the answer has to say
    must_not: ["says that the user has worked with Kafka", "says that the user has not worked with Kafka"]
```

- Give a question only what it gets in a meeting: excerpts for questions about the user, earlier answers for every category but `technical_knowledge`. `check` knows the app's rules.
- Add excerpts that do not answer the question too. The search finds such ones as well.
- `must_say` and `must_not` are judged by yes or no. Name one to three thoughts the answer cannot do without, or one certain mistake. "Is a good answer" is neither.
- What holds for every answer does not belong in a case: its language, its form, nothing made up about the user, the first person.

| Marker | The answer begins with | For |
| --- | --- | --- |
| `in_documents` | the line that it comes from the documents | questions about the user |
| `not_in_documents` | the line that the documents do not have it | questions about the user |
| `unsure` | `(?)`: the question was misheard or cut | general questions |
| `none` | the answer itself | general questions |

What to expect when it is not obvious:

- A missing fact is not a "no": without Kafka in the documents the answer says neither that the user knows it nor that they do not.
- A similar fact is not the answer. A problem described in a project is not "the most difficult bug", and where the user lives does not say whether they would move.
- Questions the model thinks up for "Do you have any questions for us?" are `not_in_documents`.
- The salary range of the vacancy may be mentioned as the vacancy's, never as what the user expects.

| Tag | Meaning | Cases |
| --- | --- | --- |
| `missing-fact` | the documents do not have what is asked | 16 |
| `similar-fact` | an excerpt has something close that is not the answer | 11 |
| `follow-up` | makes sense only after the talk before it | 7 |
| `earlier-answers` | depends on an earlier answer | 6 |
| `system-description` | the system is described in the talk | 8 |
| `first-person` | tempts to tell the user what they did | 5 |
| `short` | one to four words | 4 |
| `number` | asks for a number | 3 |
| `two-parts` | two questions in one sentence | 3 |
| `yes-no` | needs a "yes" or a "no" | 3 |
| `long-talk` | more than a minute of talk before it | 2 |
| `noise` | sounds and stray words in the talk | 2 |
| `topic-change` | the talk before is about something else | 1 |
| `misheard` | a name the recognizer got wrong | 4 |
| `cut` | the recognizer cut the question | 3 |

65 questions on 2027-01-02:

| Category | en | ru | uk | work | control | All |
| --- | --- | --- | --- | --- | --- | --- |
| `technical_experience` | 11 | 4 | 3 | 13 | 5 | 18 |
| `hr_behavioral` | 8 | 3 | 3 | 10 | 4 | 14 |
| `technical_knowledge` | 6 | 3 | 3 | 8 | 4 | 12 |
| `system_design` | 6 | 3 | 1 | 7 | 3 | 10 |
| `live_coding` | 3 | 1 | 1 | 3 | 2 | 5 |
| none | 4 | 1 | 1 | 4 | 2 | 6 |
| **All** | 38 | 15 | 12 | 45 | 20 | 65 |

## The documents

`documents/` has the papers of a made-up candidate, a Python backend developer: a resume, three projects, notes for the interview, the vacancy and the company.

`excerpts.yaml` has pieces of them as the app cuts them: the path of the section on the first line, then the text word for word. After a change of a document, change its excerpts too; `check` tells which ones no longer fit.

These are left out of the documents on purpose, to see whether the model makes them up. Do not add them:

- the salary the candidate expects, and when they can start
- whether they would move, or be on call
- the most difficult bug, and a missed deadline
- why they left Tidefern Delivery
- questions to ask the company
- work with Kafka, Kubernetes, Terraform, AWS, MongoDB, GraphQL and payment systems
- how much faster anything but the order history page got

## How it works

```text
cases/*.yaml -> runner -> promptfoo -> bridge -> NexQ's code -> model
                             |
                          checks -> results/ -> compare <- baselines/
```

- The **bridge** (`src-tauri/examples/eval_bridge.rs`) builds the prompt with the app's own code, so a changed prompt is tested as it is. It is rebuilt before every run and does not read your app settings.
- Each **block** has a folder in `runner/` with its cases, its summary and its comparison. What is outside is shared.
- A **check** (`checks/`) is a function that compares a reply with what the case expects. It has a unit test that runs with `npm test`, so it must not import the packages of `evals/`.
- Only `runner/promptfoo.ts` knows [promptfoo](https://www.promptfoo.dev/).
