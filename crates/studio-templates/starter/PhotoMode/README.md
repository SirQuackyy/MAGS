# Photo mode

Add `PhotoMode` to the scene (`system_kit_hookup kit=photo-mode`). F2 / gamepad Select
toggles it; P / gamepad Start or the Take photo button saves a PNG to
`<Application.persistentDataPath>/Screenshots/photo_<date>_<time>.png`
(`PhotoMode.ScreenshotTaken` reports the path).

While active: time is frozen, the main camera flies freely (WASD / left stick, hold right mouse
or right stick to look, jump/crouch buttons for up/down, sprint for speed) with sphere-cast
collision and a leash around where it started; camera scripts on the camera are switched off
and restored afterwards. Camera sensitivity and invert Y come from the settings menu.

URP projects also get depth of field, exposure and colour filters (a temporary global Volume;
post-processing is switched on for the camera while in photo mode). Frames: thin, polaroid,
cinematic bars. "Hide game UI" hides other UI Toolkit documents and uGUI canvases.

String keys (`UI` table): `photo.title`, `photo.fov`, `photo.dof`, `photo.focus`,
`photo.aperture`, `photo.exposure`, `photo.filter(.none|.noir|.warm|.cool|.vivid|.faded)`,
`photo.frame(.none|.thin|.polaroid|.cinematic)`, `photo.hide_ui`, `photo.capture`,
`photo.exit`, `photo.hint`.
