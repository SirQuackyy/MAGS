# Task evidence evaluation

Run from the client workspace with the existing Rust toolchain.

```sh
cargo test -p studio-core --lib coordination::knowledge:: -- --nocapture
```

The tests run against temporary SQLite databases and synthetic cards. They do not contact an agent, a paid provider or a live project.

## What is scored

The frozen `held_out.json` contains two fictional project histories, 14 questions and 18 required source references. Its SHA-256 is `2f712ba08bd0f2dacead587b83d6a936e936b41670b12ba8fb51699681761875`. A second reviewer inspected the labels before the scored run. Each project uses a separate database. Its questions were written after its historical cutoff and cannot enter the search corpus. Each history has twelve eligible rows and four deliberately excluded rows. Every eligible row also has a future checkpoint.

The scorer passes the cutoff into the normal retrieval function and parses the evidence packet an agent would receive. It checks the project-specific idea ID, task ID, title, state, observation time and checkpoint. A result that fails any check counts as stale or ungrounded.

- **Recall@5** counts correctly grounded required references across all questions, divided by all required references. Each question returns at most five history rows.
- **Complete queries** require every labeled source for that question to be present.
- **Stale row rate** divides stale or ungrounded history rows by all emitted history rows. An empty answer contributes no rows and misses all its required references. A fresh but irrelevant result hurts relevance, even though it passes the freshness check.
- **Exact reference first** checks six questions with a designated first result. A matching document path identifies a relevant source. In particular, the press plate source refers to a validation input and does not establish who produced that file.

The separate contract tests check five declared specialist assignments and reject five incorrect roles. They exercise a second audio producer, optional inputs, inactive conditions, independent workers, missing or mismatched required outputs, invalidated producer pins, changed task details and explicit QA requirements. These controls assess deterministic graph and packet behavior. They do not score an AI's ability to generate a plan, run the QA suite or prove a candidate safe to publish.

## Recorded replay

The comparison used an isolated Rust test harness with prebuilt dependencies. For the baseline, the retrieval module from `04fbe0fa` received the same test-only cutoff and fixture. The graph, labels and scoring logic were held fixed.

| Metric | Baseline | First frozen run | Follow-up replay |
| --- | ---: | ---: | ---: |
| Required evidence recall@5 | 14/18 (77.78%) | 16/18 (88.89%) | 17/18 (94.44%) |
| Complete queries | 10/14 | 12/14 | 13/14 |
| Exact reference first | 4/6 | 6/6 | 6/6 |
| Stale or ungrounded history rows | 0/30 | 0/32 | 0/32 |

The first frozen run found the two actual stored checkpoints ahead of later notes quoting the same hashes. Each project recovered eight of nine required references. The compiled handoff control also exposed a separate failure in the baseline. A legitimate compiler annotation made an approved task appear to have been changed, so its evidence packet disappeared.

The initial two misses were both question 7. The vessel question returned compass and checklist records instead of the boarding control task. The rotating page question returned no rows. After inspecting those misses, we reused the existing project tokenizer to normalize plurals and split identifiers in the query. Literal names still receive exact-match priority. Normalized terms that pass the existing length cutoff seed the similarity lookup. Query expansion is bounded to 600 terms and adds no corpus scan or external request.

The follow-up replay found the rotating page task through a shared normalized term. The vessel case returned no matches. The history supplies no shared content term or explicit relationship to ground that paraphrase. The project scores are now 8/9 with 0/14 stale rows for tidal-yard and 9/9 with 0/18 stale rows for paper-observatory. The labels were unchanged. Only the initial run was blind to these misses. Use a new independently labeled set to estimate future generalization.

This is a small synthetic regression check. It does not estimate field reliability, first-pass QA acceptance, correction turns, token usage or cost per accepted output. The historical cutoff filters recorded timestamps. It cannot reconstruct bytes overwritten without a new timestamp.

## Explicit references and project replay

The corpus for similarity search stays at 512 eligible recent rows. When that window fills, a separate indexed lookup searches older eligible tasks by literal task identifier or the latest valid Git checkpoint at the cutoff. A summary repeating a checkpoint cannot take precedence over the actual checkpoint. Both channels share the five-row output budget, the exclusion rules and the final recheck. This does not expand fuzzy, path or symbol history beyond the similarity window.

For a local, read-only check on an explicitly selected project, run the ignored test below from the client workspace. It reads a consistent SQLite snapshot. The test emits aggregate counts only.

```sh
MAGS_REFERENCE_REPLAY_DB=/path/to/project/.gamedev-studio/studio.db \
  cargo test --locked --offline -p studio-core --lib \
  coordination::knowledge::replay::project_literal_reference_replay -- --ignored --exact --nocapture
```

Each query uses a non-cancelled task in an approved workflow. The eligible sources must have last updated before the requesting workflow was created. A label is a literal hyphenated task ID in the current title or description that uniquely identifies a completed task in another eligible workflow. Ambiguous mentions are counted separately. The test compares the five ranked source identities with these labels, independently of the similarity window. The future-or-self counter checks timestamps and source workflow only. This retrospective check cannot reconstruct overwritten descriptions, infer whether a mention was necessary, assess natural-language paraphrases or measure QA acceptance.
