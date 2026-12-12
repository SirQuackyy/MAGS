# Weather, day/night & water — and vehicles

Two runtime starter kits plus two studio tabs (bridge 0.10.0):

| kit | assembly | what you get |
|---|---|---|
| `environment` | `Game.Starter.Environment` | `TimeOfDay`, `WeatherSystem`, `WaterVolume`, `BuoyantBody`, `UnderwaterEffect`, `EnvironmentMusicLink`, `EnvironmentProfile` |
| `vehicles` (needs `core`) | `Game.Starter.Vehicles` | `CarController`, `BoatController`, `HoverController`, `VehicleCameraHook`, `VehicleProfile` |

Install either with `unity_starter_kit_install kit=environment` / `kit=vehicles`,
or with the Kits button in the studio. Both compile without optional packages; the
vehicle kit reads input through the core kit's `StarterInput` (Input System when
installed, otherwise the legacy Input Manager).

---

## Environment

### The spec (`Design/environment/<name>.toml`)

```toml
name = "Island"

[day]
start_hour = 9.0
day_length_minutes = 24.0   # real minutes per 24 game hours
latitude = 40.0             # sun path; −90..90
declination = 0.0           # season: 0 equinox, 23.44 northern summer, −23.44 winter
north_offset = 0.0          # rotates the compass to the level's north
moon = true

[[day.key]]                 # lighting at an hour, blended between keys
hour = 7.5
lighting_preset = "Golden Hour"   # borrow sun/ambient/fog from a Lighting preset…

[[day.key]]
hour = 19.5                 # …or give the values yourself
sun_color = "#FF7A4A"
sun_intensity = 0.15
ambient_sky = "#3C3C6A"
ambient_equator = "#4A3A4A"
ambient_ground = "#1A1616"
fog_color = "#6A4C5A"
fog_density = 0.005
sky_exposure = 0.6

[[day.phase]]               # named phases raise PhaseChanged (and drive music)
name = "dusk"
start_hour = 18.0

[weather]
initial = "clear"
default_blend_seconds = 20.0

[[weather.state]]
id = "rain"
label = "Rain"
particles = "rain"          # VFX generator preset built as Weather_Rain (rain | snow | "")
particle_rate = 1.0
fog_density_add = 0.006
wind = 6.0
light_dim = 0.35            # 0..1 of the sun intensity removed
wetness = 0.8               # sets the global shader float _StudioWetness
ambient_loop = "Assets/_Project/Audio/Ambience/rain_loop.ogg"

[[weather.transition]]      # blend times; "*" matches any state
from = "*"
to = "storm"
seconds = 40.0

[[weather.schedule]]        # fixed changes at game hours…
hour = 14.0
state = "rain"

[weather.random]            # …and/or random changes
enabled = false
min_minutes = 4.0
max_minutes = 10.0
weights = { clear = 3.0, rain = 1.0 }

[water]
enabled = true
level = 0.0
wave_height = 0.15
displacement = 1.5          # buoyancy strength (× body weight when fully under)

[music]                     # adaptive music (Music tab) state per phase / weather
phase = { night = "calm_night" }
weather = { storm = "tension" }

[deterministic]             # golden images / batch mode
freeze_in_batch_mode = true
hour = 12.0
weather = "clear"
```

Presets: **Temperate** (showers 14:00–16:00), **Tropical Coast** (random weather,
water), **Arctic** (snow, random). Start from one with `environment_spec
action=presets` or the "Start from" buttons.

### How it is computed (studio and kit use the same formulas)

- **Sun**: hour angle `H = (hour − 12) · 15°`;
  `sin(el) = sin φ sin δ + cos φ cos δ cos H` (φ = latitude, δ = declination);
  azimuth `atan2(sin H, cos H sin φ − tan δ cos φ) + 180°`. The directional
  light's rotation is `(el, az + 180 + north_offset)`. The moon is opposite the sun.
- **Keys** blend linearly between neighbours and wrap around midnight.
- **Weather blends**: a change from A to B takes the first matching transition
  `A→B`, `A→*`, `*→B`, `*→*`, otherwise `default_blend_seconds`; the blend is
  smoothstepped. Fog, wind, dimming, wetness and particle rate mix by the blend.
- **Water** height: `level + sin((x + z) · wave_scale + t · wave_speed) · wave_height`
  — the shader and `WaterVolume.SampleHeight` share it, so buoyancy matches the
  visible waves.
- **Buoyancy** per float point: `clamp01((water − y) / depth_before_submerged) ·
  displacement · mass · g / points`, applied at each point of a `BuoyantBody`
  (plus water drag). With `displacement` > 1 a body settles
  `depth_before_submerged / displacement` below the surface; at ≤ 1 it sinks.

### Runtime API

```csharp
TimeOfDay.Main.HourChanged += h => …;        // every whole hour
TimeOfDay.Main.PhaseChanged += phase => …;   // "dawn", "day", "dusk", "night"…
WeatherSystem.Main.WeatherChanged += (from, to) => …;
WeatherSystem.Main.SetWeather("storm");       // blends with the transition time (or pass seconds)
if (WaterVolume.SampleHeight(position, out float y)) { … }  // or WaterVolume.At(position)
TimeOfDay.Main.Freeze(12f);                    // deterministic golden images
WeatherSystem.Main.Freeze("clear");
```

