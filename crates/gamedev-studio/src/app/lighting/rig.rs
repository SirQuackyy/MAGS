//! A fixed, analytic material rig. This compares preset inputs locally and
//! makes no claim about a project's meshes, skybox, volumes or baked lighting.
use super::*;
use image::{Rgba, RgbaImage};
use studio_core::lighting::{FogMode, Shadows};

pub(super) const WIDTH: u32 = 576;
pub(super) const HEIGHT: u32 = 216;
type Vec3 = [f32; 3];
const EYE: Vec3 = [0., 1.78, -6.];
const BALLS: [Vec3; 3] = [[-1.97, 0.82, 0.], [0., 0.82, -0.5], [1.97, 0.82, 0.]];
const R: f32 = 0.82;
fn dot(a: Vec3, b: Vec3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn offset(p: Vec3, d: Vec3, t: f32) -> Vec3 {
    [p[0] + d[0] * t, p[1] + d[1] * t, p[2] + d[2] * t]
}
fn unit(v: Vec3) -> Vec3 {
    let scale = dot(v, v).max(1e-9).sqrt().recip();
    v.map(|x| x * scale)
}
fn linear(color: &str) -> Vec3 {
    lighting::parse_hex(color).unwrap_or([0.; 3]).map(|c| {
        if c <= 0.04045 {
            c / 12.92
        } else {
            ((c + 0.055) / 1.055).powf(2.4)
        }
    })
}
fn display(c: f32) -> u8 {
    // Apply the same highlight roll-off to both exposures.
    let v = c.max(0.) / (1. + c.max(0.));
    let s = if v < 0.0031308 {
        12.92 * v
    } else {
        1.055 * v.powf(1. / 2.4) - 0.055
    };
    (s * 255. + 0.5) as u8
}

struct Rig<'a> {
    preset: &'a LightingPreset,
    sun: Vec3,
    light: Vec3,
    sky: Vec3,
    mid: Vec3,
    ground: Vec3,
    fog: Vec3,
    multiplier: f32,
}

impl Rig<'_> {
    fn ambient(&self, y: f32) -> Vec3 {
        let target = if y >= 0. { self.sky } else { self.ground };
        std::array::from_fn(|i| self.mid[i] + (target[i] - self.mid[i]) * y.abs().min(1.))
    }

    fn visibility(&self, pos: Vec3, skip: usize) -> f32 {
        let spec = &self.preset.sun;
        if spec.shadows == Shadows::None {
            return 1.;
        }
        let mut visibility = 1f32;
        for (i, c) in BALLS.iter().enumerate() {
            if i == skip {
                continue;
            }
            let v = offset(*c, pos, -1.);
            let along = dot(v, self.sun);
            if along <= 0. {
                continue;
            }
            let edge = (dot(v, v) - along * along).max(0.).sqrt() - R;
            let penumbra = if spec.shadows == Shadows::Soft {
                0.02 + 0.04 * along
            } else {
                0.006
            };
            let blocked = (0.5 - edge / (2. * penumbra)).clamp(0., 1.);
            visibility = visibility.min(1. - blocked * spec.shadow_strength);
        }
        visibility
    }

    fn ray(&self, ray: Vec3) -> Vec3 {
        let mut nearest = if ray[1] < -0.0001 {
            -EYE[1] / ray[1]
        } else {
            f32::INFINITY
        };
        let mut index = BALLS.len();
        for (i, c) in BALLS.iter().enumerate() {
            let v = offset(*c, EYE, -1.);
            let along = dot(v, ray);
            let discriminant = along * along - dot(v, v) + R * R;
            if discriminant >= 0. {
                let t = along - discriminant.sqrt();
                if t > 0. && t < nearest {
                    nearest = t;
                    index = i;
                }
            }
        }
        if !nearest.is_finite() {
            return self.ambient((ray[1] * 5.).min(1.));
        }
        let pos = offset(EYE, ray, nearest);
        let rough_floor = index == BALLS.len();
        let normal = if rough_floor {
            [0., 1., 0.]
        } else {
            unit(offset(pos, BALLS[index], -1.))
        };
        let mut contact = 1.;
        let (albedo, gloss, strength) = match index {
            0 => ([0.64, 0.29, 0.13], 84., 0.38),
            1 => ([0.68, 0.68, 0.68], 18., 0.035),
            2 => ([0.048, 0.088, 0.141], 175., 1.8),
            _ => {
                for c in BALLS {
                    let d = (c[0] - pos[0]).powi(2) + (c[2] - pos[2]).powi(2);
                    contact *= 1. - 0.9 / (1. + 4. * d);
                }
                let tile = (pos[0].floor() + pos[2].floor()).rem_euclid(2.);
                let grey = 0.24 + 0.045 * tile * (1. - nearest / 24.).max(0.);
                ([grey; 3], 32., 0.)
            }
        };
        let ambient = self.ambient(normal[1]);
        let diffuse = dot(normal, self.sun).max(0.) * self.visibility(pos, index);
        let shine = if rough_floor {
            0.
        } else {
            let half = unit(offset(self.sun, ray, -1.));
            let highlight = dot(normal, half).max(0.).powf(gloss);
            let rim = (1. + dot(normal, ray)).max(0.).powi(4);
            strength * (highlight + rim * 0.12)
        };
        let f = &self.preset.fog;
        let through = if f.enabled {
            match f.mode {
                FogMode::Linear => ((f.end - nearest) / (f.end - f.start).max(0.001)).clamp(0., 1.),
                FogMode::Exp => (-f.density * nearest).exp(),
                FogMode::Exp2 => (-(f.density * nearest).powi(2)).exp(),
            }
        } else {
            1.
        };
        std::array::from_fn(|i| {
            let base = ambient[i] * albedo[i] * contact;
            let lit = (albedo[i] + shine) * self.light[i] * diffuse;
            self.fog[i] * (1. - through) + (base + lit) * through
        })
    }
}

