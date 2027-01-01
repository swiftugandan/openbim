//! glTF 2.0 writer (spec/cli.md, `bim export --format gltf`): one JSON document with the buffer
//! embedded as a base64 `data:` URI, one mesh node per element carrying `extras.id` (the entity's
//! name) and `extras.kind`, PBR `pbrMetallicRoughness` materials (plus `KHR_materials_transmission`
//! when any used material has `transmission > 0`), metres, glTF's y-up frame:
//! glTF (x, y, z) = model (x, z, −y). Each node is translated to its element's bounding-box centre
//! and its float32 positions are relative to that, so precision does not depend on the distance
//! from the origin. Multi-material assemblies whose per-material subsets are closed sub-meshes
//! (fenestration, curtain walls, fixtures, roofs, stairs) emit one primitive per material.

use std::collections::HashMap;
use std::fmt::Write as _;

use crate::{Element, MaterialDef, Mesh, Model};

/// Model frame (z up) to glTF frame (y up).
fn y_up(x: f64, y: f64, z: f64) -> [f64; 3] {
    [x, z, -y]
}

/// The glTF document for a compiled [`Model`], including its PBR material palette.
pub fn model_to_gltf(model: &Model) -> String {
    to_gltf_with_materials(&model.elements, &model.materials)
}

/// The glTF document for `elements` with default material.
pub fn to_gltf(elements: &[Element]) -> String {
    let default_palette = [MaterialDef::default()];
    to_gltf_with_materials(elements, &default_palette)
}

/// Groups triangles of `mesh` by material id (first-seen order), returning `(material_id, tri_indices)`
/// slices. When `mesh` is a single closed solid whose skin patches per material are open faces
/// (e.g. a multi-layer `Wall`'s outer skin), keeps one watertight primitive carrying the primary
/// material so every exported solid primitive remains a closed 2-manifold.
fn primitive_groups(mesh: &Mesh, mat_count: usize) -> Vec<(usize, Vec<[u32; 3]>)> {
    let tri_mat = |ti: usize| -> usize {
        mesh.material_ids
            .get(ti)
            .map(|&m| (m as usize).min(mat_count.saturating_sub(1)))
            .unwrap_or(0)
    };
    let mut order: Vec<usize> = Vec::new();
    let mut groups: HashMap<usize, Vec<[u32; 3]>> = HashMap::new();
    for (ti, &tri) in mesh.triangles.iter().enumerate() {
        let m = tri_mat(ti);
        if !groups.contains_key(&m) {
            order.push(m);
        }
        groups.entry(m).or_default().push(tri);
    }
    if order.len() <= 1 {
        let m = order.first().copied().unwrap_or(0);
        return vec![(m, mesh.triangles.clone())];
    }
    if mesh.is_closed() {
        let all_closed = order.iter().all(|m| {
            let tris = &groups[m];
            let sub = Mesh::new(mesh.positions.clone(), tris.clone());
            sub.is_closed()
        });
        if !all_closed {
            return vec![(order[0], mesh.triangles.clone())];
        }
    }
    order.into_iter().map(|m| (m, groups.remove(&m).unwrap_or_default())).collect()
}

