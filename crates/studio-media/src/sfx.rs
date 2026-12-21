//! Procedural retro / UI / placeholder sound effects (`sfx_generate`): a port of
//! DrPetter's sfxr synthesiser (square / saw / sine / noise oscillator, ADSR-ish
//! envelope with punch, frequency slide + delta slide, vibrato, arpeggio, duty
//! sweep, resonant low-pass + high-pass filters, phaser, retrigger) and its
//! preset generators. No API key, no network, fully deterministic per seed.
//!
//! Output is 44.1 kHz mono f32, peak-normalised to −3 dBFS; the MCP tool then
//! runs the normal mastering pass (loudness target per kind).

use std::path::{Path, PathBuf};

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};

use crate::audio::{write_wav, PcmBuffer};

pub const SAMPLE_RATE: u32 = 44_100;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    Pickup,
    Coin,
    Laser,
    Shoot,
    Explosion,
    Powerup,
    Hit,
    Hurt,
    Jump,
    Blip,
    Select,
    Click,
    Footstep,
    Whoosh,
    UiConfirm,
    UiBack,
}

pub const ALL_PRESETS: [Preset; 16] = [
    Preset::Pickup,
    Preset::Coin,
    Preset::Laser,
    Preset::Shoot,
    Preset::Explosion,
    Preset::Powerup,
    Preset::Hit,
    Preset::Hurt,
    Preset::Jump,
    Preset::Blip,
    Preset::Select,
    Preset::Click,
    Preset::Footstep,
    Preset::Whoosh,
    Preset::UiConfirm,
    Preset::UiBack,
];

impl Preset {
    pub fn parse(s: &str) -> Option<Self> {
        let k = s.trim().to_ascii_lowercase().replace(['-', ' '], "_");
        ALL_PRESETS.iter().copied().find(|p| p.name() == k)
    }

    pub fn name(self) -> &'static str {
        match self {
            Preset::Pickup => "pickup",
            Preset::Coin => "coin",
            Preset::Laser => "laser",
            Preset::Shoot => "shoot",
            Preset::Explosion => "explosion",
            Preset::Powerup => "powerup",
            Preset::Hit => "hit",
            Preset::Hurt => "hurt",
            Preset::Jump => "jump",
            Preset::Blip => "blip",
            Preset::Select => "select",
            Preset::Click => "click",
            Preset::Footstep => "footstep",
            Preset::Whoosh => "whoosh",
            Preset::UiConfirm => "ui_confirm",
            Preset::UiBack => "ui_back",
        }
    }

    /// Mastering kind the generated file should be normalised as (`ui` or `sfx`).
    pub fn audio_kind(self) -> &'static str {
        match self {
            Preset::Blip | Preset::Select | Preset::Click | Preset::UiConfirm | Preset::UiBack => "ui",
            _ => "sfx",
        }
    }
}

/// Oscillator shape.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Wave {
    Square,
    Saw,
    Sine,
    Noise,
}

/// sfxr parameter block (ranges as in sfxr: mostly 0..1, ramps −1..1).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SfxParams {
    pub wave: Wave,
    pub base_freq: f32,
    pub freq_limit: f32,
    pub freq_ramp: f32,
    pub freq_dramp: f32,
    pub duty: f32,
    pub duty_ramp: f32,
    pub vib_strength: f32,
    pub vib_speed: f32,
    pub env_attack: f32,
    pub env_sustain: f32,
    pub env_decay: f32,
    pub env_punch: f32,
    pub lpf_resonance: f32,
    pub lpf_freq: f32,
    pub lpf_ramp: f32,
    pub hpf_freq: f32,
    pub hpf_ramp: f32,
    pub pha_offset: f32,
    pub pha_ramp: f32,
    pub repeat_speed: f32,
    pub arp_speed: f32,
    pub arp_mod: f32,
    pub sound_vol: f32,
}

impl Default for SfxParams {
    fn default() -> Self {
        Self {
            wave: Wave::Square,
            base_freq: 0.3,
            freq_limit: 0.0,
            freq_ramp: 0.0,
            freq_dramp: 0.0,
            duty: 0.0,
            duty_ramp: 0.0,
            vib_strength: 0.0,
            vib_speed: 0.0,
            env_attack: 0.0,
            env_sustain: 0.3,
            env_decay: 0.4,
            env_punch: 0.0,
            lpf_resonance: 0.0,
            lpf_freq: 1.0,
            lpf_ramp: 0.0,
            hpf_freq: 0.0,
            hpf_ramp: 0.0,
            pha_offset: 0.0,
            pha_ramp: 0.0,
            repeat_speed: 0.0,
            arp_speed: 0.0,
            arp_mod: 0.0,
            sound_vol: 0.5,
        }
    }
}

