//! Programmatic glTF / FBX fixtures (no binary files checked in).
#![allow(dead_code)]

use std::path::{Path, PathBuf};

use base64::Engine;
use serde_json::{json, Value};

/// Accumulates a single binary buffer plus views/accessors.
#[derive(Default)]
pub struct Builder {
    pub bin: Vec<u8>,
    pub views: Vec<Value>,
    pub accessors: Vec<Value>,
}

impl Builder {
    fn align(&mut self) {
        while !self.bin.len().is_multiple_of(4) {
            self.bin.push(0);
        }
    }

    fn view(&mut self, bytes: &[u8], target: Option<u32>) -> usize {
        self.align();
        let off = self.bin.len();
        self.bin.extend_from_slice(bytes);
        let mut v = json!({"buffer": 0, "byteOffset": off, "byteLength": bytes.len()});
        if let Some(t) = target {
            v["target"] = json!(t);
        }
        self.views.push(v);
        self.views.len() - 1
    }

    pub fn vec3(&mut self, data: &[[f32; 3]]) -> usize {
        let bytes: Vec<u8> = data.iter().flatten().flat_map(|f| f.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(34962));
        let mut min = [f32::INFINITY; 3];
        let mut max = [f32::NEG_INFINITY; 3];
        for p in data {
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        self.accessors.push(json!({"bufferView": view, "componentType": 5126, "count": data.len(), "type": "VEC3", "min": min, "max": max}));
        self.accessors.len() - 1
    }

    pub fn vec2(&mut self, data: &[[f32; 2]]) -> usize {
        let bytes: Vec<u8> = data.iter().flatten().flat_map(|f| f.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(34962));
        self.accessors.push(json!({"bufferView": view, "componentType": 5126, "count": data.len(), "type": "VEC2"}));
        self.accessors.len() - 1
    }

    pub fn vec4(&mut self, data: &[[f32; 4]]) -> usize {
        let bytes: Vec<u8> = data.iter().flatten().flat_map(|f| f.to_le_bytes()).collect();
        let view = self.view(&bytes, None);
        self.accessors.push(json!({"bufferView": view, "componentType": 5126, "count": data.len(), "type": "VEC4"}));
        self.accessors.len() - 1
    }

    pub fn joints(&mut self, data: &[[u16; 4]]) -> usize {
        let bytes: Vec<u8> = data.iter().flatten().flat_map(|f| f.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(34962));
        self.accessors.push(json!({"bufferView": view, "componentType": 5123, "count": data.len(), "type": "VEC4"}));
        self.accessors.len() - 1
    }

    pub fn scalars(&mut self, data: &[f32]) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_le_bytes()).collect();
        let view = self.view(&bytes, None);
        let min = data.iter().cloned().fold(f32::INFINITY, f32::min);
        let max = data.iter().cloned().fold(f32::NEG_INFINITY, f32::max);
        self.accessors.push(json!({"bufferView": view, "componentType": 5126, "count": data.len(), "type": "SCALAR", "min": [min], "max": [max]}));
        self.accessors.len() - 1
    }

    pub fn mat4(&mut self, data: &[[f32; 16]]) -> usize {
        let bytes: Vec<u8> = data.iter().flatten().flat_map(|f| f.to_le_bytes()).collect();
        let view = self.view(&bytes, None);
        self.accessors.push(json!({"bufferView": view, "componentType": 5126, "count": data.len(), "type": "MAT4"}));
        self.accessors.len() - 1
    }

    pub fn indices(&mut self, data: &[u32]) -> usize {
        let bytes: Vec<u8> = data.iter().flat_map(|f| f.to_le_bytes()).collect();
        let view = self.view(&bytes, Some(34963));
        self.accessors.push(json!({"bufferView": view, "componentType": 5125, "count": data.len(), "type": "SCALAR"}));
        self.accessors.len() - 1
    }

    /// Finish into a glTF JSON document with an embedded data-URI buffer.
    pub fn finish(mut self, mut doc: Value) -> Value {
        self.align();
        let b64 = base64::engine::general_purpose::STANDARD.encode(&self.bin);
        doc["asset"] = json!({"version": "2.0", "generator": "studio-mesh tests"});
        doc["buffers"] = json!([{"byteLength": self.bin.len(), "uri": format!("data:application/octet-stream;base64,{b64}")}]);
        doc["bufferViews"] = Value::Array(self.views);
        doc["accessors"] = Value::Array(self.accessors);
        doc
    }
}

