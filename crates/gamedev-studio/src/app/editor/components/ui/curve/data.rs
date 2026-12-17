//! The Editor supplies every plotted value. Absence or a partial response
//! keeps the existing property summary and its Unity handoff.
use serde_json::Value;
use std::fmt::Write;

const SAMPLE_COUNT: usize = 33;
const MAX_KEYS: usize = 32;

#[derive(Clone, Copy)]
enum Slope {
    Step,
    Number(f32),
}

fn number(v: &Value) -> Option<f32> {
    let n = v.as_f64()? as f32;
    n.is_finite().then_some(n)
}

fn slope(v: &Value) -> Option<Slope> {
    if v == "step" {
        Some(Slope::Step)
    } else {
        number(v).map(Slope::Number)
    }
}

fn weight(v: Option<&Value>) -> Option<Option<f32>> {
    let Some(v) = v else { return Some(None) };
    let w = number(v)?;
    (0.0..=1.0).contains(&w).then_some(Some(w))
}

pub(crate) struct Key {
    pub point: [f32; 2],
    incoming: Slope,
    outgoing: Slope,
    in_weight: Option<f32>,
    out_weight: Option<f32>,
}

pub(crate) struct Graph {
    pub keys: Vec<Key>,
    pub samples: Vec<[f32; 2]>,
    pub pre: String,
    pub post: String,
    bounds: [[f32; 2]; 2],
}

pub(crate) enum Preview {
    Empty,
    Large(u32),
    Graph(Graph),
}

fn wrap(v: &Value) -> Option<String> {
    let name = v.as_str()?;
    matches!(
        name,
        "Default" | "Once" | "Loop" | "PingPong" | "Clamp" | "ClampForever"
    )
    .then(|| name.to_owned())
}

pub(crate) fn read(p: &Value) -> Option<Preview> {
    let data = &p["curvePreview"];
    if p["kind"] != "summary"
        || p["value"] != "AnimationCurve"
        || p["editable"] != false
        || p["unityDrawer"] == true
        || !p["numberEdit"].is_null()
        || !p["coordinateEdit"].is_null()
        || !p["layerMaskEdit"].is_null()
        || !p["displayValues"].is_null()
        || data["version"].as_u64() != Some(1)
    {
        return None;
    }
    let count = u32::try_from(data["count"].as_u64()?).ok()?;
    if count == 0 || count > MAX_KEYS as u32 {
        if data.as_object()?.len() != 2 || count > i32::MAX as u32 {
            return None;
        }
        return Some(if count == 0 {
            Preview::Empty
        } else {
            Preview::Large(count)
        });
    }
    let raw = data["keys"].as_array()?;
    let points = data["samples"].as_array()?;
    if raw.len() != count as usize || points.len() != if count == 1 { 1 } else { SAMPLE_COUNT } {
        return None;
    }
    let mut keys = Vec::with_capacity(raw.len());
    let mut previous = None;
    for source in raw {
        let t = number(&source["t"])?;
        if previous.is_some_and(|prior| prior >= t) {
            return None;
        }
        let key = Key {
            point: [t, number(&source["value"])?],
            incoming: slope(&source["in"])?,
            outgoing: slope(&source["out"])?,
            in_weight: weight(source.get("inWeight"))?,
            out_weight: weight(source.get("outWeight"))?,
        };
        keys.push(key);
        previous = Some(t);
    }
    let left = keys.first()?.point[0];
    let right = keys.last()?.point[0];
    let mut samples = Vec::with_capacity(points.len());
    previous = None;
    for (i, pair) in points.iter().enumerate() {
        if pair.as_array()?.len() != 2 {
            return None;
        }
        let t = number(&pair[0])?;
        let expected = if i == 0 {
            left
        } else if i + 1 == points.len() {
            right
        } else {
            (f64::from(left)
                + (f64::from(right) - f64::from(left)) * i as f64 / (SAMPLE_COUNT - 1) as f64)
                as f32
        };
        if t != expected || previous.is_some_and(|prior| prior >= t) {
            return None;
        }
        samples.push([t, number(&pair[1])?]);
        previous = Some(t);
    }
    let (mut low, mut high) = (f32::INFINITY, f32::NEG_INFINITY);
    for value in keys
        .iter()
        .map(|k| k.point[1])
        .chain(samples.iter().map(|s| s[1]))
    {
        low = low.min(value);
        high = high.max(value);
    }
    Some(Preview::Graph(Graph {
        keys,
        samples,
        pre: wrap(&data["pre"])?,
        post: wrap(&data["post"])?,
        bounds: [[left, right], [low, high]],
    }))
}

