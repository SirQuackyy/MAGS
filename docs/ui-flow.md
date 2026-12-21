# UI flow designer and sketch-to-level

Two studio tabs (and the matching agent tools) for drawing things instead of describing them.

## UI flow (`Design/ui/flow.toml`)

The game's screens and how players move between them.

| part | what it is |
|---|---|
| screen | `id`, `title`, `kind` (`full` replaces the current screen, `modal` opens over it with a backdrop, `hud` in-game overlay without focus, `overlay` toast/banner), `transition` (`none`, `fade`, `slide_left`, `slide_up`, `scale`), `back` (`pop` = previous screen, `none`, `to:<screen>`; HUDs default to `none`), `root = true` for screens gameplay code shows directly |
| element | wireframe box on a **32 × 18** grid: `kind` (`title`, `label`, `text`, `button`, `toggle`, `slider`, `dropdown`, `list`, `image`, `panel`, `input`), `text`, `rect = [x, y, w, h]`, `focus = true` (default focus), button `action` (`navigate:<screen>`, `open:<screen>`, `back`, `quit`, `event:<Name>`), `bind` (value name for the controller) |
| edge | transitions not driven by a button: `trigger = "action:Pause"` (an Input System action — gameplay calls `UIFlowRouter.Instance.TriggerAction("Pause")`), `"event:PlayerDied"` (`TriggerEvent`), `"timer:3"`, `"button:<element>"` |

**Checks** (live in the tab, `ui_flow {action:"check"}` for agents): broken targets, screens
nobody can reach from the start screen, dead ends, modals that can't close, start screens whose
Back does nothing, buttons without actions, overlapping elements (elements inside a panel are
fine) and **controller navigation**: every screen has one default-focused element and every
focusable element is reachable with the d-pad. The router moves focus with the same rule the
check uses — among elements whose centre is in the pressed direction, the smallest
`forward distance + 2 × sideways offset`.

**Wireframes:** drag on the grid with a tool (button, label, slider, …) — a click drops the
default size; click an element to edit its text, action (quick picks for every screen), binding,
default focus, position and size. **Sketch → wireframe** sends the chosen mock-up to the 2D/UI
agent and opens the original and proposed wireframes together. Select a control to inspect its
action or binding. **Apply to draft** changes the draft. **Discard proposal** leaves it as it was.
**Revert applied wireframe** restores the pre-proposal controls while the applied screen still
matches. Use **Save flow** to persist the draft.

**Build screens** generates offline from the saved draft. If there are unsaved edits, the button
reads **Save and build screens**. A failed save stops the build. The build writes, for every screen:

| file | regenerated? |
|---|---|
| `Assets/_Project/UI/Flow/Screens/<Name>.uxml` + `.uss` | every build — change the flow, not these |
| `Assets/_Project/Scripts/UI/Flow/<Name>Screen.cs` | **once** — yours to edit (bind sliders, toggles, lists in `OnShow`) |
| `Assets/_Project/UI/Flow/flow.json` + `UIFlowConfig.asset` | every build |
| `Assets/_Project/Scripts/Starter/UIFlow/` (the `ui-flow` starter kit) | installed once, never overwrites your edits |

The USS takes its colours from your project's USS custom properties (names containing
`accent`/`primary`/`brand`, `background`/`bg`, `panel`/`card`/`surface`, `text`/`foreground`,
`border`) with the style bible's palette (or a neutral dark theme) as fallback, and adds
hover/focus/active states and the transition. Every generated UXML goes through the
resolution matrix (1080p, 4K, 21:9 ultrawide, 16:10); problems are listed under the graph.

**Build + wire into Unity** requires the project's attached Editor. It also runs the bridge's
`ui_flow_build` to import the files and add a "UI Flow" GameObject to the open scene. The object
has a UIDocument and `UIFlowRouter` using the project's PanelSettings or a new 1920×1080
scale-with-screen-size asset. If the bridge reports pending compilation, wait until compilation
finishes before requesting the wiring step again.

The 2D/UI and Unity Systems roles can call `ui_screen_generate` with one `screen` and
`previewOnly: true`. It renders a proposed wireframe at the four standard resolutions using
temporary files and attaches the verified images to Workflow for review beside Scene. A
preview-only request leaves the saved flow and Unity Assets unchanged.

If an assembly definition covers `Assets/_Project/Scripts/UI/Flow/`, add `Game.Starter.UIFlow`
to its references (the build warns when this is needed).

### Runtime (`Game.Starter.UIFlow`)

```csharp
UIFlowRouter.Instance.TriggerAction("Pause");      // follow action:Pause edges from the current screen
UIFlowRouter.Instance.TriggerEvent("PlayerDied");  // raise FlowEvent + follow event:PlayerDied edges
UIFlowRouter.Instance.FlowEvent += name => { if (name == "StartGame") LoadLevel(); };
UIFlowRouter.Instance.Navigate("main_menu");       // or Open("settings"), Back()
```

Esc / gamepad B (UI Toolkit's `NavigationCancelEvent`) runs Back; arrow keys / d-pad move focus
spatially (sliders keep left/right for their value, lists keep up/down).

### Agents

`ui_flow` (2D/UI and Unity Systems edit; Ideation and the Orchestrator read) and
`ui_screen_generate` (2D/UI writes UXML/USS; Unity Systems writes everything and can
`wireScene`). Pass `image` to `ui_screen_generate` to look at a mock-up, then call it again with
the wireframe.

## Sketch level (`Design/levels/<Name>.sketch.json`)

Paint a level and turn it into the same layout the level generator makes, so the same
validator and `level_build` apply.

| glyph | tile | built as |
|---|---|---|
| `#` | wall | wall |
| `.` | floor | floor (raised by its level) |
| `D` | door | floor + a lintel above head height (or `tileMap.door` prefab) |
| `~` | water | sunken trigger volume — not walkable, off the NavMesh; a solid `Water` tilemap in 2D |
| `O` | pit | a hole |
| `/` | ramp | paint it at its **low** level; it rises toward the neighbour one level higher |
| `S` `G` `E` `P` `^` | spawn, goal, enemy, pickup, hazard | markers / hazard floor |
| ` ` | empty | nothing |

Tools: brush (sizes 1–9), rectangle, line, fill, floor level (0–9), undo/redo, zoom. Checks run as
you draw: exactly one spawn and goal, the goal and every enemy/pickup reachable, ramp problems,
and **pacing** — enemies, pickups and hazards per fifth of the distance from the spawn.

**Import drawing / photo:** the image is averaged over the grid and clustered into 2–8 colours;
map each colour to a tile (dark → wall, light → floor, blue → water, … are suggested). A coloured
blob for spawn/goal/enemy/pickup becomes one marker. **Ask agent to clean up** sends the sketch to
the Ideation agent (fixes leaks and stray cells, keeps the shape; Undo reverts).

**Build** writes `Assets/_Project/Levels/<Name>.level.json` and builds it (3D blockout,
ProBuilder or 2D Tilemap) into `Assets/_Project/Scenes/Levels/<Name>.unity`. **Decorate** starts a
task for Unity Systems (build + props, lighting, marker prefabs; walkable space stays as drawn) or
3D Modeling (a modular kit sized for the grid).

Agents: `level_sketch` (`list`, `get`, `new`, `set`, `paint` ops, `import_image`, `export`) —
Unity Systems and Ideation edit, 3D Modeling reads.