pub fn write(dir: &Path, name: &str, doc: &Value) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, serde_json::to_vec_pretty(doc).unwrap()).unwrap();
    p
}

/// Axis-aligned box mesh (8 shared vertices, 12 triangles).
pub fn box_mesh(min: [f32; 3], max: [f32; 3]) -> (Vec<[f32; 3]>, Vec<u32>) {
    let [x0, y0, z0] = min;
    let [x1, y1, z1] = max;
    let p = vec![
        [x0, y0, z0], [x1, y0, z0], [x1, y0, z1], [x0, y0, z1],
        [x0, y1, z0], [x1, y1, z0], [x1, y1, z1], [x0, y1, z1],
    ];
    let i = vec![
        0, 1, 2, 0, 2, 3, // bottom
        4, 6, 5, 4, 7, 6, // top
        0, 4, 5, 0, 5, 1, // back (-z)
        3, 2, 6, 3, 6, 7, // front (+z)
        0, 3, 7, 0, 7, 4, // left
        1, 5, 6, 1, 6, 2, // right
    ];
    (p, i)
}

/// Static box glTF. `uvs=false` omits TEXCOORD_0. `scale` is applied to the node.
pub fn cube_gltf(dir: &Path, name: &str, min: [f32; 3], max: [f32; 3], uvs: bool, scale: f32) -> PathBuf {
    let (p, i) = box_mesh(min, max);
    let mut b = Builder::default();
    let pos = b.vec3(&p);
    let idx = b.indices(&i);
    let mut attrs = json!({"POSITION": pos});
    if uvs {
        let uv: Vec<[f32; 2]> = p.iter().map(|v| [(v[0] - min[0]) / (max[0] - min[0]), (v[2] - min[2]) / (max[2] - min[2])]).collect();
        attrs["TEXCOORD_0"] = json!(b.vec2(&uv));
    }
    let doc = b.finish(json!({
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "Crate", "mesh": 0, "scale": [scale, scale, scale]}],
        "materials": [{"name": "M_Body"}],
        "meshes": [{"name": "CrateMesh", "primitives": [{"attributes": attrs, "indices": idx, "material": 0}]}],
    }));
    write(dir, name, &doc)
}

/// Flat grid with `n*n*2` triangles, 0..1 m, pivot at bottom-center.
pub fn grid_gltf(dir: &Path, name: &str, n: u32) -> PathBuf {
    let mut p = Vec::new();
    let mut uv = Vec::new();
    for z in 0..=n {
        for x in 0..=n {
            let (fx, fz) = (x as f32 / n as f32, z as f32 / n as f32);
            p.push([fx - 0.5, 0.0, fz - 0.5]);
            uv.push([fx, fz]);
        }
    }
    let mut i = Vec::new();
    for z in 0..n {
        for x in 0..n {
            let a = z * (n + 1) + x;
            let (b, c, d) = (a + 1, a + n + 1, a + n + 2);
            i.extend_from_slice(&[a, c, b, b, c, d]);
        }
    }
    let mut b = Builder::default();
    let pos = b.vec3(&p);
    let tex = b.vec2(&uv);
    let idx = b.indices(&i);
    let doc = b.finish(json!({
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "Grid", "mesh": 0}],
        "materials": [{"name": "M_Floor"}],
        "meshes": [{"name": "Grid", "primitives": [{"attributes": {"POSITION": pos, "TEXCOORD_0": tex}, "indices": idx, "material": 0}]}],
    }));
    write(dir, name, &doc)
}

fn quat_z(deg: f32) -> [f32; 4] {
    let h = deg.to_radians() * 0.5;
    [0.0, 0.0, h.sin(), h.cos()]
}