`EnvironmentMusicLink` forwards phases and weather to the adaptive-music
`MusicDirector` when the music kit is installed (found by name).
`UnderwaterEffect` swaps fog and adds a low-pass on the listener while the
camera is under a `WaterVolume`.

### Environment tab

Start-from buttons and saved specs, a 24-hour timeline (sun colour, ambient sky
and fog strips, sun elevation and intensity curves, key ticks, clickable hour
scrubber), key editing (hour, lighting preset cycle, intensity / fog /
exposure), weather cards (wind, dimming, wetness, fog, particle rate, initial
state), a transition matrix (click a cell to cycle its blend time; `·` = it
falls back to the wildcards / default), schedule and random weather with a
48-hour preview, water settings, checks, **Save**, **Build in Unity**, and
**Live**: status, set time, set weather, freeze / unfreeze.

### Agent tools

| tool | roles | what |
|---|---|---|
| `environment_spec` | unity-systems, 3d-modeling; audio-sound (read); ideation (read/validate) | `presets`, `list`, `get`, `validate`, `save`, `preview` (per-hour sun and colours), `timeline` (weather changes), `events` (hour / phase / weather events and music mappings) |
| `environment_build` | unity-systems, 3d-modeling | writes `Assets/_Project/Shaders/Environment/EnvironmentWater.shader` (from the `water` shader template), builds `Weather_Rain` / `Weather_Snow` particles with `vfx_build`, then bridge `environment_build` (profile asset `Assets/_Project/Settings/Environment/Environment_<name>.asset`, water material, `Environment_<name>` scene object) |
| `environment_live` | unity-systems, 3d-modeling | `status`, `set_time`, `set_weather`, `freeze`, `unfreeze` |

---

## Vehicles

### The profile (`Design/vehicles/<name>.toml`)

One `VehicleProfile` asset drives a car, a boat or a hovercraft. Every numeric
value is `[Tweakable]` (tune live from the Tweak tab while playing). Car values:
mass, centre-of-mass height, front weight share, drag area (Cd·A), downforce,
rolling resistance, max torque + torque curve (`[rpm fraction, torque
fraction]` points), max / idle rpm, gears, final drive, reverse, shift up/down
rpm and shift time, wheel radius, suspension, grip, speed-sensitive steering
(`max_steer_angle` at a standstill blending to `high_speed_steer_angle` at
`steer_reference_kmh`),
brakes / handbrake, anti-roll, traction and stability control, drivetrain
(FWD / RWD / AWD) and differential (open / locked). Boats use thrust, reverse
thrust, rudder torque and water drag (floating comes from the environment
kit's `WaterVolume` when present). Hovercraft use spring raycasts (height,
spring, damper), thrust, turn and side grip.

Presets: **Arcade**, **Sim-lite**, **Drift**, **Heavy truck**, **Kart**,
**Speedboat**, **Hover racer**.

### Estimates

- Wheel force per gear `torque(rpm) · gear · final_drive · 0.9 / wheel_radius`,
  capped by traction `grip · (m·g + downforce · v²) · driven share` (front
  weight share for FWD, rear for RWD, all for AWD).
- Resistance `½ · 1.225 · drag_area · v² + rolling_resistance · m · g`.
- **Top speed** is the fastest speed where some gear's force still beats the
  resistance, limited by drag or by the redline (reported as `limited_by`).
- **0–100 km/h** is a 5 ms time-step simulation with shifts at `shift_up_rpm`
  and `shift_time` without drive.
- Also: peak power and rpm, kW per tonne, top speed per gear, front/rear
  weight and review warnings (upshift above the redline, gear ratios out of
  order, gearbox hunting, launch wheelspin without traction control, unusual
  weight split, very slow 0–100, bouncy hover damping, …).

### Vehicles tab

Preset and saved buttons, kind / drivetrain / differential toggles, a slider
row for each value of the kind, derived numbers, a torque-curve editor (click a
cell to move the selected point; add / remove points; power curve and shift
rpm drawn on top), gears (− / + per ratio, add / remove), notes, **Save**,
**Apply to Unity** (optionally onto a scene object's controller) and the
test-track generator: oval / figure-8 / hill-climb, size and road width, an
ASCII preview and **Build track** (a `level_build` blockout).

### Agent tools

| tool | roles | what |
|---|---|---|
| `vehicle_profile` | unity-systems; ideation (read/estimate) | `presets`, `fields` (ranges and units), `get`, `estimate` (with `overrides` to try changes), `save` |
| `vehicle_apply` | unity-systems | bridge `vehicle_profile_apply`: writes `Assets/_Project/Settings/Vehicles/Vehicle_<name>.asset`; `assignTo` sets the profile on a scene vehicle's controller |
| `vehicle_test_track` | unity-systems | track sketch + layout; `build=true` runs `level_build` in the open scene |

### Camera

Add `VehicleCameraHook` to a vehicle to point the cameras kit's rig (default
state `drive`, built with `camera_rig_build`) at it while it is enabled and
switch back to `explore` when it is disabled.
