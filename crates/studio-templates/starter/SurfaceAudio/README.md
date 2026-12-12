# Surface audio (starter kit `surface-audio`)

Footsteps and impacts that sound different on grass, gravel, wood, metal, stone, water, snow and carpet.

1. **Studio → Surface audio**: check the surface × event matrix, *Generate missing* (free procedural
   takes, or ElevenLabs with a cost preview), review/accept the takes, then **Build** — this writes
   `Assets/_Project/Audio/SurfaceAudioMap.asset`.
2. Add **Footsteps** to the player (assign the map). Steps come from distance travelled or from
   animation events calling `Footstep` (string parameter `left` / `right` optional). Landings are
   detected from the ground probe, or call `Land()` from your controller.
3. Add **ImpactAudio** to physics props (crates, barrels, debris).
4. Optional: **AudioOcclusion** on looping/ambient sources, **SurfaceType** on objects whose
   surface should be explicit. *Reverb zones* (Surface audio tab or `reverb_zones_build`) adds
   `AudioReverbZone`s per room.

Detection order: `SurfaceType` → collider physics-material name → dominant terrain layer → tag →
`defaultSurface`. Route everything to a mixer group with `SurfaceAudioVoices.Output = group;`.