/// Two-joint skinned bar (0..2 m tall). Joint `Root` at the origin, `Tip` at y=1.
///
/// Clips:
/// * `Bend`  — Tip rotates 0° → 90° → 0° about Z over 1 s (seamless loop)
/// * `Swing` — Tip rotates 0° → 90° about Z over 1 s (not seamless)
/// * `Walk`  — Root translates (0,0,0) → (0,0,2) over 1 s (root motion), keys at 30 fps
pub fn skinned_bar_gltf(dir: &Path, name: &str) -> PathBuf {
    let hw = 0.1f32;
    let mut p = Vec::new();
    let mut j = Vec::new();
    let mut w = Vec::new();
    for (ring, y) in [0.0f32, 1.0, 2.0].iter().enumerate() {
        for (dx, dz) in [(-hw, -hw), (hw, -hw), (hw, hw), (-hw, hw)] {
            p.push([dx, *y, dz]);
            j.push([0u16, 1, 0, 0]);
            w.push(match ring {
                0 => [1.0, 0.0, 0.0, 0.0],
                1 => [0.5, 0.5, 0.0, 0.0],
                _ => [0.0, 1.0, 0.0, 0.0],
            });
        }
    }
    let mut idx = Vec::new();
    for seg in 0..2u32 {
        let (r0, r1) = (seg * 4, seg * 4 + 4);
        for k in 0..4u32 {
            let (a, b) = (r0 + k, r0 + (k + 1) % 4);
            let (c, d) = (r1 + k, r1 + (k + 1) % 4);
            idx.extend_from_slice(&[a, b, d, a, d, c]);
        }
    }
    idx.extend_from_slice(&[0, 2, 1, 0, 3, 2, 8, 9, 10, 8, 10, 11]);
    let uv: Vec<[f32; 2]> = p.iter().map(|v| [v[0] + 0.5, v[1] / 2.0]).collect();

    let mut b = Builder::default();
    let pos = b.vec3(&p);
    let tex = b.vec2(&uv);
    let jn = b.joints(&j);
    let wt = b.vec4(&w);
    let ix = b.indices(&idx);
    let ident = [1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0];
    let mut tip_ibm = ident;
    tip_ibm[13] = -1.0; // translate(0,-1,0), column-major
    let ibm = b.mat4(&[ident, tip_ibm]);

    let t3 = b.scalars(&[0.0, 0.5, 1.0]);
    let bend = b.vec4(&[quat_z(0.0), quat_z(90.0), quat_z(0.0)]);
    let t2 = b.scalars(&[0.0, 1.0]);
    let swing = b.vec4(&[quat_z(0.0), quat_z(90.0)]);
    let walk_t: Vec<f32> = (0..=30).map(|f| f as f32 / 30.0).collect();
    let walk_v: Vec<[f32; 3]> = walk_t.iter().map(|t| [0.0, 0.0, 2.0 * t]).collect();
    let wt_acc = b.scalars(&walk_t);
    let wv_acc = b.vec3(&walk_v);

    let doc = b.finish(json!({
        "scene": 0,
        "scenes": [{"nodes": [0, 2]}],
        "nodes": [
            {"name": "Root", "children": [1]},
            {"name": "Tip", "translation": [0.0, 1.0, 0.0]},
            {"name": "Bar", "mesh": 0, "skin": 0},
        ],
        "skins": [{"joints": [0, 1], "inverseBindMatrices": ibm, "skeleton": 0}],
        "materials": [{"name": "M_Bar"}],
        "meshes": [{"name": "Bar", "primitives": [{"attributes": {"POSITION": pos, "TEXCOORD_0": tex, "JOINTS_0": jn, "WEIGHTS_0": wt}, "indices": ix, "material": 0}]}],
        "animations": [
            {"name": "Bend", "samplers": [{"input": t3, "output": bend, "interpolation": "LINEAR"}], "channels": [{"sampler": 0, "target": {"node": 1, "path": "rotation"}}]},
            {"name": "Swing", "samplers": [{"input": t2, "output": swing, "interpolation": "LINEAR"}], "channels": [{"sampler": 0, "target": {"node": 1, "path": "rotation"}}]},
            {"name": "Walk", "samplers": [{"input": wt_acc, "output": wv_acc, "interpolation": "LINEAR"}], "channels": [{"sampler": 0, "target": {"node": 0, "path": "translation"}}]},
        ],
    }));
    write(dir, name, &doc)
}