impl Graph {
    pub fn project(&self, point: [f32; 2]) -> [f32; 2] {
        let axis = |i: usize| {
            let [min, max] = self.bounds[i].map(f64::from);
            if max == min {
                0.5
            } else {
                ((f64::from(point[i]) - min) / (max - min)).clamp(0., 1.) as f32
            }
        };
        [axis(0), 1. - axis(1)]
    }
    pub fn crossed_step(&self, a: f32, b: f32) -> bool {
        self.keys.windows(2).any(|k| {
            a < k[1].point[0]
                && k[1].point[0] <= b
                && (matches!(k[0].outgoing, Slope::Step) || matches!(k[1].incoming, Slope::Step))
        })
    }
    pub fn sample_tip(&self, index: usize) -> String {
        let [t, value] = self.samples[index];
        let [lo, hi] = self.bounds[1];
        format!("Unity sample · t {t} · value {value}\nDisplayed range {lo} to {hi}\nBefore {} · After {}\nCopy for exact keys and tangents.",self.pre,self.post)
    }
    pub fn title(&self) -> String {
        let [a, b] = self.bounds[0];
        if self.keys.len() == 1 {
            return format!("1 key · t {a} · {}", self.keys[0].point[1]);
        }
        let weighted = self
            .keys
            .iter()
            .any(|k| k.in_weight.is_some() || k.out_weight.is_some());
        let step = self.crossed_step(a, b);
        let hint = match (weighted, step) {
            (true, true) => " · Weighted / step",
            (true, false) => " · Weighted",
            (false, true) => " · Step",
            _ => "",
        };
        format!("{} keys · t {a} to {b}{hint}", self.keys.len())
    }
}

