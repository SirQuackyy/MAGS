# Audio & Sound MEMORY

## Unity AudioMixer group hierarchy
- (example) `Master` → `Master/SFX` (→ `SFX/Player`, `SFX/Enemies`, `SFX/World`), `Master/Music`, `Master/UI`, `Master/Ambience`.

## Pitch / volume randomization ranges
- (example) Footsteps: pitch 0.92–1.08, volume 0.85–1.0; hits: pitch 0.95–1.05; UI: no randomization.

## Spatial 3D rolloff defaults
- (example) Logarithmic rolloff, min distance 1 m, max distance 30 m; spatial blend 1.0 for world SFX, 0.0 for UI/music.
