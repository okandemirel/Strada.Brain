# Model selection

Brain reads what each configured account serves, tries new models on small work,
keeps a record of how each model does at each kind of work, and gives work to a
model accordingly. With nothing measured better, it runs what you configured.

The code is in `src/agents/providers/selection/`.

## Words

- **Seat**: one configured provider credential at its configured endpoint.
- **Candidate**: a `(seat, model)` pair. Only a model that the seat's own model
  list names, or that you configured, can be one. A price feed never adds a
  model, an endpoint or a credential.
- **Newcomer**: a candidate you did not configure.
- **Kind of work**: planning, implementation, review, analysis, coordination or
  debugging.

## Settings

| Setting | Default | Meaning |
| --- | --- | --- |
| `MODEL_SELECTION` | `auto` | `off`: no probing and no choosing |
| `MODEL_PINS` | empty | `seat:model,...`: no other model runs on that seat |
| `MODEL_EXCLUDE` | empty | ids or `*` patterns, optionally `seat:`-prefixed |
| `MODEL_PRICE_CEILING` | your dearest configured model | blended $ per million tokens (0.25 input + 0.75 output) |
| `MODEL_PROBES_PER_DAY` | `3` | `0`: no probing, so no newcomers |

An unreadable value stops the boot. `PROVIDER_CHAIN` with
`PROVIDER_CHAIN_STRICT` still decides which providers may be used at all.

Limits that always hold:

- An excluded model is never probed or picked.
- A model with an unknown price counts as above the ceiling.
- A paid model does not take over while a free seat is live.
- A pin stays: `MODEL_PINS`, a delegation tier set by `DELEGATION_TIER_*` or on
  the dashboard, `CAMPAIGN_ACCEPTANCE_WRITER`, and `/model pin`. Undo a
  `/model pin` with `/model reset`. A plain `/model` choice is not a pin: a model
  measured better may replace it.
- `OPENAI_MODEL` on a ChatGPT subscription is sent unless a model from that
  account's own list is chosen.

## Where the facts come from

- **Which models exist:** each account's own model list, read at boot and every
  6 hours. A list that cannot be read changes nothing. A model missing from a
  list that was read is gone at once.
- **Price, context window, output cap, vision:** the seat's own list where it
  says, then the price feeds (models.dev, then LiteLLM) for that seat, then the
  built-in catalogue for what no feed states. A price nobody states is
  `unknown`, never 0.
- **Request shape:** a provider sends no thinking, sampling or forced tool choice
  fields, so a newer model runs on its own defaults. Facts and feeds can only
  turn a field off. `response_format` is turned on for a model only after a probe
  sent it and the reply validated. Provider documentation:
  [Claude models](https://platform.claude.com/docs/en/api/typescript/models/list),
  [chat completions](https://developers.openai.com/api/reference/resources/chat/subresources/completions/methods/create/),
  [OpenCode](https://opencode.ai/docs/go/).

## Probe

A newcomer inside your limits is asked four things with fixed synthetic prompts:
to answer, to call a tool with valid arguments, to return valid structured output,
and to write a small C# class that parses. At most 7 calls per model and
`MODEL_PROBES_PER_DAY` models a day, each paid call asked of the budget first.

A failed check is `rejected` and tried again after 30 days. A rate limit, outage
or timeout is `unmeasured` and tried again after 1, 2, 4 and then 30 days.

## Trial and record

A model that passed is tried on low-risk work only: a `cheap` delegation, or a
supervisor node that is not critical. Every fifth such run of a kind goes to a
trial model. The message you type is never a trial.

Each run files one verdict for the exact model that did the work: success, or
failure when the work was sent back, blocked, failed verification, or the model
reported that it could not do it, including because of a blocker outside its
reach. An outage, a quota or a refused request files nothing,
and neither does a review's own judgement.

Over the last 30 days (newest 30), `score = (successes + 2) / (n + 4)`:

| Label | Rule |
| --- | --- |
| unproven | fewer than 5 verdicts |
| strong | score 0.75 or more |
| good | score 0.60 or more |
| mixed | between |
| weak | score 0.40 or less |

A trial stops for a kind once the model is good or strong there, weak, or has 10
verdicts.

## When the model changes

- A newcomer replaces the current model for a kind when it is good or strong on
  that kind and its score is not more than 0.05 under the current model's.
- Another of your configured models replaces the current one only when the
  current one is weak and the other is good or strong.
- A reviewer or verifier needs a strong record of 10 verdicts over all work.
- Price alone changes nothing.

A choice is held for a chat until the model fails there, you change `/model`,
24 hours pass idle, or Brain restarts. A delegation, a node and a background run
decide for themselves.

## When a chosen model fails

The configured model of the same seat answers in the same call, and the seat's
health is not charged. The newcomer is benched: 7 days if the seat does not serve
it, one day after a refused request or credential, the provider's wait (or 45
minutes) after a rate or quota refusal, and from one hour up to a day after three
empty answers in a row.

## What you see

- Log: one `Model pick` line per choice (kind, seat, model, baseline,
  substituted, label, n, price, held, why), and a line when a model is found,
  probed, labelled, benched or gone. One `Model selection` line at boot.
- `/routing info`: mode, ceiling, pins, counts per state, and recent decisions
  with their model.
- Portal, Settings, Routing: the model of each decision, and every candidate with
  its state, reason, price or "unknown", and label and n for the kind of work.
- `GET /api/models/scores`: the same in its `roster` block.

## Limits to know

- A newcomer leaves the trial as soon as it is good. Five successes out of five
  score 0.78, so a current model scoring above 0.83 (roughly 85 to 90 percent
  success) is not replaced, and the newcomer is not tried again until its
  verdicts are older than 30 days.
- A supervisor node is classified from its whole prompt, which can read as
  planning, so a node that reports it could not do implementation work can be
  counted as a success.
- A delegated code change that ends at the iteration limit files no verdict.
- Trials happen only in delegations and supervisor nodes. An installation that
  only chats never tries a newcomer.
- A chat's choice is made at its start and covers the kinds of work that follow.
- A free or new model on trial sees project content; some providers keep or train
  on prompts.