/// Small deterministic PRNG (SplitMix64) so presets never depend on a global RNG.
#[derive(Debug, Clone)]
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed ^ 0x9E37_79B9_7F4A_7C15)
    }
    fn next_u64(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    /// sfxr `frnd(range)`: uniform in `[0, range)`.
    pub fn frnd(&mut self, range: f32) -> f32 {
        ((self.next_u64() >> 40) as f32 / (1u64 << 24) as f32) * range
    }
    /// sfxr `rnd(n)`: integer in `0..=n`.
    pub fn rnd(&mut self, n: u32) -> u32 {
        (self.next_u64() % (n as u64 + 1)) as u32
    }
}

fn wave_of(i: u32) -> Wave {
    match i {
        0 => Wave::Square,
        1 => Wave::Saw,
        2 => Wave::Sine,
        _ => Wave::Noise,
    }
}

/// The sfxr generator for a preset (plus a few studio presets built on the same knobs).
pub fn preset_params(preset: Preset, rng: &mut Rng) -> SfxParams {
    let mut p = SfxParams::default();
    match preset {
        Preset::Pickup | Preset::Coin => {
            p.base_freq = 0.4 + rng.frnd(0.5);
            p.env_attack = 0.0;
            p.env_sustain = rng.frnd(0.1);
            p.env_decay = 0.1 + rng.frnd(0.4);
            p.env_punch = 0.3 + rng.frnd(0.3);
            // coins always get the classic two-step arpeggio
            if preset == Preset::Coin || rng.rnd(1) == 1 {
                p.arp_speed = 0.5 + rng.frnd(0.2);
                p.arp_mod = 0.2 + rng.frnd(0.4);
            }
        }
        Preset::Laser | Preset::Shoot => {
            p.wave = wave_of(rng.rnd(2));
            if p.wave == Wave::Sine && rng.rnd(1) == 1 {
                p.wave = wave_of(rng.rnd(1));
            }
            p.base_freq = 0.5 + rng.frnd(0.5);
            p.freq_limit = (p.base_freq - 0.2 - rng.frnd(0.6)).max(0.2);
            p.freq_ramp = -0.15 - rng.frnd(0.2);
            if rng.rnd(2) == 0 {
                p.base_freq = 0.3 + rng.frnd(0.6);
                p.freq_limit = rng.frnd(0.1);
                p.freq_ramp = -0.35 - rng.frnd(0.3);
            }
            if rng.rnd(1) == 1 {
                p.duty = rng.frnd(0.5);
                p.duty_ramp = rng.frnd(0.2);
            } else {
                p.duty = 0.4 + rng.frnd(0.5);
                p.duty_ramp = -rng.frnd(0.7);
            }
            p.env_attack = 0.0;
            p.env_sustain = 0.1 + rng.frnd(0.2);
            p.env_decay = rng.frnd(0.4);
            if rng.rnd(1) == 1 {
                p.env_punch = rng.frnd(0.3);
            }
            if rng.rnd(2) == 0 {
                p.pha_offset = rng.frnd(0.2);
                p.pha_ramp = -rng.frnd(0.2);
            }
            if preset == Preset::Shoot || rng.rnd(1) == 1 {
                p.hpf_freq = rng.frnd(0.3);
            }
        }
        Preset::Explosion => {
            p.wave = Wave::Noise;
            if rng.rnd(1) == 1 {
                p.base_freq = 0.1 + rng.frnd(0.4);
                p.freq_ramp = -0.1 + rng.frnd(0.4);
            } else {
                p.base_freq = 0.2 + rng.frnd(0.7);
                p.freq_ramp = -0.2 - rng.frnd(0.2);
            }
            p.base_freq *= p.base_freq;
            if rng.rnd(4) == 0 {
                p.freq_ramp = 0.0;
            }
            if rng.rnd(2) == 0 {
                p.repeat_speed = 0.3 + rng.frnd(0.5);
            }
            p.env_attack = 0.0;
            p.env_sustain = 0.1 + rng.frnd(0.3);
            p.env_decay = rng.frnd(0.5).max(0.15);
            if rng.rnd(1) == 0 {
                p.pha_offset = -0.3 + rng.frnd(0.9);
                p.pha_ramp = -rng.frnd(0.3);
            }
            p.env_punch = 0.2 + rng.frnd(0.6);
            if rng.rnd(1) == 1 {
                p.vib_strength = rng.frnd(0.7);
                p.vib_speed = rng.frnd(0.6);
            }
            if rng.rnd(2) == 0 {
                p.arp_speed = 0.6 + rng.frnd(0.3);
                p.arp_mod = 0.8 - rng.frnd(1.6);
            }
        }
        Preset::Powerup => {
            if rng.rnd(1) == 1 {
                p.wave = Wave::Saw;
            } else {
                p.duty = rng.frnd(0.6);
            }
            if rng.rnd(1) == 1 {
                p.base_freq = 0.2 + rng.frnd(0.3);
                p.freq_ramp = 0.1 + rng.frnd(0.4);
                p.repeat_speed = 0.4 + rng.frnd(0.4);
            } else {
                p.base_freq = 0.2 + rng.frnd(0.3);
                p.freq_ramp = 0.05 + rng.frnd(0.2);
                if rng.rnd(1) == 1 {
                    p.vib_strength = rng.frnd(0.7);
                    p.vib_speed = rng.frnd(0.6);
                }
            }
            p.env_attack = 0.0;
            p.env_sustain = rng.frnd(0.4);
            p.env_decay = 0.1 + rng.frnd(0.4);
        }
        Preset::Hit | Preset::Hurt => {
            p.wave = wave_of(rng.rnd(2));
            if p.wave == Wave::Sine || (preset == Preset::Hurt && rng.rnd(1) == 1) {
                p.wave = Wave::Noise;
            }
            if p.wave == Wave::Square {
                p.duty = rng.frnd(0.6);
            }
            p.base_freq = 0.2 + rng.frnd(0.6);
            p.freq_ramp = -0.3 - rng.frnd(0.4);
            p.env_attack = 0.0;
            p.env_sustain = rng.frnd(0.1);
            p.env_decay = 0.1 + rng.frnd(0.2);
            if rng.rnd(1) == 1 {
                p.hpf_freq = rng.frnd(0.3);
            }
        }
        Preset::Jump => {
            p.wave = Wave::Square;
            p.duty = rng.frnd(0.6);
            p.base_freq = 0.3 + rng.frnd(0.3);
            p.freq_ramp = 0.1 + rng.frnd(0.2);
            p.env_attack = 0.0;
            p.env_sustain = 0.1 + rng.frnd(0.3);
            p.env_decay = 0.1 + rng.frnd(0.2);
            if rng.rnd(1) == 1 {
                p.hpf_freq = rng.frnd(0.3);
            }
            if rng.rnd(1) == 1 {
                p.lpf_freq = 1.0 - rng.frnd(0.6);
            }
        }
        Preset::Blip | Preset::Select => {
            p.wave = wave_of(rng.rnd(1));
            if p.wave == Wave::Square {
                p.duty = rng.frnd(0.6);
            }
            p.base_freq = 0.2 + rng.frnd(0.4);
            p.env_attack = 0.0;
            p.env_sustain = 0.1 + rng.frnd(0.1);
            p.env_decay = rng.frnd(0.2);
            p.hpf_freq = 0.1;
            if preset == Preset::Select {
                p.env_decay = 0.1 + rng.frnd(0.1);
                p.env_punch = 0.2 + rng.frnd(0.2);
            }
        }
        Preset::Click => {
            p.wave = if rng.rnd(1) == 1 { Wave::Square } else { Wave::Noise };
            p.duty = rng.frnd(0.3);
            p.base_freq = 0.55 + rng.frnd(0.3);
            p.env_attack = 0.0;
            p.env_sustain = 0.02 + rng.frnd(0.03);
            p.env_decay = 0.06 + rng.frnd(0.06);
            p.env_punch = 0.4 + rng.frnd(0.3);
            p.hpf_freq = 0.25 + rng.frnd(0.15);
        }
        Preset::Footstep => {
            p.wave = Wave::Noise;
            p.base_freq = 0.08 + rng.frnd(0.12);
            p.freq_ramp = -0.05 - rng.frnd(0.1);
            p.env_attack = 0.0;
            p.env_sustain = 0.03 + rng.frnd(0.04);
            p.env_decay = 0.12 + rng.frnd(0.1);
            p.env_punch = 0.3 + rng.frnd(0.4);
            p.lpf_freq = 0.25 + rng.frnd(0.25);
            p.lpf_resonance = rng.frnd(0.3);
            p.hpf_freq = 0.02 + rng.frnd(0.04);
        }
        Preset::Whoosh => {
            p.wave = Wave::Noise;
            p.base_freq = 0.15 + rng.frnd(0.2);
            p.freq_ramp = 0.02 + rng.frnd(0.06);
            p.env_attack = 0.25 + rng.frnd(0.15);
            p.env_sustain = 0.15 + rng.frnd(0.15);
            p.env_decay = 0.3 + rng.frnd(0.2);
            p.lpf_freq = 0.12 + rng.frnd(0.15);
            p.lpf_ramp = 0.15 + rng.frnd(0.2);
            p.lpf_resonance = 0.3 + rng.frnd(0.4);
            p.hpf_freq = 0.01 + rng.frnd(0.03);
        }
        Preset::UiConfirm | Preset::UiBack => {
            p.wave = if rng.rnd(1) == 1 { Wave::Sine } else { Wave::Square };
            p.duty = 0.2 + rng.frnd(0.3);
            p.base_freq = 0.35 + rng.frnd(0.15);
            p.env_attack = 0.0;
            p.env_sustain = 0.12 + rng.frnd(0.06);
            p.env_decay = 0.12 + rng.frnd(0.1);
            p.env_punch = 0.1 + rng.frnd(0.2);
            p.arp_speed = 0.55 + rng.frnd(0.15);
            // arp_mod > 0 shortens the period (pitch up); < 0 lowers the pitch
            p.arp_mod = if preset == Preset::UiConfirm { 0.35 + rng.frnd(0.25) } else { -(0.2 + rng.frnd(0.15)) };
            p.hpf_freq = 0.05;
        }
    }
    p
}

