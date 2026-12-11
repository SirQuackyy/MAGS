# Accessibility audit and store kit

Two right-pane tabs. Both work on the open project and write only inside it;
nothing is uploaded anywhere.

## Accessibility

**Run audit** checks:

| check | needs | rule |
|---|---|---|
| Text contrast | UXML/USS (always); uGUI/TextMeshPro/UI Toolkit at runtime (Unity open) | WCAG 2.2 AA 4.5:1, large text (≥ 24 px, or bold ≥ 18.66 px) 3:1; AAA noted. With a screenshot the rendered pixels are measured too (textured panels, gradients). |
| Text size | same | < 12 px error, < 18 px warning (1080p reference; ≥ 28 px for TV/Steam Deck) |
| Input | `*.inputactions` | every action has a keyboard/mouse **and** a gamepad binding (pointer-only UI actions exempt) |
| Hold / multi-tap | `*.inputactions` | listed, so you can offer toggles |
| Rebinding | C# | a script calls `PerformInteractiveRebinding` (fix: install the **Accessibility: control rebinding** starter kit, or ask the Unity Systems agent for `input_rebind_ui_create`) |
| Subtitles | voice clips (folders `Voice`/`VO`/`Dialogue`… or the `voice` label) | a localization key names each clip (`subtitle.<clip>`, `VO/<clip>`, `<clip>`) |
| Colour vision | screenshot | dominant colours that differ normally (ΔE ≥ 20) but collapse (ΔE < 10) under protan/deutan/tritan |
| Flashing | **Flash test** (3 s Play Mode capture at 15 fps) | WCAG 2.3.1: at most 3 general flashes per second over ≥ 25 % of a 10° field (a 3×3 screen grid cell); saturated-red flashes are not analysed |

Colour-vision previews use the Machado et al. (2009) matrices at full severity in
linear RGB, plus achromatopsia (luminance). **Write Docs/ACCESSIBILITY.md** saves the
report (and `Docs/QA/accessibility.json`). Agents get the same audit through the
`accessibility_audit` MCP tool (QA Telemetry, 2D/UI Design).

Live checks need the Unity Editor open on the project with bridge 0.6.0
(`ui_colors_dump`, `screenshot`, `capture_frames`). Press Play first so runtime-built
UI is included.

## Store kit

1. **Trailer source**: **Record in Unity** runs the bridge's `trailer_capture` (Play
   Mode, 30/60/90 s, 1920×1080 @ 30 fps), optionally driven by a recorded playtest
   from `Tests/Replays/`. With [Unity Recorder](https://docs.unity3d.com/Packages/com.unity.recorder@latest)
   (`com.unity.recorder` ≥ 4.0) installed you get an H.264 MP4 with audio; without it the
   Game view is captured frame by frame (fixed time step, no audio) and encoded with ffmpeg.
   **Use a video…** takes any existing recording.
2. **Cuts**: ffmpeg samples the video at 4 fps (64×36 grey), scores every second for
   motion and scene changes (black and static seconds score low), picks the best
   non-overlapping 3 s windows, and joins them in time order with 0.5 s crossfades
   into a 30 s or 60 s reel (`-c:v libx264`, `mpeg4` if this ffmpeg has no x264).
   **GIF** picks the best 6 s and steps the size down (640 → 200 px, 15 → 8 fps)
   until it fits in 8 MB. **Screenshot set** grabs 6 high-scoring moments ≥ 2 s apart,
   plus 1920×1080 store crops.
3. **Store images**: crops the key art (or the best frame) to each size around the
   most detailed region (Sobel edge energy) and resizes with Lanczos. **Title overlay**
   draws the game name with ffmpeg `drawtext` and a system bold font (not on the
   library hero, the logo or screenshots, which must not carry text).

Sizes were checked against the Steamworks and itch.io documentation on 2026-12-11:

| store | asset | size |
|---|---|---|
| Steam | header capsule | 920×430 |
| Steam | small capsule | 462×174 |
| Steam | main capsule | 1232×706 |
| Steam | vertical capsule | 748×896 |
| Steam | screenshots | ≥ 1920×1080, 16:9 |
| Steam | page background | 1438×810 |
| Steam | library capsule | 600×900 |
| Steam | library header | 920×430 |
| Steam | library hero | 3840×1240 (no text; centre 860×380 safe area) |
| Steam | library logo | transparent PNG, 1280 wide and/or 720 tall |
| itch.io | cover image | 630×500 (315:250; 315×250 minimum) |
| itch.io | screenshots | any size, 3–5 recommended |

Output goes to `Marketing/<YYYY-MM-DD>/` (`trailer/`, `clips/`, `screenshots/`, `store/`).
A `Marketing/.gitignore` keeps videos and GIFs out of git; the PNGs are committed.
ffmpeg comes from the toolchain wizard (winget `Gyan.FFmpeg` on Windows, Homebrew
`ffmpeg` on macOS).
