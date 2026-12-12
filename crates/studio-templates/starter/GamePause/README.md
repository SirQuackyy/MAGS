# Pause menu

Add `GamePauseMenu` to your gameplay scenes (`system_kit_hookup kit=pause-menu` also adds the
settings menu and save slots it opens). Esc / gamepad Start toggles it; B inside Settings or
Save slots goes back one screen.

Pausing sets `Time.timeScale = 0`, `AudioListener.pause = true` (set
`AudioSource.ignoreListenerPause` on UI sounds), turns off `StarterInput` and frees the cursor.
Gameplay code can check `GamePauseMenu.IsPaused` or listen to `GamePauseMenu.PausedChanged`.
Set **Main menu scene** in the inspector to show the Main menu button.

It replaces the core kit's simple `PauseMenu` (disabled automatically when both are present).

String keys (`UI` table): `pause.title`, `pause.resume`, `pause.settings`, `pause.save`,
`pause.load`, `pause.main_menu`, `pause.quit`, `pause.hint`.