/// Scale envelope durations (sfxr lengths are ∝ p², so p scales with √factor).
pub fn scale_duration(p: &mut SfxParams, factor: f32) {
    let f = factor.clamp(0.25, 4.0).sqrt();
    p.env_attack = (p.env_attack * f).min(1.0);
    p.env_sustain = (p.env_sustain * f).min(1.0);
    p.env_decay = (p.env_decay * f).min(1.0);
}

/// Render the parameter block to mono f32 at [`SAMPLE_RATE`] (sfxr's
/// synthesis loop, 8× supersampled). `max_seconds` caps runaway settings.
pub fn synthesize(p: &SfxParams, noise_seed: u64, max_seconds: f32) -> Vec<f32> {
    let mut noise_rng = Rng::new(noise_seed ^ 0xA5A5_5A5A);
    let mut s = Synth::new(p, &mut noise_rng);
    let max = (max_seconds.max(0.05) * SAMPLE_RATE as f32) as usize;
    let mut out = Vec::with_capacity(max.min(SAMPLE_RATE as usize * 2));
    while s.playing && out.len() < max {
        out.push(s.sample(p, &mut noise_rng));
    }
    out
}

struct Synth {
    playing: bool,
    phase: i32,
    fperiod: f64,
    fmaxperiod: f64,
    fslide: f64,
    fdslide: f64,
    period: i32,
    square_duty: f32,
    square_slide: f32,
    env_stage: usize,
    env_time: i32,
    env_length: [i32; 3],
    env_vol: f32,
    fphase: f32,
    fdphase: f32,
    iphase: i32,
    phaser_buffer: Box<[f32; 1024]>,
    ipp: i32,
    noise_buffer: [f32; 32],
    fltp: f32,
    fltdp: f32,
    fltw: f32,
    fltw_d: f32,
    fltdmp: f32,
    fltphp: f32,
    flthp: f32,
    flthp_d: f32,
    vib_phase: f32,
    vib_speed: f32,
    vib_amp: f32,
    rep_time: i32,
    rep_limit: i32,
    arp_time: i32,
    arp_limit: i32,
    arp_mod: f64,
}