/// Minimal ASCII FBX 7.4: a 1 m cube authored in centimeters with one
/// material and a 1 s Y-rotation take (0° → 90°).
pub fn cube_fbx(dir: &Path, name: &str) -> PathBuf {
    let s = r#"; FBX 7.4.0 project file
FBXHeaderExtension:  {
	FBXHeaderVersion: 1003
	FBXVersion: 7400
}
GlobalSettings:  {
	Version: 1000
	Properties70:  {
		P: "UpAxis", "int", "Integer", "",1
		P: "UpAxisSign", "int", "Integer", "",1
		P: "FrontAxis", "int", "Integer", "",2
		P: "FrontAxisSign", "int", "Integer", "",1
		P: "CoordAxis", "int", "Integer", "",0
		P: "CoordAxisSign", "int", "Integer", "",1
		P: "UnitScaleFactor", "double", "Number", "",1
		P: "TimeMode", "enum", "", "",6
	}
}
Objects:  {
	Geometry: 1000, "Geometry::Cube", "Mesh" {
		Vertices: *24 {
			a: -50,0,-50,50,0,-50,50,0,50,-50,0,50,-50,100,-50,50,100,-50,50,100,50,-50,100,50
		}
		PolygonVertexIndex: *24 {
			a: 0,1,2,-4,4,7,6,-6,0,4,5,-2,1,5,6,-3,2,6,7,-4,3,7,4,-1
		}
		GeometryVersion: 124
		LayerElementUV: 0 {
			Version: 101
			Name: "UVMap"
			MappingInformationType: "ByPolygonVertex"
			ReferenceInformationType: "IndexToDirect"
			UV: *8 {
				a: 0,0,1,0,1,1,0,1
			}
			UVIndex: *24 {
				a: 0,1,2,3,0,1,2,3,0,1,2,3,0,1,2,3,0,1,2,3,0,1,2,3
			}
		}
		LayerElementMaterial: 0 {
			Version: 101
			Name: ""
			MappingInformationType: "AllSame"
			ReferenceInformationType: "IndexToDirect"
			Materials: *1 {
				a: 0
			}
		}
		Layer: 0 {
			Version: 100
			LayerElement:  {
				Type: "LayerElementUV"
				TypedIndex: 0
			}
			LayerElement:  {
				Type: "LayerElementMaterial"
				TypedIndex: 0
			}
		}
	}
	Model: 2000, "Model::Cube", "Mesh" {
		Version: 232
		Properties70:  {
			P: "Lcl Translation", "Lcl Translation", "", "A",0,0,0
			P: "Lcl Rotation", "Lcl Rotation", "", "A",0,0,0
			P: "Lcl Scaling", "Lcl Scaling", "", "A",1,1,1
		}
		Shading: T
		Culling: "CullingOff"
	}
	Material: 3000, "Material::M_Body", "" {
		Version: 102
		ShadingModel: "phong"
		MultiLayer: 0
	}
	AnimationStack: 4000, "AnimStack::Spin", "" {
		Properties70:  {
			P: "LocalStart", "KTime", "Time", "",0
			P: "LocalStop", "KTime", "Time", "",46186158000
			P: "ReferenceStart", "KTime", "Time", "",0
			P: "ReferenceStop", "KTime", "Time", "",46186158000
		}
	}
	AnimationLayer: 5000, "AnimLayer::BaseLayer", "" {
	}
	AnimationCurveNode: 6000, "AnimCurveNode::R", "" {
		Properties70:  {
			P: "d|X", "Number", "", "A",0
			P: "d|Y", "Number", "", "A",0
			P: "d|Z", "Number", "", "A",0
		}
	}
	AnimationCurve: 7000, "AnimCurve::", "" {
		Default: 0
		KeyVer: 4009
		KeyTime: *2 {
			a: 0,46186158000
		}
		KeyValueFloat: *2 {
			a: 0,90
		}
		KeyAttrFlags: *1 {
			a: 24836
		}
		KeyAttrDataFloat: *4 {
			a: 0,0,255790911,0
		}
		KeyAttrRefCount: *1 {
			a: 2
		}
	}
}
Connections:  {
	C: "OO",2000,0
	C: "OO",1000,2000
	C: "OO",3000,2000
	C: "OO",5000,4000
	C: "OO",6000,5000
	C: "OP",6000,2000, "Lcl Rotation"
	C: "OP",7000,6000, "d|Y"
}
"#;
    let p = dir.join(name);
    std::fs::write(&p, s).unwrap();
    p
}
