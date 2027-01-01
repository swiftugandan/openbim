//! glTF 2.0 and binary GLB writer (spec/cli.md, `bim export --format gltf|glb`):
//! - `.gltf`: one JSON document with the buffer embedded as a base64 `data:` URI.
//! - `.glb`: genuine binary GLB container (magic `glTF`, version 2, JSON chunk + BIN chunk).
//!
//! Nodes are organised hierarchically as `Site → Building → Level → Elements`. Each element mesh
//! node carries `extras.id` (the entity's `_name`) and `extras.kind`, PBR `pbrMetallicRoughness`
//! materials (plus `KHR_materials_transmission` when any used material has `transmission > 0`),
//! metres, glTF's y-up frame: glTF (x, y, z) = model (x, z, −y). Each mesh node is translated to
//! its element's bounding-box centre and its float32 positions are relative to that, so precision
//! does not depend on the distance from the origin. Multi-material assemblies whose per-material
//! subsets are closed sub-meshes (fenestration, curtain walls, fixtures, roofs, stairs) emit one
//! primitive per material.

use std::collections::{BTreeMap, HashMap};
use std::fmt::Write as _;

use bim_doc::{Document, EntityId, Value};

use crate::{Element, MaterialDef, Mesh, Model};

/// Model frame (z up) to glTF frame (y up).
fn y_up(x: f64, y: f64, z: f64) -> [f64; 3] {
    [x, z, -y]
}

/// The glTF document for a compiled [`Model`], including its PBR material palette.
pub fn model_to_gltf(model: &Model) -> String {
    build_gltf(None, &model.elements, &model.materials, true).0
}

/// The binary GLB document for a compiled [`Model`], including its PBR material palette.
pub fn model_to_glb(model: &Model) -> Vec<u8> {
    to_glb_bytes(None, &model.elements, &model.materials)
}

/// The glTF document for a compiled [`Model`] with `Site → Building → Level → Elements` hierarchy
/// resolved from `doc`.
pub fn model_to_gltf_with_doc(doc: &Document, model: &Model) -> String {
    build_gltf(Some(doc), &model.elements, &model.materials, true).0
}

/// The binary GLB document for a compiled [`Model`] with `Site → Building → Level → Elements`
/// hierarchy resolved from `doc`.
pub fn model_to_glb_with_doc(doc: &Document, model: &Model) -> Vec<u8> {
    to_glb_bytes(Some(doc), &model.elements, &model.materials)
}

/// The glTF document for `elements` with default material.
pub fn to_gltf(elements: &[Element]) -> String {
    let default_palette = [MaterialDef::default()];
    to_gltf_with_materials(elements, &default_palette)
}

/// The glTF document for `elements` and `materials`, as a string.
pub fn to_gltf_with_materials(elements: &[Element], materials: &[MaterialDef]) -> String {
    build_gltf(None, elements, materials, true).0
}

/// The binary GLB document for `elements` and `materials`.
pub fn to_glb_with_materials(elements: &[Element], materials: &[MaterialDef]) -> Vec<u8> {
    to_glb_bytes(None, elements, materials)
}

fn to_glb_bytes(doc: Option<&Document>, elements: &[Element], materials: &[MaterialDef]) -> Vec<u8> {
    let (json_str, mut bin) = build_gltf(doc, elements, materials, false);
    let mut json_bytes = json_str.into_bytes();
    while json_bytes.len() % 4 != 0 {
        json_bytes.push(b' ');
    }
    while bin.len() % 4 != 0 {
        bin.push(0);
    }
    let has_bin = !bin.is_empty();
    let total_len = 12 + 8 + json_bytes.len() + if has_bin { 8 + bin.len() } else { 0 };
    let mut out = Vec::with_capacity(total_len);
    // GLB 2.0 header
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&(total_len as u32).to_le_bytes());
    // JSON chunk
    out.extend_from_slice(&(json_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&json_bytes);
    // BIN chunk (only when buffer data is non-empty)
    if has_bin {
        out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
        out.extend_from_slice(b"BIN\0");
        out.extend_from_slice(&bin);
    }
    out
}