impl Synth {
    fn new(p: &SfxParams, rng: &mut Rng) -> Self {
        let mut s = Synth {
            playing: true,
            phase: 0,
            fperiod: 0.0,
            fmaxperiod: 0.0,
            fslide: 0.0,
            fdslide: 0.0,
            period: 0,
            square_duty: 0.0,
            square_slide: 0.0,
            env_stage: 0,
            env_time: 0,
            env_length: [0; 3],
            env_vol: 0.0,
            fphase: 0.0,
            fdphase: 0.0,
            iphase: 0,
            phaser_buffer: Box::new([0.0; 1024]),
            ipp: 0,
            noise_buffer: [0.0; 32],
            fltp: 0.0,
            fltdp: 0.0,
            fltw: 0.0,
            fltw_d: 0.0,
            fltdmp: 0.0,
            fltphp: 0.0,
            flthp: 0.0,
            flthp_d: 0.0,
            vib_phase: 0.0,
            vib_speed: 0.0,
            vib_amp: 0.0,
            rep_time: 0,
            rep_limit: 0,
            arp_time: 0,
            arp_limit: 0,
            arp_mod: 1.0,
        };
        s.reset(p, false, rng);
        s
    }

    fn reset(&mut self, p: &SfxParams, restart: bool, rng: &mut Rng) {
        if !restart {
            self.phase = 0;
        }
        self.fperiod = 100.0 / ((p.base_freq as f64).powi(2) + 0.001);
        self.period = self.fperiod as i32;
        self.fmaxperiod = 100.0 / ((p.freq_limit as f64).powi(2) + 0.001);
        self.fslide = 1.0 - (p.freq_ramp as f64).powi(3) * 0.01;
        self.fdslide = -(p.freq_dramp as f64).powi(3) * 0.000001;
        self.square_duty = 0.5 - p.duty * 0.5;
        self.square_slide = -p.duty_ramp * 0.00005;
        self.arp_mod = if p.arp_mod >= 0.0 { 1.0 - (p.arp_mod as f64).powi(2) * 0.9 } else { 1.0 + (p.arp_mod as f64).powi(2) * 10.0 };
        self.arp_time = 0;
        self.arp_limit = ((1.0 - p.arp_speed).powi(2) * 20000.0 + 32.0) as i32;
        if p.arp_speed >= 1.0 || (p.arp_speed <= 0.0 && p.arp_mod == 0.0) {
            self.arp_limit = 0;
        }
        if !restart {
            self.fltp = 0.0;
            self.fltdp = 0.0;
            self.fltw = p.lpf_freq.powi(3) * 0.1;
            self.fltw_d = 1.0 + p.lpf_ramp * 0.0001;
            self.fltdmp = (5.0 / (1.0 + p.lpf_resonance.powi(2) * 20.0) * (0.01 + self.fltw)).min(0.8);
            self.fltphp = 0.0;
            self.flthp = p.hpf_freq.powi(2) * 0.1;
            self.flthp_d = 1.0 + p.hpf_ramp * 0.0003;
            self.vib_phase = 0.0;
            self.vib_speed = p.vib_speed.powi(2) * 0.01;
            self.vib_amp = p.vib_strength * 0.5;
            self.env_vol = 0.0;
            self.env_stage = 0;
            self.env_time = 0;
            self.env_length = [
                (p.env_attack * p.env_attack * 100_000.0) as i32,
                (p.env_sustain * p.env_sustain * 100_000.0) as i32,
                (p.env_decay * p.env_decay * 100_000.0) as i32,
            ];
            self.fphase = p.pha_offset.powi(2) * 1020.0 * p.pha_offset.signum();
            self.fdphase = p.pha_ramp.powi(2) * p.pha_ramp.signum();
            self.iphase = (self.fphase as i32).abs();
            self.ipp = 0;
            self.phaser_buffer.fill(0.0);
            for n in self.noise_buffer.iter_mut() {
                *n = rng.frnd(2.0) - 1.0;
            }
            self.rep_time = 0;
            self.rep_limit = ((1.0 - p.repeat_speed).powi(2) * 20000.0 + 32.0) as i32;
            if p.repeat_speed == 0.0 {
                self.rep_limit = 0;
            }
        }
    }