/// The glTF document for `elements` and `materials`, as a string.
pub fn to_gltf_with_materials(elements: &[Element], materials: &[MaterialDef]) -> String {
    let fallback = [MaterialDef::default()];
    let palette = if materials.is_empty() { &fallback[..] } else { materials };

    let mut bin: Vec<u8> = Vec::new();
    let (mut views, mut accessors, mut meshes, mut nodes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut used_mat_remap: HashMap<usize, usize> = HashMap::new();
    let mut emitted_mats: Vec<&MaterialDef> = Vec::new();

    for el in elements {
        let Some((lo, hi)) = el.mesh.bounds() else { continue };
        if el.mesh.triangles.is_empty() {
            continue;
        }
        let c = [(lo.x + hi.x) / 2.0, (lo.y + hi.y) / 2.0, (lo.z + hi.z) / 2.0];
        let groups = primitive_groups(&el.mesh, palette.len());
        let mut prim_strs: Vec<String> = Vec::with_capacity(groups.len());

        for (mat_idx, tris) in groups {
            if tris.is_empty() {
                continue;
            }
            let gltf_mat = *used_mat_remap.entry(mat_idx).or_insert_with(|| {
                let idx = emitted_mats.len();
                emitted_mats.push(&palette[mat_idx]);
                idx
            });

            // Compact vertices referenced by this primitive.
            let mut vmap: HashMap<u32, u32> = HashMap::new();
            let mut local: Vec<[f32; 3]> = Vec::new();
            let mut local_tris: Vec<[u32; 3]> = Vec::with_capacity(tris.len());
            for tri in &tris {
                let mapped = tri.map(|vi| {
                    *vmap.entry(vi).or_insert_with(|| {
                        let p = el.mesh.positions[vi as usize];
                        let q = y_up(p.x - c[0], p.y - c[1], p.z - c[2]).map(|v| v as f32);
                        local.push(q);
                        (local.len() - 1) as u32
                    })
                });
                local_tris.push(mapped);
            }

            let mut mn = [f32::INFINITY; 3];
            let mut mx = [f32::NEG_INFINITY; 3];
            for p in &local {
                for k in 0..3 {
                    mn[k] = mn[k].min(p[k]);
                    mx[k] = mx[k].max(p[k]);
                }
            }

            // Positions.
            let pos_off = bin.len();
            for p in &local {
                for v in p {
                    bin.extend_from_slice(&v.to_le_bytes());
                }
            }
            let pos_view = views.len();
            views.push(format!(
                "{{\"buffer\":0,\"byteOffset\":{pos_off},\"byteLength\":{},\"target\":34962}}",
                bin.len() - pos_off
            ));
            let pos_acc = accessors.len();
            accessors.push(format!(
                "{{\"bufferView\":{pos_view},\"componentType\":5126,\"count\":{},\"type\":\"VEC3\",\"min\":[{},{},{}],\"max\":[{},{},{}]}}",
                local.len(),
                f(mn[0]), f(mn[1]), f(mn[2]), f(mx[0]), f(mx[1]), f(mx[2])
            ));

            // Indices.
            let idx_off = bin.len();
            let (mut imin, mut imax) = (u32::MAX, 0u32);
            for t in &local_tris {
                for &i in t {
                    imin = imin.min(i);
                    imax = imax.max(i);
                    bin.extend_from_slice(&i.to_le_bytes());
                }
            }
            let idx_view = views.len();
            views.push(format!(
                "{{\"buffer\":0,\"byteOffset\":{idx_off},\"byteLength\":{},\"target\":34963}}",
                bin.len() - idx_off
            ));
            let idx_acc = accessors.len();
            accessors.push(format!(
                "{{\"bufferView\":{idx_view},\"componentType\":5125,\"count\":{},\"type\":\"SCALAR\",\"min\":[{imin}],\"max\":[{imax}]}}",
                local_tris.len() * 3
            ));

            prim_strs.push(format!(
                "{{\"attributes\":{{\"POSITION\":{pos_acc}}},\"indices\":{idx_acc},\"material\":{gltf_mat},\"mode\":4}}"
            ));
        }

        if prim_strs.is_empty() {
            continue;
        }
        let mut name = String::new();
        write_str(&mut name, &el.name);
        let mesh_index = meshes.len();
        meshes.push(format!("{{\"name\":{name},\"primitives\":[{}]}}", prim_strs.join(",")));
        let t = y_up(c[0], c[1], c[2]);
        let mut kind = String::new();
        write_str(&mut kind, &el.kind);
        nodes.push(format!(
            "{{\"name\":{name},\"mesh\":{mesh_index},\"translation\":[{},{},{}],\"extras\":{{\"id\":{name},\"kind\":{kind}}}}}",
            n(t[0]), n(t[1]), n(t[2])
        ));
    }

    let uses_transmission = emitted_mats.iter().any(|m| m.transmission > 0.0);
    let mut out = String::from("{\"asset\":{\"version\":\"2.0\",\"generator\":\"bim (openbim)\"}");
    if uses_transmission {
        out.push_str(",\"extensionsUsed\":[\"KHR_materials_transmission\"]");
    }
    out.push_str(",\"scene\":0,\"scenes\":[{");
    if !nodes.is_empty() {
        let roots: Vec<String> = (0..nodes.len()).map(|i| i.to_string()).collect();
        let _ = write!(out, "\"nodes\":[{}]", roots.join(","));
    }
    out.push_str("}]");
    if !nodes.is_empty() {
        let mat_json: Vec<String> = emitted_mats.iter().map(|m| format_material(m)).collect();
        let _ = write!(
            out,
            ",\"nodes\":[{}],\"meshes\":[{}],\"materials\":[{}],\"accessors\":[{}],\"bufferViews\":[{}],\"buffers\":[{{\"byteLength\":{},\"uri\":\"data:application/octet-stream;base64,{}\"}}]",
            nodes.join(","),
            meshes.join(","),
            mat_json.join(","),
            accessors.join(","),
            views.join(","),
            bin.len(),
            base64(&bin)
        );
    }
    out.push_str("}\n");
    out
}

fn format_material(m: &MaterialDef) -> String {
    let mut name = String::new();
    write_str(&mut name, &m.name);
    let c = m.base_color.map(|x| x.clamp(0.0, 1.0));
    let metal = m.metallic.clamp(0.0, 1.0);
    let rough = m.roughness.clamp(0.0, 1.0);
    let mut s = format!(
        "{{\"name\":{name},\"pbrMetallicRoughness\":{{\"baseColorFactor\":[{},{},{},{}],\"metallicFactor\":{},\"roughnessFactor\":{}}}",
        f(c[0]), f(c[1]), f(c[2]), f(c[3]), f(metal), f(rough)
    );
    if c[3] < 1.0 {
        s.push_str(",\"alphaMode\":\"BLEND\"");
    }
    if m.transmission > 0.0 {
        let tr = m.transmission.clamp(0.0, 1.0);
        let _ = write!(s, ",\"extensions\":{{\"KHR_materials_transmission\":{{\"transmissionFactor\":{}}}}}", f(tr));
    }
    s.push('}');
    s
}

/// A float32 written so that parsing it back as float32 gives the same value.
fn f(x: f32) -> String {
    n(x as f64)
}

fn n(x: f64) -> String {
    if x.is_finite() {
        format!("{x:?}")
    } else {
        "0.0".to_string()
    }
}

/// Appends `s` as a JSON string literal.
fn write_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 || c == '\u{2028}' || c == '\u{2029}' => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c => out.push(c),
        }
    }
    out.push('"');
}

/// Standard base64 with padding.
pub fn base64(data: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let v = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(A[(v >> 18) as usize & 63] as char);
        out.push(A[(v >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { A[(v >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { A[v as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn empty_model_is_valid_json_shape() {
        let s = to_gltf(&[]);
        assert!(s.contains("\"version\":\"2.0\""));
        assert!(!s.contains("buffers"));
    }
}