/// Resolves an entity's owning `Level` id by inspecting `level`/`base` refs and host/parent chains.
fn element_level(doc: &Document, id: EntityId) -> Option<EntityId> {
    let mut cur = doc.get(id)?;
    for _ in 0..4 {
        for key in ["level", "base"] {
            if let Some(Value::Ref(lid)) = cur.props.get(key) {
                if doc.get(*lid).is_some_and(|e| e.kind == "Level") {
                    return Some(*lid);
                }
            }
        }
        let parent = match cur.kind.as_str() {
            "Opening" | "Foundation" | "SlabOpening" => cur.props.get("host"),
            "RoofPlane" => cur.props.get("roof"),
            "StairFlight" | "StairLanding" | "Railing" => cur.props.get("stair"),
            _ => None,
        };
        match parent {
            Some(Value::Ref(pid)) => {
                let Some(next) = doc.get(*pid) else { break };
                cur = next;
            }
            _ => break,
        }
    }
    None
}

fn entity_name(doc: &Document, id: EntityId) -> String {
    if let Some(Value::Text(name)) = doc.get(id).and_then(|e| e.props.get("_name")) {
        return name.clone();
    }
    id.to_ulid_string()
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

fn format_container_node(name: &str, extras_id: Option<&str>, kind: &str, children: &[usize]) -> String {
    let mut name_json = String::new();
    write_str(&mut name_json, name);
    let mut kind_json = String::new();
    write_str(&mut kind_json, kind);
    let mut s = format!("{{\"name\":{name_json}");
    if !children.is_empty() {
        let cs: Vec<String> = children.iter().map(|c| c.to_string()).collect();
        let _ = write!(s, ",\"children\":[{}]", cs.join(","));
    }
    if let Some(eid) = extras_id {
        let mut id_json = String::new();
        write_str(&mut id_json, eid);
        let _ = write!(s, ",\"extras\":{{\"id\":{id_json},\"kind\":{kind_json}}}");
    } else {
        let _ = write!(s, ",\"extras\":{{\"kind\":{kind_json}}}");
    }
    s.push('}');
    s
}

/// Builds the glTF JSON string and raw binary buffer.
fn build_gltf(
    doc: Option<&Document>,
    elements: &[Element],
    materials: &[MaterialDef],
    embed_base64: bool,
) -> (String, Vec<u8>) {
    let fallback = [MaterialDef::default()];
    let palette = if materials.is_empty() { &fallback[..] } else { materials };

    let mut bin: Vec<u8> = Vec::new();
    let (mut views, mut accessors, mut meshes, mut nodes) = (Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let mut used_mat_remap: HashMap<usize, usize> = HashMap::new();
    let mut emitted_mats: Vec<&MaterialDef> = Vec::new();
    let mut emitted_elems: Vec<(usize, EntityId, &str, &str)> = Vec::new();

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
        let node_index = nodes.len();
        nodes.push(format!(
            "{{\"name\":{name},\"mesh\":{mesh_index},\"translation\":[{},{},{}],\"extras\":{{\"id\":{name},\"kind\":{kind}}}}}",
            n(t[0]), n(t[1]), n(t[2])
        ));
        emitted_elems.push((node_index, el.id, &el.kind, &el.name));
    }

    // Pad binary buffer to 4-byte boundary for GLB compliance.
    while bin.len() % 4 != 0 {
        bin.push(0);
    }

    // Build Site -> Building -> Level -> Elements hierarchy when any elements were emitted.
    let mut root_nodes: Vec<usize> = Vec::new();
    if !emitted_elems.is_empty() {
        let mut site_mesh_nodes: Vec<usize> = Vec::new();
        let mut site_mesh_names: Vec<&str> = Vec::new();
        let mut building_elems: Vec<(usize, EntityId)> = Vec::new();
        for &(ni, eid, kind, name) in &emitted_elems {
            if kind == "Site" {
                site_mesh_nodes.push(ni);
                site_mesh_names.push(name);
            } else {
                building_elems.push((ni, eid));
            }
        }

        let mut building_children: Vec<usize> = Vec::new();
        if let Some(doc) = doc {
            // Collect Level entities sorted by (elevation, name) for deterministic output.
            let mut levels: Vec<(f64, String, EntityId)> = doc
                .entities()
                .filter(|e| e.kind == "Level")
                .map(|e| {
                    let elev = match e.props.get("elevation") {
                        Some(Value::Num(v)) if v.is_finite() => *v,
                        _ => 0.0,
                    };
                    (elev, entity_name(doc, e.id), e.id)
                })
                .collect();
            levels.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(&b.1)));

            let mut by_level: BTreeMap<EntityId, Vec<usize>> = BTreeMap::new();
            let mut unleveled: Vec<usize> = Vec::new();
            for (ni, eid) in building_elems {
                if let Some(lid) = element_level(doc, eid) {
                    by_level.entry(lid).or_default().push(ni);
                } else {
                    unleveled.push(ni);
                }
            }

            if levels.is_empty() {
                // Ensure a Level node still exists in the Site -> Building -> Level hierarchy.
                let lvl_idx = nodes.len();
                nodes.push(format_container_node("Level 0", None, "Level", &unleveled));
                building_children.push(lvl_idx);
            } else {
                for (_, lname, lid) in levels {
                    let children = by_level.remove(&lid).unwrap_or_default();
                    let lvl_idx = nodes.len();
                    nodes.push(format_container_node(&lname, Some(&lname), "Level", &children));
                    building_children.push(lvl_idx);
                }
                // Any elements whose level wasn't in `levels` or had no level sit under Building.
                for (_, extra) in by_level {
                    building_children.extend(extra);
                }
                building_children.extend(unleveled);
            }
        } else {
            let children: Vec<usize> = building_elems.into_iter().map(|(ni, _)| ni).collect();
            let lvl_idx = nodes.len();
            nodes.push(format_container_node("Level 0", None, "Level", &children));
            building_children.push(lvl_idx);
        }

        let building_idx = nodes.len();
        nodes.push(format_container_node("Building", None, "Building", &building_children));

        let mut site_children = site_mesh_nodes;
        site_children.push(building_idx);

        // Use the first Site entity's name if present and not already used as a mesh node's extras.id.
        let site_entity_name = doc.and_then(|d| {
            let mut sites: Vec<String> = d
                .entities()
                .filter(|e| e.kind == "Site")
                .map(|e| entity_name(d, e.id))
                .collect();
            sites.sort();
            sites.into_iter().next()
        });
        let (site_label, site_extras_id) = match site_entity_name {
            Some(ref sname) if !site_mesh_names.iter().any(|&n| n == sname) => {
                (sname.as_str(), Some(sname.as_str()))
            }
            _ => ("Site", None),
        };
        let site_idx = nodes.len();
        nodes.push(format_container_node(site_label, site_extras_id, "Site", &site_children));
        root_nodes.push(site_idx);
    }

    let uses_transmission = emitted_mats.iter().any(|m| m.transmission > 0.0);
    let mut out = String::from("{\"asset\":{\"version\":\"2.0\",\"generator\":\"bim (openbim)\"}");
    if uses_transmission {
        out.push_str(",\"extensionsUsed\":[\"KHR_materials_transmission\"]");
    }
    out.push_str(",\"scene\":0,\"scenes\":[{");
    if !root_nodes.is_empty() {
        let roots: Vec<String> = root_nodes.iter().map(|i| i.to_string()).collect();
        let _ = write!(out, "\"nodes\":[{}]", roots.join(","));
    }
    out.push_str("}]");
    if !nodes.is_empty() {
        let mat_json: Vec<String> = emitted_mats.iter().map(|m| format_material(m)).collect();
        let _ = write!(
            out,
            ",\"nodes\":[{}],\"meshes\":[{}],\"materials\":[{}],\"accessors\":[{}],\"bufferViews\":[{}]",
            nodes.join(","),
            meshes.join(","),
            mat_json.join(","),
            accessors.join(","),
            views.join(","),
        );
        if !bin.is_empty() {
            if embed_base64 {
                let _ = write!(
                    out,
                    ",\"buffers\":[{{\"byteLength\":{},\"uri\":\"data:application/octet-stream;base64,{}\"}}]",
                    bin.len(),
                    base64(&bin)
                );
            } else {
                let _ = write!(out, ",\"buffers\":[{{\"byteLength\":{}}}]", bin.len());
            }
        }
    }
    out.push('}');
    if embed_base64 {
        out.push('\n');
    }
    (out, bin)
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
