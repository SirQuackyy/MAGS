# Workflow architecture after build 63

This document describes the changes on the completion branches. A service deployment, a desktop handoff and an iPhone installation are independent operations.

## Planning and dispatch

Drafts can add a conditional task dependency with a typed contract rule. Every entry in `all` must exist and every entry in `none` must be absent. The available facts come from the proposed card, with the forms `task/ID`, `asset/ID` and `role/slug`. A matching conditional edge is enforced by the same scheduler and cycle checks as a normal dependency. An optional or advisory edge contributes context when its producer exists. None of these can remove a required input.

```json
{
  "targets": ["Assets/Runtime/Bindings.cs"],
  "requiredFiles": ["Assets/Runtime/Bindings.cs"],
  "checks": ["compile"],
  "handoffReview": false,
  "rules": [
    {"kind":"conditional","task":"audio-contract","all":["asset/landing"],"none":[]}
  ]
}
```

A producer with `handoffReview` gets a separate review task before specialist critique. Consumers still receive the producer's output and also wait for its review. A write invalidates a read-only review receipt. The expanded plan goes through approval and final QA. Existing approved plans retain their signed inputs. Use a new reviewed revision to change their graph.

The desktop samples processor load, memory and available space on the project volume every five seconds. Three high samples reduce new admissions. The existing recovery ramp restores capacity. Agent history is scoped to the configured model, effort, persona, host and role. Aborted and paused attempts cannot create successes. The completion estimate uses a neutral prior. It does not change permissions or count as acceptance.

Related-work search fuses path and lexical ranks with local vectors learned by random indexing of up to 512 prior tasks. An in-memory HNSW graph returns approximate matches. MinHash candidate generation and exact shingle comparison flag near duplicates for review. The symbol tool links C# declarations to serialized Unity component and GameObject IDs through importer GUIDs. These are source associations. A running player's dynamically created objects require separate instrumentation.

## Integration

After a task seals its output, MAGS checks the verified tips against the plan base in topological order. It builds a disposable Git tree without checking out a branch. The private `refs/mags/preflight/` ref can include clean siblings while the conflict report identifies excluded tips. The report is advisory. A preview cannot publish a merge, satisfy a dependency, or replace final validation. A failed preview leaves the task receipt intact.

With automatic conflict resolution authorized, independent string edits in `Assets/**/*.strings.json` and append-only references in `.asmdef` files can be combined. Competing edits, renames, duplicate keys, ambiguous ancestors, unsafe file modes and unsupported data shapes return to review. The staged object must equal the synthesized bytes. Unity scene and prefab operations continue through their existing structural checks.

## Verification and licensed workers

Measured coverage uses Unity's [test reference option](https://docs.unity3d.com/Packages/com.unity.testtools.codecoverage@1.2/manual/CoverageBatchmode.html). OpenCover test visits prioritize checks on changed files. Missing, partial or ambiguous data cannot waive required suites.

Only successful final runs for the same workflow, candidate commit, blueprint, required tests, host platform, MAGS binary, Unity configuration and editor hash are eligible for reuse. A cache hit revalidates the run list and archived log and XML digests while holding the batch lease. A changed or missing artifact forces a fresh export. Manual pauses and cancellation take precedence. Final verification remains separate from the warm project pool.

Prewarming is off unless the machine owner provisions `unity-prewarm.json` in the Studio data directory. Place the file outside the project. Configure only licensed seats and explicitly trusted, clean projects. The paths must be canonical and absolute. Each seat and project may occur once, with at most eight configured seats. Each worker uses its own project mailbox. An active Editor, an import lock, a changed project revision, a changed executable or a missing bridge prevents a duplicate launch. Studio leaves a user's Editor open when it exits.

```json
{
  "seats": 1,
  "workers": [{
    "owner": "/absolute/managed/project",
    "project": "/absolute/isolated/checkout",
    "editor": "/absolute/path/to/Unity",
    "editorSha256": "<64 hexadecimal characters>",
    "head": "<40 hexadecimal characters>",
    "version": "<exact project editor version>",
    "seat": 0
  }]
}
```

## Companion recovery

Desktop state changes and the event log commit in the same SQLite transaction. The adapter exports redacted pages of 512 sequence numbers, keyed by desktop feed, with their digests in the current workspace snapshot. Each phone checks the page hash, feed, bounds, sequence order and workspace manifest, then persists the page atomically in account-scoped, protected storage. A restart can replay verified pages offline. Only the visible activity feed is projected. Deleted workflows stay hidden. A projection can contain gaps for redacted and deleted events.

The board loads the latest workflow state independently of history. A partial sync, an older desktop or a restricted snapshot may have only the recent rows. The projection is bounded to 8,192 pages per feed. The desktop journal stays authoritative. APNs is an alert channel and requires separate device delivery testing. A phone that missed a notification can still recover the event history.

The service's runner pool, broker evidence and queue policy are documented in `runner/CLOUD.md` on the matching service branch.
