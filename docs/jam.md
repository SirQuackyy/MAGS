# Game jam mode

Start a jam in the **Jam** tab by entering a theme, a duration (48 h by default), the target platforms, any constraints, and the milestones. The defaults are Concept 5 %, Playable 35 %, Content 65 %, Polish 85 % and Submit 100 %.

## Planning

1. The ideation agent writes a **scope-cut plan**:
   - **must-haves**: the MVP, in build order;
   - **nice-to-haves**;
   - a **cut list** of ideas it deliberately leaves out;
   - **controls** text.
2. The plan is saved to `Docs/Jams/<date>-<theme>/PLAN.md`. If `Docs/CONTROLS.md` does not exist yet, it is created from the controls text.
3. Must-haves go into the Backlog first, at priority 1. Nice-to-haves follow at priority 3.

## Jam preset

While the jam runs, these settings apply. Your previous settings come back when the jam ends.

- The autopilot is on, routes small tweaks to Quick Edit, and keeps going after a failure.
- **Blueprints:** Tier-1 blueprints are auto-approved only if you ticked it, and only while must-haves remain. Nice-to-haves always wait for you.
- **Assets:** the asset gate stays manual unless you ticked auto-accept.
- **Token budget:** an optional jam budget becomes the autopilot run cap.

## Countdown and scope cutter

The banner under the top bar shows the time left, the next milestone, and whether you are on track.

- **Behind schedule** means the expected feature work is more than the time left before the Content milestone, when polish starts.
  - Expected work = remaining items × the median duration of finished backlog items, or the plan's estimates when there is no history yet.
  - That total is divided across the autopilot's parallel feature lanes.
- When you fall behind, the **scope cutter** proposes cuts until the jam is back on schedule:
  - nice-to-haves first, then must-haves;
  - within each group, the item planned last goes first.
- Nothing is cut until you click **Cut**. **Keep** dismisses a proposal.

## Submission checklist

The checklist tracks:

- a build for every target platform (remote runner builds count);
- every must-have done or cut;
- the itch.io page settings and a version;
- 3 or more screenshots or GIFs under `Marketing/`;
- `Docs/CONTROLS.md`;
- credits for every library or generated asset: each `*.license.json` / `*.provenance.json` must be named in `Docs/CREDITS.md`.

**Submit** opens the Ship tab. Publishing always goes through its dry run and explicit upload confirmation. Nothing is ever published automatically.

## Ending the jam

**End jam** skips the remaining queued items and writes `RETRO.md`. The retrospective covers what shipped, what was cut, failed or left unfinished, tokens used, builds, the checklist, and estimates vs actual time. Your autopilot settings are then restored.