pub(super) fn exposure(preset: &LightingPreset) -> f32 {
    if preset.post.enabled {
        preset.post.exposure
    } else {
        0.
    }
}

pub(super) fn render(preset: &LightingPreset, ev: f32) -> RgbaImage {
    let s = &preset.sun;
    let (p, c) = s.pitch.to_radians().sin_cos();
    let (y, z) = s.yaw.to_radians().sin_cos();
    let a = &preset.ambient;
    let (sky, mid, ground) = match a.mode {
        AmbientMode::Color => {
            let flat = linear(&a.color);
            (flat, flat, flat)
        }
        AmbientMode::Gradient => (linear(&a.sky), linear(&a.equator), linear(&a.ground)),
        // No access to the project's skybox in this reference rig.
        AmbientMode::Skybox => (
            [0.62 * a.intensity; 3],
            [0.34 * a.intensity; 3],
            [0.13 * a.intensity; 3],
        ),
    };
    let rig = Rig {
        preset,
        sun: [-y * c, p, -z * c],
        light: linear(&s.color).map(|v| {
            if s.enabled && p > 0. {
                v * s.intensity
            } else {
                0.
            }
        }),
        sky,
        mid,
        ground,
        fog: linear(&preset.fog.color),
        multiplier: 2f32.powf(ev),
    };
    RgbaImage::from_fn(WIDTH, HEIGHT, |x, y| {
        let ray = unit([
            (x as f32 + 0.5 - WIDTH as f32 / 2.) / 337.,
            (HEIGHT as f32 / 2. - y as f32 - 0.5) / 337. - 0.16,
            1.,
        ]);
        let [r, g, b] = rig.ray(ray).map(|v| display(v * rig.multiplier));
        Rgba([r, g, b, 255])
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn comparison_locks_camera_and_can_isolate_light_from_exposure() {
        let mut p = lighting::builtin_presets().remove(0);
        let source = render(&p, 0.);
        p.post.enabled = true;
        p.post.exposure = 2.;
        assert_eq!(source.as_raw(), render(&p, 0.).as_raw());
        assert_ne!(source.as_raw(), render(&p, exposure(&p)).as_raw());
        p.sun.enabled = false;
        assert_ne!(source.as_raw(), render(&p, 0.).as_raw());
        p.fog.enabled = true;
        p.fog.density = 0.08;
        assert!(render(&p, 0.).pixels().all(|p| p[3] == 255));
    }
}
