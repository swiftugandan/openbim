//! Live `bim-spatial` BVH/R*-tree queries (`within`, `nearest`, `raycast`, `clearance`) for
//! `Model::spatialQuery` (`spec/web.md`, `spec/mcp.md`).

use std::cell::OnceCell;
use std::collections::HashMap;

use bim_doc::{Document, EntityId, Value};
use bim_model::clash::mesh_distance;
use bim_model::{Mesh, Model as CompiledModel};
use bim_spatial::{Aabb, Bvh, RStarTree, Triangle};

struct IndexedElement {
    name: String,
    bounds: Aabb,
    mesh: Mesh,
    bvh: OnceCell<Bvh>,
}

impl IndexedElement {
    #[inline]
    fn pos(&self, idx: u32) -> [f64; 3] {
        let p = self.mesh.positions[idx as usize];
        [p.x, p.y, p.z]
    }

    fn bvh(&self) -> &Bvh {
        self.bvh.get_or_init(|| {
            let tris: Vec<Triangle> = self
                .mesh
                .triangles
                .iter()
                .map(|&[i0, i1, i2]| [self.pos(i0), self.pos(i1), self.pos(i2)])
                .collect();
            Bvh::build(&tris)
        })
    }

    fn closest_point_to(&self, p: [f64; 3]) -> ([f64; 3], f64) {
        let mut best_d2 = f64::INFINITY;
        let mut best_pt = self.bounds.center();
        for &[i0, i1, i2] in &self.mesh.triangles {
            let q = closest_point_on_triangle(p, self.pos(i0), self.pos(i1), self.pos(i2));
            let d2 = dist2(p, q);
            if d2 < best_d2 {
                best_d2 = d2;
                best_pt = q;
            }
        }
        (best_pt, best_d2.sqrt())
    }
}

pub(crate) struct SpatialIndex {
    elements: Vec<IndexedElement>,
    tree: RStarTree<usize>,
    by_name: HashMap<String, usize>,
    by_id: HashMap<EntityId, usize>,
    scene_bounds: Aabb,
}

impl SpatialIndex {
    pub(crate) fn build(
        doc: &Document,
        names: &HashMap<EntityId, String>,
        compiled: &CompiledModel,
    ) -> Self {
        let mut elements = Vec::new();
        let mut items = Vec::new();
        let mut by_name = HashMap::new();
        let mut by_id = HashMap::new();
        let mut scene_bounds = Aabb::EMPTY;

        for el in &compiled.elements {
            if el.mesh.triangles.is_empty() || el.mesh.positions.is_empty() {
                continue;
            }
            let mut bounds = Aabb::EMPTY;
            for &p in &el.mesh.positions {
                bounds.add_point([p.x, p.y, p.z]);
            }
            if bounds.is_empty() {
                continue;
            }
            let name = doc
                .get(el.id)
                .and_then(|e| match e.props.get("_name") {
                    Some(Value::Text(s)) => Some(s.clone()),
                    _ => None,
                })
                .or_else(|| names.get(&el.id).cloned())
                .unwrap_or_else(|| el.id.to_ulid_string());
            let idx = elements.len();
            by_name.insert(name.clone(), idx);
            by_name.insert(el.id.to_ulid_string(), idx);
            by_id.insert(el.id, idx);
            scene_bounds = scene_bounds.union(&bounds);
            items.push((bounds, idx));
            elements.push(IndexedElement {
                name,
                bounds,
                mesh: el.mesh.clone(),
                bvh: OnceCell::new(),
            });
        }

        let tree = RStarTree::bulk_load(items);
        Self {
            elements,
            tree,
            by_name,
            by_id,
            scene_bounds,
        }
    }

    pub(crate) fn query(&self, query_json: &str) -> Result<String, String> {
        let val: serde_json::Value =
            serde_json::from_str(query_json).map_err(|e| format!("invalid spatialQuery JSON: {e}"))?;
        let Some(obj) = val.as_object() else {
            return Err("spatialQuery must be a JSON object".into());
        };
        let kind = obj
            .get("kind")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "spatialQuery requires string field `kind`".to_string())?;

        let hits = match kind {
            "within" => self.query_within(obj)?,
            "nearest" => self.query_nearest(obj)?,
            "raycast" => self.query_raycast(obj)?,
            "clearance" => self.query_clearance(obj)?,
            other => {
                return Err(format!(
                    "unknown spatialQuery kind `{other}` (expected within, nearest, raycast, or clearance)"
                ));
            }
        };