    fn sample(&mut self, p: &SfxParams, rng: &mut Rng) -> f32 {
        self.rep_time += 1;
        if self.rep_limit != 0 && self.rep_time >= self.rep_limit {
            self.rep_time = 0;
            self.reset(p, true, rng);
        }
        self.arp_time += 1;
        if self.arp_limit != 0 && self.arp_time >= self.arp_limit {
            self.arp_limit = 0;
            self.fperiod *= self.arp_mod;
        }
        self.fslide += self.fdslide;
        self.fperiod *= self.fslide;
        if self.fperiod > self.fmaxperiod {
            self.fperiod = self.fmaxperiod;
            if p.freq_limit > 0.0 {
                self.playing = false;
            }
        }
        let mut rfperiod = self.fperiod as f32;
        if self.vib_amp > 0.0 {
            self.vib_phase += self.vib_speed;
            rfperiod = self.fperiod as f32 * (1.0 + self.vib_phase.sin() * self.vib_amp);
        }
        self.period = (rfperiod as i32).max(8);
        self.square_duty = (self.square_duty + self.square_slide).clamp(0.0, 0.5);

        self.env_time += 1;
        if self.env_time > self.env_length[self.env_stage] {
            self.env_time = 0;
            self.env_stage += 1;
            if self.env_stage == 3 {
                self.playing = false;
                return 0.0;
            }
        }
        let len = |i: usize| self.env_length[i].max(1) as f32;
        self.env_vol = match self.env_stage {
            0 => self.env_time as f32 / len(0),
            1 => 1.0 + (1.0 - self.env_time as f32 / len(1)) * 2.0 * p.env_punch,
            _ => 1.0 - self.env_time as f32 / len(2),
        };

        self.fphase += self.fdphase;
        self.iphase = (self.fphase as i32).abs().min(1023);
        if self.flthp_d != 0.0 {
            self.flthp = (self.flthp * self.flthp_d).clamp(0.00001, 0.1);
        }

        let mut ssample = 0.0f32;
        for _ in 0..8 {
            self.phase += 1;
            if self.phase >= self.period {
                self.phase %= self.period;
                if p.wave == Wave::Noise {
                    for n in self.noise_buffer.iter_mut() {
                        *n = rng.frnd(2.0) - 1.0;
                    }
                }
            }
            let fp = self.phase as f32 / self.period as f32;
            let mut sample = match p.wave {
                Wave::Square => {
                    if fp < self.square_duty {
                        0.5
                    } else {
                        -0.5
                    }
                }
                Wave::Saw => 1.0 - fp * 2.0,
                Wave::Sine => (fp * std::f32::consts::TAU).sin(),
                Wave::Noise => self.noise_buffer[((self.phase * 32 / self.period) as usize).min(31)],
            };
            // low-pass
            let pp = self.fltp;
            self.fltw = (self.fltw * self.fltw_d).clamp(0.0, 0.1);
            if p.lpf_freq != 1.0 {
                self.fltdp += (sample - self.fltp) * self.fltw;
                self.fltdp -= self.fltdp * self.fltdmp;
            } else {
                self.fltp = sample;
                self.fltdp = 0.0;
            }
            self.fltp += self.fltdp;
            // high-pass
            self.fltphp += self.fltp - pp;
            self.fltphp -= self.fltphp * self.flthp;
            sample = self.fltphp;
            // phaser
            self.phaser_buffer[(self.ipp & 1023) as usize] = sample;
            sample += self.phaser_buffer[((self.ipp - self.iphase + 1024) & 1023) as usize];
            self.ipp = (self.ipp + 1) & 1023;
            ssample += sample * self.env_vol;
        }
        (ssample / 8.0 * 2.0 * p.sound_vol).clamp(-1.0, 1.0)
    }
}

