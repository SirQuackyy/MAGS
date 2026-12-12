# Golden-image tests and soak tests

Two regression tools for things unit tests do not catch: what the game **looks like**, and what
happens when it **runs for hours**.

## Golden-image screenshot tests (Golden tests tab)

1. **Create** `Tests/Golden/golden.toml` (button on the tab). It starts with the first enabled
   Build Settings scene and a view on its `Main Camera`:

   ```toml
   [defaults]
   resolutions = ["1280x720"]   # every view at every resolution
   mode = "edit"                # or "play": enter Play Mode, warm up, capture
   delta_e = 3.0                # per-pixel perceptual threshold (CIE76 ΔE; 2.3 ≈ just noticeable)
   max_changed_pct = 0.2        # fail above this % of changed pixels …
   min_ssim = 0.985             # … or below this structural similarity
   aa_tolerance = true          # forgive 1-px edge jitter

   [gate]
   mode = "block"               # block | warn | off

   [[scene]]
   path = "Assets/_Project/Scenes/Main.unity"
     [[scene.view]]
     name = "main"
     camera = "Main Camera"                 # copy a scene camera …
     ignore = [[0.85, 0.0, 0.15, 0.08]]     # x, y, w, h fractions: FPS counter, clock …
     [[scene.view]]
     name = "overview"
     position = [0, 12, -12]                # … or a pose
     rotation = [45, 0, 0]
   ```

2. **Run golden tests** captures your project (open Editor, or headless with a GPU when batch
   mode is on) and compares with the baselines. The first run has no baselines: every view is
   *new* — check the captures and **Accept** them (they are written to `Tests/Golden/`; commit
   them with a save point).
3. **Merge gate.** When a feature changes scenes, prefabs, materials, shaders, lighting or render
   settings (`.unity`, `.prefab`, `.mat`, `.shader`/`.hlsl`, volume / render-pipeline assets,
   Quality/Graphics settings, `extra_paths`), the studio captures in the feature's worktree and
   compares with the baselines on *your* branch. Changed views block the merge (`mode = "block"`)
   until you decide on the Golden tests tab:
   * **Accept new baseline** — the capture is committed as the new baseline on the feature
     branch and its SHA-256 recorded; *Re-run merge queue* then passes, and merging the feature
     updates your baselines.
   * **Reject** — the view stays blocking and a backlog bug with baseline, capture and heat-map
     attached asks for the fix.

   Agents cannot slip a baseline past you: QA may only *propose* baselines
   (`golden_accept`, logged in `Tests/Golden/PROPOSED.md`), and the gate counts a baseline the
   feature changed only after you approved exactly that image.

**Determinism.** Captures use a fixed `Random` seed, no MSAA / dynamic resolution, URP post
anti-aliasing and dithering off, motion blur and film grain off (`disable_effects`), and warm-up
renders; Play Mode captures run at a fixed 60 fps timestep. Animated shaders, particles and
clocks still move — mask them with `ignore`. Captures depend on the GPU and driver: keep
baselines from one machine (or raise `delta_e`).

**Reading the diff.** Red → yellow pixels changed (by ΔE), teal pixels are 1-px edge jitter that
was forgiven, blue regions are ignored.

## Soak tests (Soak tab)

Leave the game running for 10 minutes to 12 hours and watch what creeps.

| mode | what drives the game |
|---|---|
| random input | the bridge enters Play Mode and holds seeded random keys / buttons / stick (no tokens) |
| idle | Play Mode without input — what leaks while the game just runs |
| replay loop | a recording from the Playtests tab, replayed back to back |
| AI playtester | AI playtest sessions back to back with a relaxed soak persona (uses tokens) |
| player build | your last build started with `-soak` — needs the **soak** starter kit (SoakProbe) |

Every few seconds a sample records managed / native / graphics memory, GC count, texture / mesh /
material / audio-clip / scene-object counts, frame-time p50 / p95 / max and errors. The tab shows
live charts; at the end the analysis reports:

* **Memory leaks** — a line fitted through the *floor after each garbage collection* (so a
  healthy GC sawtooth is not a leak), with growth per hour and confidence (fit quality × length
  of the run; verdicts need ≥ 10 min, full weight from 30 min).
* **Object leaks** — scene objects, textures, meshes, materials or audio clips that only go up.
* **Frame-time drift** — p95 at the end vs the start.
* **Error bursts** and scattered errors (with the last message).
* **Crashes** — the Editor stopped responding (no heartbeat for 90 s) or the player exited
  before its end marker; the Editor / player log is imported into the Crashes tab.
* **Unexpected Play Mode exits** — an exception that halts play, `Application.Quit`, or someone
  pressed Play.

High findings become backlog bugs with the sample timeline around them; others have a *File bug*
button. Runs live in `.gamedev-studio/soak/<run>/` (`samples.jsonl`, `report.md`); QA reads them
with `soak_report`.

**Safety.** One session at a time, ≤ 12 h; *Stop* ends it early (the samples so far are still
analysed); the bridge exits Play Mode at the deadline even if the studio is closed. Random input
only uses virtual devices the Input System provides; it never touches your OS input.