        let out = serde_json::json!({ "hits": hits });
        serde_json::to_string(&out).map_err(|e| format!("JSON serialization failed: {e}"))
    }

    fn query_within(
        &self,
        obj: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Vec<serde_json::Value>, String> {
        let has_box = obj.get("min").is_some_and(|v| !v.is_null())
            || obj.get("max").is_some_and(|v| !v.is_null());
        if has_box {
            let min = parse_vec3(obj, "min")?;
            let max = parse_vec3(obj, "max")?;
            for i in 0..3 {
                if min[i] > max[i] {
                    return Err(format!("`min[{i}]` ({}) must be <= `max[{i}]` ({})", min[i], max[i]));
                }
            }
            let qbox = Aabb::new(min, max);
            let mut results: Vec<(f64, &str)> = self
                .tree
                .query_intersects(&qbox)
                .into_iter()
                .map(|&idx| (0.0, self.elements[idx].name.as_str()))
                .collect();
            results.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
            Ok(results
                .into_iter()
                .map(|(distance, entity)| serde_json::json!({ "entity": entity, "distance": distance }))
                .collect())
        } else if obj.get("radius").is_some_and(|v| !v.is_null()) {
            let p = if obj.get("point").is_some_and(|v| !v.is_null()) {
                parse_vec3(obj, "point")?
            } else {
                parse_vec3(obj, "origin")?
            };
            let radius = parse_non_neg_f64(obj, "radius")?;
            let qbox = Aabb::new([p[0] - radius, p[1] - radius, p[2] - radius], [p[0] + radius, p[1] + radius, p[2] + radius]);
            let mut results: Vec<(f64, &str, [f64; 3])> = Vec::new();
            for &idx in self.tree.query_intersects(&qbox) {
                let el = &self.elements[idx];
                if el.bounds.distance_to_point(p) > radius + 1e-12 {
                    continue;
                }
                let (pt, d) = el.closest_point_to(p);
                if d <= radius + 1e-9 {
                    results.push((d, el.name.as_str(), pt));
                }
            }
            results.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
            Ok(results
                .into_iter()
                .map(|(distance, entity, point)| {
                    serde_json::json!({ "entity": entity, "distance": distance, "point": point })
                })
                .collect())
        } else {
            Err("`within` query requires either (`min`, `max`) or (`point`/`origin`, `radius`)".into())
        }
    }

    fn query_nearest(
        &self,
        obj: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Vec<serde_json::Value>, String> {
        let p = if obj.get("point").is_some_and(|v| !v.is_null()) {
            parse_vec3(obj, "point")?
        } else {
            parse_vec3(obj, "origin")?
        };
        let k = parse_opt_k(obj)?.unwrap_or(1);
        if self.elements.is_empty() {
            return Ok(Vec::new());
        }
        // Over-fetch from the R*-tree so exact triangle distance ordering matches global nearest.
        let fetch = k.saturating_mul(4).max(16).min(self.elements.len());
        let mut results: Vec<(f64, &str, [f64; 3])> = self
            .tree
            .nearest(p, fetch)
            .into_iter()
            .map(|&idx| {
                let el = &self.elements[idx];
                let (pt, d) = el.closest_point_to(p);
                (d, el.name.as_str(), pt)
            })
            .collect();
        // Verify no unvisited element has an AABB closer than our k-th exact surface hit.
        results.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        if results.len() >= k {
            let kth = results[k - 1].0;
            let bound_box = Aabb::new([p[0] - kth, p[1] - kth, p[2] - kth], [p[0] + kth, p[1] + kth, p[2] + kth]);
            let seen: std::collections::HashSet<&str> = results.iter().map(|r| r.1).collect();
            let mut extra = Vec::new();
            for &idx in self.tree.query_intersects(&bound_box) {
                let el = &self.elements[idx];
                if !seen.contains(el.name.as_str()) {
                    let (pt, d) = el.closest_point_to(p);
                    if d <= kth + 1e-9 {
                        extra.push((d, el.name.as_str(), pt));
                    }
                }
            }
            if !extra.is_empty() {
                results.extend(extra);
                results.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
            }
        }
        results.truncate(k);
        Ok(results
            .into_iter()
            .map(|(distance, entity, point)| {
                serde_json::json!({ "entity": entity, "distance": distance, "point": point })
            })
            .collect())
    }

    fn query_raycast(
        &self,
        obj: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Vec<serde_json::Value>, String> {
        let origin = parse_vec3(obj, "origin")?;
        let raw_dir = parse_vec3(obj, "direction")?;
        let len = (raw_dir[0] * raw_dir[0] + raw_dir[1] * raw_dir[1] + raw_dir[2] * raw_dir[2]).sqrt();
        if !len.is_finite() || len <= 1e-12 {
            return Err("`direction` must be a non-zero finite vector".into());
        }
        let dir = [raw_dir[0] / len, raw_dir[1] / len, raw_dir[2] / len];
        let limit = parse_opt_k(obj)?;

        let mut results: Vec<(f64, &str, [f64; 3])> = Vec::new();
        for el in &self.elements {
            if !ray_intersects_aabb(origin, dir, &el.bounds) {
                continue;
            }
            if let Some((_, t)) = el.bvh().raycast(origin, dir) {
                if t >= 0.0 && t.is_finite() {
                    let pt = [
                        origin[0] + dir[0] * t,
                        origin[1] + dir[1] * t,
                        origin[2] + dir[2] * t,
                    ];
                    results.push((t, el.name.as_str(), pt));
                }
            }
        }
        results.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        if let Some(k) = limit {
            results.truncate(k);
        }
        Ok(results
            .into_iter()
            .map(|(distance, entity, point)| {
                serde_json::json!({ "entity": entity, "distance": distance, "point": point })
            })
            .collect())
    }

    fn query_clearance(
        &self,
        obj: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Vec<serde_json::Value>, String> {
        let entity_key = obj
            .get("entity")
            .and_then(|v| v.as_str())
            .ok_or_else(|| "`clearance` query requires string field `entity`".to_string())?;
        let idx = self
            .by_name
            .get(entity_key)
            .copied()
            .or_else(|| self.by_id.get(&EntityId::parse(entity_key)).copied())
            .ok_or_else(|| format!("entity `{entity_key}` not found or has no geometry"))?;
        let target = &self.elements[idx];
        let radius = match obj.get("radius").or_else(|| obj.get("clearance")) {
            None | Some(serde_json::Value::Null) => None,
            Some(_) => {
                let key = if obj.get("radius").is_some() { "radius" } else { "clearance" };
                Some(parse_non_neg_f64(obj, key)?)
            }
        };
        let limit = parse_opt_k(obj)?;

        let diag = if self.scene_bounds.is_empty() {
            1.0
        } else {
            let dx = self.scene_bounds.max[0] - self.scene_bounds.min[0];
            let dy = self.scene_bounds.max[1] - self.scene_bounds.min[1];
            let dz = self.scene_bounds.max[2] - self.scene_bounds.min[2];
            (dx * dx + dy * dy + dz * dz).sqrt().max(1.0)
        };
        let search_within = radius.map(|r| r + 1e-6).unwrap_or(diag + 1.0);
        let reach = Aabb::new(
            target.bounds.min.map(|c| c - search_within),
            target.bounds.max.map(|c| c + search_within),
        );

        let mut results: Vec<(f64, &str)> = Vec::new();
        for &other_idx in self.tree.query_intersects(&reach) {
            if other_idx == idx {
                continue;
            }
            let other = &self.elements[other_idx];
            if let Some(d) = mesh_distance(&target.mesh, &other.mesh, search_within) {
                if radius.is_none_or(|r| d <= r + 1e-9) {
                    results.push((d, other.name.as_str()));
                }
            }
        }
        results.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.cmp(b.1)));
        if let Some(k) = limit {
            results.truncate(k);
        }
        Ok(results
            .into_iter()
            .map(|(distance, entity)| serde_json::json!({ "entity": entity, "distance": distance }))
            .collect())
    }
}

fn parse_vec3(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<[f64; 3], String> {
    let arr = obj
        .get(key)
        .and_then(|v| v.as_array())
        .ok_or_else(|| format!("`{key}` must be a [x, y, z] array of finite numbers"))?;
    if arr.len() != 3 {
        return Err(format!("`{key}` must have length 3, got {}", arr.len()));
    }
    let mut out = [0.0; 3];
    for (i, v) in arr.iter().enumerate() {
        let Some(n) = v.as_f64().filter(|x| x.is_finite()) else {
            return Err(format!("`{key}[{i}]` must be a finite number"));
        };
        out[i] = n;
    }
    Ok(out)
}

fn parse_non_neg_f64(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<f64, String> {
    let n = obj
        .get(key)
        .and_then(|v| v.as_f64())
        .filter(|x| x.is_finite() && *x >= 0.0)
        .ok_or_else(|| format!("`{key}` must be a non-negative finite number"))?;
    Ok(n)
}

fn parse_opt_k(obj: &serde_json::Map<String, serde_json::Value>) -> Result<Option<usize>, String> {
    let Some(val) = obj.get("k") else {
        return Ok(None);
    };
    if val.is_null() {
        return Ok(None);
    }
    let n = val
        .as_u64()
        .filter(|&k| k >= 1)
        .ok_or_else(|| "`k` must be a positive integer".to_string())?;
    Ok(Some(n as usize))
}

fn ray_intersects_aabb(origin: [f64; 3], dir: [f64; 3], b: &Aabb) -> bool {
    let mut tmin = 0.0f64;
    let mut tmax = f64::INFINITY;
    for i in 0..3 {
        if dir[i].abs() <= 1e-15 {
            if origin[i] < b.min[i] || origin[i] > b.max[i] {
                return false;
            }
        } else {
            let inv = 1.0 / dir[i];
            let mut t1 = (b.min[i] - origin[i]) * inv;
            let mut t2 = (b.max[i] - origin[i]) * inv;
            if t1 > t2 {
                std::mem::swap(&mut t1, &mut t2);
            }
            tmin = tmin.max(t1);
            tmax = tmax.min(t2);
            if tmin > tmax {
                return false;
            }
        }
    }
    tmax >= 0.0
}

#[inline]
fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

#[inline]
fn dot(a: [f64; 3], b: [f64; 3]) -> f64 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

#[inline]
fn dist2(a: [f64; 3], b: [f64; 3]) -> f64 {
    let d = sub(a, b);
    dot(d, d)
}

/// Exact closest point on triangle `(a, b, c)` to point `p` (Ericson, RTCD §5.1.5).
fn closest_point_on_triangle(p: [f64; 3], a: [f64; 3], b: [f64; 3], c: [f64; 3]) -> [f64; 3] {
    let ab = sub(b, a);
    let ac = sub(c, a);
    let ap = sub(p, a);
    let d1 = dot(ab, ap);
    let d2 = dot(ac, ap);
    if d1 <= 0.0 && d2 <= 0.0 {
        return a;
    }

    let bp = sub(p, b);
    let d3 = dot(ab, bp);
    let d4 = dot(ac, bp);
    if d3 >= 0.0 && d4 <= d3 {
        return b;
    }

    let vc = d1 * d4 - d3 * d2;
    if vc <= 0.0 && d1 >= 0.0 && d3 <= 0.0 {
        let v = d1 / (d1 - d3);
        return [a[0] + v * ab[0], a[1] + v * ab[1], a[2] + v * ab[2]];
    }

    let cp = sub(p, c);
    let d5 = dot(ab, cp);
    let d6 = dot(ac, cp);
    if d6 >= 0.0 && d5 <= d6 {
        return c;
    }

    let vb = d5 * d2 - d1 * d6;
    if vb <= 0.0 && d2 >= 0.0 && d6 <= 0.0 {
        let w = d2 / (d2 - d6);
        return [a[0] + w * ac[0], a[1] + w * ac[1], a[2] + w * ac[2]];
    }

    let va = d3 * d6 - d5 * d4;
    if va <= 0.0 && (d4 - d3) >= 0.0 && (d5 - d6) >= 0.0 {
        let w = (d4 - d3) / ((d4 - d3) + (d5 - d6));
        return [
            b[0] + w * (c[0] - b[0]),
            b[1] + w * (c[1] - b[1]),
            b[2] + w * (c[2] - b[2]),
        ];
    }

    let denom = 1.0 / (va + vb + vc);
    let v = vb * denom;
    let w = vc * denom;
    [
        a[0] + ab[0] * v + ac[0] * w,
        a[1] + ab[1] * v + ac[1] * w,
        a[2] + ab[2] * v + ac[2] * w,
    ]
}