/// Peak-normalise in place to `peak_dbfs`; returns the applied gain (linear).
pub fn normalize_peak(samples: &mut [f32], peak_dbfs: f32) -> f32 {
    let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
    if peak <= 1e-6 {
        return 1.0;
    }
    let g = 10f32.powf(peak_dbfs / 20.0) / peak;
    for s in samples.iter_mut() {
        *s = (*s * g).clamp(-1.0, 1.0);
    }
    g
}

/// Remove DC offset (sfxr's square/noise can drift) with a one-pole high-pass at ~20 Hz.
fn dc_block(samples: &mut [f32]) {
    let r = 1.0 - (std::f32::consts::TAU * 20.0 / SAMPLE_RATE as f32);
    let (mut x1, mut y1) = (0.0f32, 0.0f32);
    for s in samples.iter_mut() {
        let y = *s - x1 + r * y1;
        x1 = *s;
        y1 = y;
        *s = y;
    }
}

/// Short fade-out so the tail never clicks.
fn fade_tail(samples: &mut [f32], ms: f32) {
    let n = ((ms / 1000.0) * SAMPLE_RATE as f32) as usize;
    let n = n.min(samples.len());
    let len = samples.len();
    for i in 0..n {
        samples[len - n + i] *= 1.0 - (i as f32 + 1.0) / n as f32;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GeneratedSfx {
    pub path: PathBuf,
    pub preset: Preset,
    pub seed: u64,
    pub variation: u32,
    pub duration_s: f32,
    pub peak_dbfs: f32,
    pub params: SfxParams,
}

/// Options for [`generate_batch`].
#[derive(Debug, Clone)]
pub struct GenerateOptions {
    pub preset: Preset,
    pub variations: u32,
    pub seed: u64,
    pub name: String,
    pub duration_scale: f32,
    /// Explicit parameter overrides merged over the preset (JSON object, camelCase keys).
    pub overrides: Option<serde_json::Value>,
}

/// Stable seed for an unpinned batch. An editor preview has no selected
/// workflow idea, so it can only promise parity when the seed is explicit.
pub fn default_seed(name: &str, idea: Option<&str>) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in name.bytes().chain(idea.unwrap_or("").bytes()) {
        hash = (hash ^ b as u64).wrapping_mul(0x0100_0000_01b3);
    }
    hash & 0xFFFF_FFFF
}

/// Stable per-(preset, seed, variation) seed.
pub fn variation_seed(preset: Preset, seed: u64, variation: u32) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in preset.name().bytes().chain(seed.to_le_bytes()).chain(variation.to_le_bytes()) {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

/// Render one variation to samples (also used by tests).
pub fn render(opts: &GenerateOptions, variation: u32) -> Result<(Vec<f32>, SfxParams, u64)> {
    let vseed = variation_seed(opts.preset, opts.seed, variation);
    let mut rng = Rng::new(vseed);
    let mut params = preset_params(opts.preset, &mut rng);
    if let Some(o) = &opts.overrides {
        let mut v = serde_json::to_value(&params)?;
        if let (Some(base), Some(over)) = (v.as_object_mut(), o.as_object()) {
            for (k, val) in over {
                if base.contains_key(k) {
                    base.insert(k.clone(), val.clone());
                } else {
                    bail!("unknown sfx parameter `{k}`");
                }
            }
        }
        params = serde_json::from_value(v)?;
    }
    if (opts.duration_scale - 1.0).abs() > f32::EPSILON {
        scale_duration(&mut params, opts.duration_scale);
    }
    let mut samples = synthesize(&params, vseed, 6.0);
    dc_block(&mut samples);
    fade_tail(&mut samples, 4.0);
    normalize_peak(&mut samples, -3.0);
    Ok((samples, params, vseed))
}

fn safe_name(s: &str) -> String {
    let n: String = s
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect();
    let n = n.trim_matches('_').to_owned();
    if n.is_empty() {
        "sfx".into()
    } else {
        n.chars().take(60).collect()
    }
}

/// Generate `variations` WAVs (44.1 kHz, 16-bit, mono) named `<name>_<nn>.wav` into `out_dir`.
pub fn generate_batch(opts: &GenerateOptions, out_dir: &Path) -> Result<Vec<GeneratedSfx>> {
    if opts.variations == 0 || opts.variations > 32 {
        bail!("variations must be 1..=32");
    }
    std::fs::create_dir_all(out_dir)?;
    let base = safe_name(&opts.name);
    let mut out = vec![];
    for v in 0..opts.variations {
        let (samples, params, _) = render(opts, v)?;
        if samples.len() < (SAMPLE_RATE as usize / 100) {
            bail!("preset produced an empty sound (variation {v}); try another seed");
        }
        let path = out_dir.join(format!("{base}_{:02}.wav", v + 1));
        let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
        let duration_s = samples.len() as f32 / SAMPLE_RATE as f32;
        write_wav(&PcmBuffer { sample_rate: SAMPLE_RATE, channels: 1, samples }, &path, 16)?;
        out.push(GeneratedSfx {
            path,
            preset: opts.preset,
            seed: opts.seed,
            variation: v + 1,
            duration_s,
            peak_dbfs: 20.0 * peak.max(1e-9).log10(),
            params,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn opts(p: Preset) -> GenerateOptions {
        GenerateOptions { preset: p, variations: 1, seed: 7, name: p.name().into(), duration_scale: 1.0, overrides: None }
    }

    fn zcr(s: &[f32]) -> f32 {
        s.windows(2).filter(|w| (w[0] >= 0.0) != (w[1] >= 0.0)).count() as f32 / s.len().max(1) as f32
    }

    #[test]
    fn local_master_matches_both_disk_encodes_for_every_preset() {
        use crate::audio::{decode, master, preview_generated_wav, AudioKind, MasterOptions};
        let dir = tempfile::tempdir().unwrap();
        for preset in ALL_PRESETS {
            let mut plan = opts(preset);
            plan.variations = 2;
            plan.seed = 426496268;
            let kind = AudioKind::parse(preset.audio_kind()).unwrap();
            let files = generate_batch(&plan, &dir.path().join("raw")).unwrap();
            for (i, file) in files.iter().enumerate() {
                let (samples, _, _) = render(&plan, i as u32).unwrap();
                let pcm = PcmBuffer { sample_rate: SAMPLE_RATE, channels: 1, samples };
                let (preview, gain) = preview_generated_wav(pcm, kind).unwrap();
                let opts = MasterOptions::generated_wav(kind, dir.path().join("master"));
                let report = master(&file.path, &opts).unwrap();
                assert_eq!(gain, report.gain_db, "{preset:?} #{i}");
                let actual = decode(&report.output).unwrap();
                assert_eq!((actual.sample_rate, actual.channels), (SAMPLE_RATE, 1));
                assert_eq!(actual.samples.len(), preview.samples.len(), "{preset:?} #{i}");
                assert!(actual.samples == preview.samples, "{preset:?} #{i}");
            }
        }
    }

    #[test]
    fn mastering_preview_rejects_incompatible_buffers_and_long_form_audio() {
        use crate::audio::{preview_generated_wav, AudioKind};
        let pcm = PcmBuffer { sample_rate: SAMPLE_RATE, channels: 1, samples: vec![0.; 441] };
        assert!(preview_generated_wav(pcm.clone(), AudioKind::Music).is_err());
        for samples in [vec![f32::NAN; 441], vec![0.; 440], vec![0.; 6 * SAMPLE_RATE as usize + 1]] {
            assert!(preview_generated_wav(PcmBuffer { samples, ..pcm.clone() }, AudioKind::Sfx).is_err());
        }
    }

    #[test]
    fn every_preset_renders_bounded_non_silent_audio() {
        for p in ALL_PRESETS {
            for v in 0..4 {
                let (s, _, _) = render(&opts(p), v).unwrap();
                let secs = s.len() as f32 / SAMPLE_RATE as f32;
                assert!((0.02..=6.0).contains(&secs), "{p:?} v{v}: {secs}s");
                let peak = s.iter().fold(0.0f32, |m, x| m.max(x.abs()));
                assert!(peak > 0.5 && peak <= 0.7080, "{p:?} v{v}: peak {peak}");
                let rms = (s.iter().map(|x| x * x).sum::<f32>() / s.len() as f32).sqrt();
                assert!(rms > 0.01, "{p:?} v{v}: rms {rms}");
                assert!(s.iter().all(|x| x.is_finite() && x.abs() <= 1.0));
            }
        }
    }

    #[test]
    fn deterministic_by_seed_and_varies_by_variation() {
        let a = render(&opts(Preset::Laser), 0).unwrap().0;
        let b = render(&opts(Preset::Laser), 0).unwrap().0;
        assert_eq!(a, b);
        let c = render(&opts(Preset::Laser), 1).unwrap().0;
        assert_ne!(a, c);
        let mut o = opts(Preset::Laser);
        o.seed = 8;
        assert_ne!(render(&o, 0).unwrap().0, a);
    }

    #[test]
    fn presets_are_distinct() {
        let sigs: Vec<(Preset, Vec<f32>)> = ALL_PRESETS.iter().map(|&p| (p, render(&opts(p), 0).unwrap().0)).collect();
        for i in 0..sigs.len() {
            for j in i + 1..sigs.len() {
                assert_ne!(sigs[i].1, sigs[j].1, "{:?} == {:?}", sigs[i].0, sigs[j].0);
            }
        }
        // character checks: noise presets are bright/noisy, ui sounds are short
        let get = |p: Preset| &sigs.iter().find(|(q, _)| *q == p).unwrap().1;
        for p in [Preset::Explosion, Preset::Footstep, Preset::Whoosh] {
            assert_eq!(render(&opts(p), 0).unwrap().1.wave, Wave::Noise, "{p:?}");
        }
        assert!(zcr(get(Preset::Laser)) > 0.0);
        assert!(get(Preset::Click).len() < get(Preset::Explosion).len());
        assert!(get(Preset::Whoosh).len() as f32 / SAMPLE_RATE as f32 > 0.3);
    }

    #[test]
    fn duration_scale_and_overrides() {
        let base = render(&opts(Preset::Powerup), 0).unwrap().0.len();
        let mut o = opts(Preset::Powerup);
        o.duration_scale = 2.0;
        let long = render(&o, 0).unwrap().0.len();
        assert!(long > base, "{long} > {base}");
        o.overrides = Some(serde_json::json!({"wave": "sine"}));
        assert_eq!(render(&o, 0).unwrap().1.wave, Wave::Sine);
        o.overrides = Some(serde_json::json!({"nope": 1}));
        assert!(render(&o, 0).is_err());
    }

    #[test]
    fn writes_wavs() {
        let dir = tempfile::tempdir().unwrap();
        let mut o = opts(Preset::Coin);
        o.variations = 3;
        o.name = "Coin Pickup!".into();
        let files = generate_batch(&o, dir.path()).unwrap();
        assert_eq!(files.len(), 3);
        assert!(files[0].path.ends_with("Coin_Pickup_01.wav"));
        let r = hound::WavReader::open(&files[2].path).unwrap();
        assert_eq!(r.spec().sample_rate, 44_100);
        assert_eq!(r.spec().bits_per_sample, 16);
        assert_eq!(r.spec().channels, 1);
        assert_eq!(Preset::parse("UI-Confirm"), Some(Preset::UiConfirm));
        assert_eq!(Preset::Click.audio_kind(), "ui");
    }
}
