# Settings menu

Add `SettingsMenu` to a GameObject in every scene that can open it (the studio's
`system_kit_hookup kit=settings-menu` does this), then call `SettingsMenu.Instance.Open()`.
The pause-menu and main-menu kits show a Settings button automatically.

- **Graphics** resolution, window mode, v-sync, quality, frame-rate cap, render scale (URP)
- **Audio** master / music / effects through the core AudioManager; assign an AudioMixer with
  exposed `MasterVolume`, `MusicVolume`, `SfxVolume`, `VoiceVolume` to also drive the mixer
- **Controls** opens the accessibility kit's `RebindingScreen` (Input System); hold-to-toggle
- **Gameplay** language (Unity Localization locales), subtitles, camera sensitivity, invert Y
- **Accessibility** text & UI size, colour-blind mode, reduce flashing, screen shake

Everything is saved with the core `SaveSystem` (slot `settings`) and applied on boot.
Read values in gameplay code: `SettingsStore.Current.invertY`, `.cameraSensitivity`,
`.subtitles`; react with `SettingsStore.Changed += s => …`.

String keys (`UI` table): `settings.title`, `settings.reset`, `settings.tab.graphics|audio|controls|gameplay|accessibility`,
`settings.graphics.resolution|window_mode|fullscreen|borderless|windowed|vsync|quality|fps_cap|unlimited|render_scale`,
`settings.audio.master|music|effects|voice`, `settings.controls.rebind|no_rebinding|needs_input_system|hold_to_toggle`,
`settings.gameplay.language|subtitles|camera_sensitivity|invert_y`,
`settings.access.text_size|colorblind|cb_none|cb_protanopia|cb_deuteranopia|cb_tritanopia|reduce_flashing|screen_shake|hold_to_toggle`.
