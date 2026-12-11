# UI kit (shared by the system kits)

- `Resources/StarterTheme.uss` — every colour, radius and font size of the starter screens as
  `--studio-*` variables on `.studio-theme`. Change them here (or override `.studio-theme` in
  your own sheet) to restyle settings, pause, main menu, save slots, photo mode and inventory
  at once. The studio's style bible uses the same names.
- `ScreenHost` — UIDocument + one shared PanelSettings (its `scale` follows the text-size
  setting), focus helpers for gamepad navigation, and an EventSystem when the scene has none.
- `UiText.Get(key, fallback)` — labels from the `UI` string table when Unity Localization is set
  up (`ui.back`, `ui.close`, `ui.yes`, `ui.no` here; each kit lists its keys).
- `UiStack` — screen stack (settings over pause …), Esc / gamepad B goes back.
- `AccessibilityOptions` — text scale, screen-shake strength, reduce flashing, colour-blind mode,
  hold-to-toggle; `Changed` fires on every change. The feel kit picks up shake/flash settings
  automatically; subscribe your colour-blind filter or palette swap to `Changed`.