impl Preview {
    pub fn copy_text(&self) -> String {
        let g = match self {
            Self::Empty => return "Empty curve · 0 keys".into(),
            Self::Large(count) => return format!("{count} keys · Inspect the full curve in Unity"),
            Self::Graph(g) => g,
        };
        let mut text = format!(
            "Animation curve · {}\nBefore {} · After {}",
            g.title(),
            g.pre,
            g.post
        );
        for key in &g.keys {
            let [t, v] = key.point;
            let _ = write!(text, "\nt {t} · value {v}");
            for (label, slope, weight) in [
                ("in", key.incoming, key.in_weight),
                ("out", key.outgoing, key.out_weight),
            ] {
                let _ = write!(text, " · {label} ");
                match slope {
                    Slope::Number(s) => {
                        let _ = write!(text, "{s}");
                    }
                    Slope::Step => text.push_str("step"),
                };
                if let Some(weight) = weight {
                    let _ = write!(text, " (weight {weight})");
                }
            }
        }
        text
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn row() -> Value {
        let samples: Vec<_> = (0..=32)
            .map(|i| {
                let time = -1.0 + i as f64 / 8.0;
                let value = match i {
                    0..10 => 2.,
                    10 => -1.,
                    32 => 8.,
                    _ => 9.5,
                };
                json!([time, value])
            })
            .collect();
        json!({"kind":"summary","value":"AnimationCurve","editable":false,
               "curvePreview":{"version":1,"count":3,"pre":"Loop","post":"PingPong","keys":[
                   {"t":-1.0,"value":2.0,"in":0,"out":"step"},
                   {"t":0.25,"value":-1.0,"in":"step","out":6.0,"outWeight":0.25},
                   {"t":3.0,"value":8.0,"in":-2.0,"out":0,"inWeight":0.75}],
               "samples":samples}})
    }

    #[test]
    fn preserves_native_values_weights_times_and_discontinuities() {
        let preview = read(&row()).unwrap();
        let Preview::Graph(graph) = &preview else {
            panic!()
        };
        assert_eq!(graph.keys[1].point, [0.25, -1.]);
        assert_eq!(graph.project(graph.keys[1].point), [0.3125, 1.]);
        assert_eq!(graph.project(graph.samples[16]), [0.5, 0.]);
        assert!(graph.sample_tip(16).contains("t 1 · value 9.5"));
        assert!(graph.crossed_step(0.125, 0.25));
        assert!(!graph.crossed_step(0.25, 0.375));
        assert!(!graph.crossed_step(-1., 0.125));
        assert!(graph.title().contains("Weighted / step"));
        let text = preview.copy_text();
        for part in [
            "Before Loop · After PingPong",
            "t 0.25 · value -1 · in step",
            "out 6 (weight 0.25)",
            "in -2 (weight 0.75)",
        ] {
            assert!(text.contains(part), "{part}");
        }
    }

    #[test]
    fn singleton_and_flat_curves_have_finite_centered_projections() {
        let mut p = row();
        let c = &mut p["curvePreview"];
        c["count"] = json!(1);
        c["samples"] = json!([[-2., 4.]]);
        c["keys"] = json!([{"t":-2.,"value":4.,"in":0,"out":0}]);
        let Some(Preview::Graph(g)) = read(&p) else {
            panic!()
        };
        assert_eq!(g.project(g.samples[0]), [0.5, 0.5]);
        assert_eq!(g.title(), "1 key · t -2 · 4");
        let mut p = row();
        for key in p["curvePreview"]["keys"].as_array_mut().unwrap() {
            key["value"] = json!(3.5);
        }
        for sample in p["curvePreview"]["samples"].as_array_mut().unwrap() {
            sample[1] = json!(3.5);
        }
        let Some(Preview::Graph(g)) = read(&p) else {
            panic!()
        };
        assert_eq!(g.project(g.samples[0]), [0., 0.5]);
        assert_eq!(g.project(g.samples[32]), [1., 0.5]);
    }

    #[test]
    fn empty_and_large_counts_do_not_masquerade_as_complete_data() {
        let mut p = row();
        p["curvePreview"] = json!({"version":1,"count":0});
        assert!(matches!(read(&p), Some(Preview::Empty)));
        p["curvePreview"]["count"] = json!(33);
        assert!(matches!(read(&p), Some(Preview::Large(33))));
        assert!(read(&p).unwrap().copy_text().contains("33 keys"));
        for bad in [json!(1), json!(32), json!(-1), json!(u32::MAX)] {
            p["curvePreview"]["count"] = bad;
            assert!(read(&p).is_none());
        }
        p["curvePreview"] = json!({"version":1,"count":500,"keys":[]});
        assert!(read(&p).is_none());
    }

    #[test]
    fn legacy_mixed_or_editable_data_stays_on_the_ordinary_summary_path() {
        for (field, value) in [
            ("curvePreview", Value::Null),
            ("editable", json!(true)),
            ("editable", Value::Null),
            ("unityDrawer", json!(true)),
            ("kind", json!("float")),
            ("value", json!("Gradient")),
            ("numberEdit", json!("Double")),
            ("layerMaskEdit", json!(1)),
            ("coordinateEdit", json!("Rect")),
            ("displayValues", json!([])),
        ] {
            let mut p = row();
            p[field] = value;
            assert!(read(&p).is_none(), "{field}");
        }
    }

    #[test]
    fn invalid_or_incomplete_wire_values_never_draw_a_substitute_curve() {
        for (path, value) in [
            ("/version", json!(2)),
            ("/count", json!(2)),
            ("/pre", json!("bogus")),
            ("/post", Value::Null),
            ("/keys/1/t", json!(-1)),
            ("/keys/1/value", json!(1e300)),
            ("/keys/1/outWeight", json!(-0.1)),
            ("/keys/2/inWeight", json!(1.1)),
            ("/keys/0/in", json!("Infinity")),
            ("/keys/2/out", json!(1e300)),
            ("/samples/0/0", json!(-2)),
            ("/samples/15/0", json!(0.874)),
            ("/samples/32/0", json!(3.01)),
            ("/samples/12/1", json!("NaN")),
            ("/samples/28", json!([2.5, 3, 4])),
            ("/samples", json!([])),
            ("/keys", json!([])),
        ] {
            let mut p = row();
            *p["curvePreview"].pointer_mut(path).unwrap() = value;
            assert!(read(&p).is_none(), "{path}");
        }
    }
}
