//! `bim bcf <dir> create|export|import`: BCF 3.0 issue tracking over the document (spec/cli.md).
//! The format is [`bim_bcf`]; this module is the command line around it.
//!
//! * `bim bcf <dir> create --title <t> --entity <id> [<id>…]` makes a topic about those entities
//!   (type `Issue`, status `Open`, created now by `$USER`, one viewpoint whose camera frames the
//!   entities that have geometry) and mirrors it as an `Issue` entity: the entity's id is the new
//!   topic Guid used as a seed, `status` the TopicStatus and `entities` Refs to the components
//!   (see [`bim_bcf::mirror`] for the other props). Prints the topic Guid, lowercase, as its only
//!   line of output.
//! * `bim bcf <dir> export <file.bcfzip>` writes every `Issue` entity of the project as a BCF 3.0
//!   archive. Component `IfcGuid`s are those of the IFC4 export. The document is not changed.
//! * `bim bcf <dir> import <file.bcfzip>` mirrors every topic of the archive the same way (a topic
//!   already in the project is updated to the archive's, so importing a file twice changes nothing
//!   the second time).
//!
//! Every command checks everything first and then applies its ops in one transaction
//! ([`Project::apply_ops`]). A wrong command line, a file that is not a BCF 3.0 archive, a title
//! or id that cannot be used, and a component that is not an entity of the project are exit 2
//! with nothing applied.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fmt::Display;
use std::fs;
use std::io::Write;
use std::panic::{self, AssertUnwindSafe};
use std::path::Path;

use bim_bcf::xml::{is_blank, sanitize};
use bim_bcf::{datetime, guid, mirror, BcfError, Camera, ClippingPlane, Projection, Topic, Viewpoint, Visibility};
use bim_doc::{Document, Entity, EntityId, Value};
use bim_model::Model;

use crate::geometry::write_atomically;
use crate::ops::{resolve_id, LineOp, LineValue};
use crate::project::Project;
use crate::CliError;

type Outcome = Result<u8, CliError>;

const FORMS: &str = "bim bcf <dir> create --title <t> --entity <id> [<id>…] [--viewpoint <json>] | bim bcf <dir> export <file.bcfzip> | bim bcf <dir> import <file.bcfzip>";

fn usage(what: impl Display) -> CliError {
    CliError::Usage(format!("`{FORMS}`: {what}"))
}

/// The error for a file that cannot be read or written as BCF.
fn bcf_error(file: &Path, error: BcfError) -> CliError {
    CliError::Input(format!("{}: {error}", file.display()))
}

/// `bim bcf <dir> create|export|import …`.
pub(crate) fn bcf(args: &[OsString], out: &mut dyn Write) -> Outcome {
    let [dir, subcommand, rest @ ..] = args else {
        return Err(usage("needs a directory and a subcommand"));
    };
    let dir = Path::new(dir);
    match subcommand.to_str() {
        Some("create") => create(dir, rest, out),
        Some("export") => export(dir, one_file(rest, "export")?),
        Some("import") => import(dir, one_file(rest, "import")?),
        _ => Err(usage(format!("unknown subcommand `{}` (expected create, export or import)", subcommand.to_string_lossy()))),
    }
}

fn one_file<'a>(rest: &'a [OsString], subcommand: &str) -> Result<&'a Path, CliError> {
    match rest {
        [file] => Ok(Path::new(file)),
        _ => Err(usage(format!("`{subcommand}` takes one file, got {} operand(s)", rest.len()))),
    }
}

/// The arguments of `create`: `--title <t>`, `--entity <id> [<id>…]`, and optional `--viewpoint <json>`.
struct CreateArgs {
    title: String,
    entities: Vec<String>,
    viewpoint: Option<String>,
}

fn utf8(arg: &OsString, what: &str) -> Result<String, CliError> {
    arg.to_str().map(str::to_string).ok_or_else(|| CliError::Input(format!("{what} `{}` is not valid UTF-8", arg.to_string_lossy())))
}

fn parse_create(rest: &[OsString]) -> Result<CreateArgs, CliError> {
    let is_flag = |arg: &OsString| arg.to_str().is_some_and(|s| s.starts_with("--"));
    let (mut title, mut entities, mut viewpoint) = (None, Vec::new(), None);
    let mut args = rest.iter().peekable();
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--title") => {
                let value = args.next().ok_or_else(|| usage("`--title` needs a value"))?;
                if title.replace(value).is_some() {
                    return Err(usage("`--title` given twice"));
                }
            }
            Some("--viewpoint") => {
                let value = args.next().ok_or_else(|| usage("`--viewpoint` needs a JSON value"))?;
                if viewpoint.replace(value).is_some() {
                    return Err(usage("`--viewpoint` given twice"));
                }
            }
            Some("--entity") => {
                let before = entities.len();
                while let Some(id) = args.next_if(|next| !is_flag(next)) {
                    entities.push(id);
                }
                if entities.len() == before {
                    return Err(usage("`--entity` needs at least one id"));
                }
            }
            _ => return Err(usage(format!("unexpected argument `{}`", arg.to_string_lossy()))),
        }
    }
    let title = title.ok_or_else(|| usage("`--title` is required"))?;
    if entities.is_empty() {
        return Err(usage("`--entity` is required"));
    }
    Ok(CreateArgs {
        title: utf8(title, "title")?,
        entities: entities.into_iter().map(|id| utf8(id, "entity id")).collect::<Result<_, _>>()?,
        viewpoint: viewpoint.map(|v| utf8(v, "viewpoint")).transpose()?,
    })
}

struct ParsedViewpointSpec {
    camera: Option<Camera>,
    clipping_planes: Vec<ClippingPlane>,
    selection: Vec<String>,
    visibility: Option<(bool, Vec<String>)>,
}

fn parse_vec3_json(v: &serde_json::Value, field: &str) -> Result<[f64; 3], CliError> {
    let arr = v.as_array().ok_or_else(|| CliError::Input(format!("viewpoint `{field}` must be [x,y,z]")))?;
    if arr.len() != 3 {
        return Err(CliError::Input(format!("viewpoint `{field}` must have 3 numbers")));
    }
    let mut out = [0.0; 3];
    for (i, item) in arr.iter().enumerate() {
        out[i] = item
            .as_f64()
            .filter(|x| x.is_finite())
            .ok_or_else(|| CliError::Input(format!("viewpoint `{field}[{i}]` must be a finite number")))?;
    }
    Ok(out)
}

fn norm3(v: [f64; 3]) -> Option<[f64; 3]> {
    let len = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    (len.is_finite() && len > 1e-12).then_some([v[0] / len, v[1] / len, v[2] / len])
}

fn parse_viewpoint_json(raw: &str) -> Result<ParsedViewpointSpec, CliError> {
    let root: serde_json::Value = serde_json::from_str(raw)
        .map_err(|e| CliError::Input(format!("invalid `--viewpoint` JSON: {e}")))?;
    let obj = root
        .as_object()
        .ok_or_else(|| CliError::Input("invalid `--viewpoint` JSON: expected an object".into()))?;

    let aspect_ratio = match obj.get("aspect_ratio") {
        Some(v) => v
            .as_f64()
            .filter(|x| x.is_finite() && *x > 0.0)
            .ok_or_else(|| CliError::Input("viewpoint `aspect_ratio` must be positive".into()))?,
        None => 16.0 / 9.0,
    };

    let camera = if obj.contains_key("eye") || obj.contains_key("view_point") {
        let eye = match obj.get("eye").or_else(|| obj.get("view_point")) {
            Some(v) => parse_vec3_json(v, "eye")?,
            None => return Err(CliError::Input("viewpoint camera needs `eye`".into())),
        };
        let direction = if let Some(tgt_v) = obj.get("target") {
            let tgt = parse_vec3_json(tgt_v, "target")?;
            norm3([tgt[0] - eye[0], tgt[1] - eye[1], tgt[2] - eye[2]])
                .ok_or_else(|| CliError::Input("viewpoint `eye` and `target` must be distinct".into()))?
        } else if let Some(dir_v) = obj.get("direction") {
            let dir = parse_vec3_json(dir_v, "direction")?;
            norm3(dir).ok_or_else(|| CliError::Input("viewpoint `direction` must be non-zero".into()))?
        } else {
            return Err(CliError::Input("viewpoint camera needs `target` or `direction`".into()));
        };
        let up = if let Some(up_v) = obj.get("up") {
            let u = parse_vec3_json(up_v, "up")?;
            let u = norm3(u).ok_or_else(|| CliError::Input("viewpoint `up` must be non-zero".into()))?;
            let dot = u[0] * direction[0] + u[1] * direction[1] + u[2] * direction[2];
            norm3([u[0] - dot * direction[0], u[1] - dot * direction[1], u[2] - dot * direction[2]])
                .ok_or_else(|| CliError::Input("viewpoint `up` must not be parallel to view direction".into()))?
        } else {
            let ref_up = if direction[2].abs() > 0.99 { [0.0, 1.0, 0.0] } else { [0.0, 0.0, 1.0] };
            let dot = ref_up[0] * direction[0] + ref_up[1] * direction[1] + ref_up[2] * direction[2];
            norm3([ref_up[0] - dot * direction[0], ref_up[1] - dot * direction[1], ref_up[2] - dot * direction[2]])
                .unwrap_or([0.0, 0.0, 1.0])
        };
        let fov_opt = obj.get("fov").or_else(|| obj.get("field_of_view"));
        let ortho_opt = obj.get("ortho").or_else(|| obj.get("view_to_world_scale"));
        if fov_opt.is_some() && ortho_opt.is_some() {
            return Err(CliError::Input("viewpoint cannot specify both `fov` and `ortho`".into()));
        }
        let projection = if let Some(ov) = ortho_opt {
            let scale = ov
                .as_f64()
                .filter(|x| x.is_finite() && *x > 0.0)
                .ok_or_else(|| CliError::Input("viewpoint `ortho` must be positive".into()))?;
            Projection::Orthogonal { view_to_world_scale: scale }
        } else {
            let fov = match fov_opt {
                Some(fv) => fv
                    .as_f64()
                    .filter(|x| x.is_finite() && *x > 0.0 && *x < 180.0)
                    .ok_or_else(|| CliError::Input("viewpoint `fov` must be in (0, 180)".into()))?,
                None => 60.0,
            };
            Projection::Perspective { field_of_view: fov }
        };
        let cam = Camera { projection, view_point: eye, direction, up, aspect_ratio };
        if !cam.is_valid() {
            return Err(CliError::Input("viewpoint camera is invalid".into()));
        }
        Some(cam)
    } else {
        None
    };

    let mut clipping_planes = Vec::new();
    if let Some(sb_v) = obj.get("section_box") {
        let arr = sb_v
            .as_array()
            .ok_or_else(|| CliError::Input("viewpoint `section_box` must be [x0,y0,z0,x1,y1,z1]".into()))?;
        if arr.len() != 6 {
            return Err(CliError::Input("viewpoint `section_box` must have 6 numbers".into()));
        }
        let mut b = [0.0; 6];
        for (i, item) in arr.iter().enumerate() {
            b[i] = item
                .as_f64()
                .filter(|x| x.is_finite())
                .ok_or_else(|| CliError::Input(format!("viewpoint `section_box[{i}]` must be finite")))?;
        }
        if !(b[0] < b[3] && b[1] < b[4] && b[2] < b[5]) {
            return Err(CliError::Input("viewpoint `section_box` must satisfy min < max on all axes".into()));
        }
        clipping_planes.extend(ClippingPlane::from_section_box(b));
    }
    if let Some(cp_v) = obj.get("clipping_planes") {
        let arr = cp_v
            .as_array()
            .ok_or_else(|| CliError::Input("viewpoint `clipping_planes` must be an array".into()))?;
        for (i, item) in arr.iter().enumerate() {
            let po = item
                .as_object()
                .ok_or_else(|| CliError::Input(format!("viewpoint `clipping_planes[{i}]` must be an object")))?;
            let loc = parse_vec3_json(
                po.get("location").ok_or_else(|| CliError::Input(format!("viewpoint `clipping_planes[{i}]` missing `location`")))?,
                "clipping_planes.location",
            )?;
            let dir = parse_vec3_json(
                po.get("direction").ok_or_else(|| CliError::Input(format!("viewpoint `clipping_planes[{i}]` missing `direction`")))?,
                "clipping_planes.direction",
            )?;
            let plane = ClippingPlane { location: loc, direction: dir };
            if !plane.is_valid() {
                return Err(CliError::Input(format!("viewpoint `clipping_planes[{i}]` direction must be non-zero")));
            }
            clipping_planes.push(plane);
        }
    }

    let selection = match obj.get("selection") {
        Some(v) => {
            let arr = v.as_array().ok_or_else(|| CliError::Input("viewpoint `selection` must be an array of ids".into()))?;
            arr.iter()
                .map(|item| item.as_str().map(str::to_string).ok_or_else(|| CliError::Input("viewpoint `selection` entries must be strings".into())))
                .collect::<Result<Vec<_>, _>>()?
        }
        None => Vec::new(),
    };

    let visibility = match obj.get("visibility") {
        Some(v) => {
            let vo = v.as_object().ok_or_else(|| CliError::Input("viewpoint `visibility` must be an object".into()))?;
            let default_visibility = vo
                .get("default_visibility")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(true);
            let exceptions = match vo.get("exceptions") {
                Some(ev) => {
                    let arr = ev.as_array().ok_or_else(|| CliError::Input("viewpoint `visibility.exceptions` must be an array".into()))?;
                    arr.iter()
                        .map(|item| item.as_str().map(str::to_string).ok_or_else(|| CliError::Input("viewpoint `visibility.exceptions` entries must be strings".into())))
                        .collect::<Result<Vec<_>, _>>()?
                }
                None => Vec::new(),
            };
            Some((default_visibility, exceptions))
        }
        None => None,
    };

    Ok(ParsedViewpointSpec { camera, clipping_planes, selection, visibility })
}

/// `bim bcf <dir> create --title <t> --entity <id> [<id>…] [--viewpoint <json>]`.
fn create(dir: &Path, rest: &[OsString], out: &mut dyn Write) -> Outcome {
    let args = parse_create(rest)?;
    if is_blank(&args.title) {
        return Err(CliError::Input("the title must not be blank".to_string()));
    }
    if sanitize(&args.title) != args.title {
        return Err(CliError::Input("the title contains characters that XML cannot represent".to_string()));
    }
    let vp_spec = args.viewpoint.as_deref().map(parse_viewpoint_json).transpose()?;
    let project = Project::open(dir)?;
    let mut ids: Vec<EntityId> = Vec::new();
    let mut seen_ids: HashSet<EntityId> = HashSet::new();
    for name in &args.entities {
        let id = resolve_id(name);
        if project.doc.get(id).is_none() {
            return Err(CliError::Input(format!("entity `{name}` not found")));
        }
        if seen_ids.insert(id) {
            ids.push(id);
        }
    }
    let (camera_opt, clipping_planes, visibility) = match vp_spec {
        Some(spec) => {
            for name in &spec.selection {
                let id = resolve_id(name);
                if project.doc.get(id).is_none() {
                    return Err(CliError::Input(format!("viewpoint selection entity `{name}` not found")));
                }
                if seen_ids.insert(id) {
                    ids.push(id);
                }
            }
            let vis = match spec.visibility {
                Some((default_visibility, exc_names)) => {
                    let mut exceptions = Vec::new();
                    let mut seen_exc = HashSet::new();
                    for name in exc_names {
                        let id = resolve_id(&name);
                        if project.doc.get(id).is_none() {
                            return Err(CliError::Input(format!("viewpoint visibility entity `{name}` not found")));
                        }
                        if seen_exc.insert(id) {
                            exceptions.push(mirror::component_guid(id));
                        }
                    }
                    Some(Visibility { default_visibility, exceptions })
                }
                None => None,
            };
            (spec.camera, spec.clipping_planes, vis)
        }
        None => (None, Vec::new(), None),
    };

    let topic_guid = (0..8)
        .map(|_| guid::new_guid())
        .find(|candidate| project.doc.get(EntityId::derive(candidate)).is_none())
        .ok_or_else(|| CliError::Internal("could not draw an unused topic Guid".to_string()))?;
    let camera = camera_opt.unwrap_or_else(|| frame(&project, &ids));
    let topic = Topic {
        guid: topic_guid,
        title: args.title,
        topic_type: "Issue".to_string(),
        status: "Open".to_string(),
        creation_date: datetime::now_utc(),
        creation_author: author(),
        description: None,
        labels: Vec::new(),
        comments: Vec::new(),
        viewpoints: vec![Viewpoint {
            guid: guid::new_guid(),
            components: ids.iter().map(|&id| mirror::component_guid(id)).collect(),
            camera: Some(camera),
            clipping_planes,
            visibility,
            snapshot: None,
            snapshot_name: None,
        }],
    };
    let props = mirror::issue_props(&topic, &[ids]);
    project.kinds.check_create(mirror::ISSUE, &[]).map_err(|e| CliError::Input(e.to_string()))?;
    let ops = issue_ops(&project, &topic.guid, props, None);
    let mut after = project.doc.clone();
    apply_all(&mut after, &ops)?;
    project.apply_ops(&ops, &after)?;
    writeln!(out, "{}", topic.guid).map_err(|e| CliError::Input(format!("cannot write to standard output: {e}")))?;
    Ok(0)
}

/// The topic author: the user's login name, else `bim`.
fn author() -> String {
    ["USER", "LOGNAME", "USERNAME"]
        .iter()
        .filter_map(|name| std::env::var(name).ok())
        .map(|name| sanitize(name.trim()))
        .find(|name| !is_blank(name))
        .unwrap_or_else(|| "bim".to_string())
}

/// A camera that frames the geometry of `ids`, or the default view when none of them has any (or
/// the geometry cannot be compiled: a viewpoint is worth having even then).
fn frame(project: &Project, ids: &[EntityId]) -> Camera {
    let bounds = panic::catch_unwind(AssertUnwindSafe(|| {
        let model = Model::compile_with_kinds(&project.doc, &project.kinds);
        let mut bounds: Option<([f64; 3], [f64; 3])> = None;
        for &id in ids {
            let Some((lo, hi)) = model.element(id).and_then(|element| element.mesh.bounds()) else { continue };
            let (lo, hi) = ([lo.x, lo.y, lo.z], [hi.x, hi.y, hi.z]);
            bounds = Some(match bounds {
                None => (lo, hi),
                Some((min, max)) => (
                    [min[0].min(lo[0]), min[1].min(lo[1]), min[2].min(lo[2])],
                    [max[0].max(hi[0]), max[1].max(hi[1]), max[2].max(hi[2])],
                ),
            });
        }
        bounds
    }));
    match bounds {
        Ok(Some((min, max))) => Camera::fit(min, max),
        _ => Camera::default_view(),
    }
}

/// `bim bcf <dir> export <file>`.
fn export(dir: &Path, file: &Path) -> Outcome {
    let project = Project::open(dir)?;
    let now = datetime::now_utc();
    let live = |id: EntityId| project.doc.get(id).is_some();
    let mut seen: HashSet<String> = HashSet::new();
    let mut topics: Vec<Topic> = Vec::new();
    for entity in project.doc.entities().filter(|entity| entity.kind == mirror::ISSUE) {
        let mut topic = mirror::topic_from_issue(entity, &project.name(entity.id), &live, &now);
        if seen.insert(topic.guid.clone()) {
            for (idx, vp) in topic.viewpoints.iter_mut().enumerate() {
                if let Some(png) = render_snapshot(&project, vp) {
                    vp.snapshot_name = Some(if idx == 0 {
                        "snapshot.png".to_string()
                    } else {
                        format!("snapshot_{}.png", idx + 1)
                    });
                    vp.snapshot = Some(png);
                }
            }
            topics.push(topic);
        }
    }
    let bytes = bim_bcf::write_bcfzip(&topics).map_err(|e| bcf_error(file, e))?;
    write_atomically(file, &bytes)?;
    Ok(0)
}

/// Renders a PNG snapshot for `vp` using `bim-render` (`GpuRenderer`). Returns `None` with a
/// stderr warning only when no Vulkan/GPU adapter is available in a headless environment.
fn render_snapshot(project: &Project, vp: &Viewpoint) -> Option<Vec<u8>> {
    let cam = vp.camera.filter(Camera::is_valid).unwrap_or_else(Camera::default_view);
    let eye = cam.view_point;
    let target = [
        eye[0] + cam.direction[0] * 10.0,
        eye[1] + cam.direction[1] * 10.0,
        eye[2] + cam.direction[2] * 10.0,
    ];
    let (fov, ortho_height) = match cam.projection {
        Projection::Perspective { field_of_view } => (field_of_view, None),
        Projection::Orthogonal { view_to_world_scale } => (60.0, Some(view_to_world_scale.max(0.1))),
    };
    let height = 360u32;
    let width = ((height as f64) * cam.aspect_ratio).round().clamp(64.0, 1280.0) as u32;
    let section_box = ClippingPlane::section_box_from_planes(&vp.clipping_planes);
    let hidden: Option<HashSet<EntityId>> = vp.visibility.as_ref().map(|vis| {
        let exc: HashSet<EntityId> = vis.exceptions.iter().filter_map(|g| mirror::resolve_component(g)).collect();
        if vis.default_visibility {
            exc
        } else {
            project
                .doc
                .entities()
                .map(|e| e.id)
                .filter(|id| !exc.contains(id))
                .collect()
        }
    });
    match crate::render::render_viewpoint_png(
        project,
        eye,
        target,
        cam.up,
        fov,
        ortho_height,
        width,
        height,
        section_box,
        hidden.as_ref(),
    ) {
        Ok(png) => Some(png),
        Err(e) => {
            eprintln!("bim: warning: BCF snapshot render skipped ({e})");
            None
        }
    }
}

/// `bim bcf <dir> import <file>`.
fn import(dir: &Path, file: &Path) -> Outcome {
    let project = Project::open(dir)?;
    let bytes = fs::read(file).map_err(|e| CliError::Input(format!("{}: {e}", file.display())))?;
    let topics = bim_bcf::read_bcfzip(&bytes).map_err(|e| bcf_error(file, e))?;
    let live = |id: EntityId| project.doc.get(id).is_some();
    let mut ops: Vec<LineOp> = Vec::new();
    let mut after = project.doc.clone();
    for topic in &topics {
        let components = mirror::resolve_components(topic, &live).map_err(|e| bcf_error(file, e))?;
        let existing = match after.get(resolve_id(&topic.guid)) {
            Some(entity) if entity.kind == mirror::ISSUE => Some(entity.clone()),
            Some(entity) => {
                return Err(CliError::Input(format!(
                    "{}: topic {} cannot be imported: that name is already a {}, not an Issue",
                    file.display(),
                    topic.guid,
                    entity.kind
                )))
            }
            None => None,
        };
        if existing.is_none() {
            project.kinds.check_create(mirror::ISSUE, &[]).map_err(|e| CliError::Input(e.to_string()))?;
        }
        let topic_ops = issue_ops(&project, &topic.guid, mirror::issue_props(topic, &components), existing.as_ref());
        apply_all(&mut after, &topic_ops)?;
        ops.extend(topic_ops);
    }
    project.apply_ops(&ops, &after)?;
    Ok(0)
}

/// The ops that make the Issue named `seed` hold `props`: a create (when it does not exist yet)
/// and one set per prop whose value differs from the entity's current one.
fn issue_ops(project: &Project, seed: &str, props: Vec<(String, Value)>, existing: Option<&Entity>) -> Vec<LineOp> {
    let mut ops = Vec::new();
    if existing.is_none() {
        ops.push(LineOp::Create { seed: seed.to_string(), kind: mirror::ISSUE.to_string() });
    }
    for (key, value) in props {
        if existing.and_then(|entity| entity.props.get(&key)) == Some(&value) {
            continue;
        }
        ops.push(LineOp::Set { seed: seed.to_string(), key, value: line_value(project, &value) });
    }
    ops
}

/// The op form of a document value; a Ref names its target as the project knows it.
fn line_value(project: &Project, value: &Value) -> LineValue {
    match value {
        Value::Num(x) => LineValue::Num(*x),
        Value::Text(s) => LineValue::Text(s.clone()),
        Value::Bool(b) => LineValue::Bool(*b),
        Value::Ref(id) => LineValue::Ref(ref_name(project, *id)),
        Value::List(items) => LineValue::List(items.iter().map(|item| line_value(project, item)).collect()),
    }
}

/// The name a Ref to `id` is written with in the journal: the entity's own name, unless that does
/// not stand for `id` (then its ULID form, which always does).
fn ref_name(project: &Project, id: EntityId) -> String {
    let name = project.name(id);
    if resolve_id(&name) == id {
        name
    } else {
        id.to_ulid_string()
    }
}

/// Applies `ops` to `doc` (a scratch copy), or gives the input error of the first op the document
/// refuses.
fn apply_all(doc: &mut Document, ops: &[LineOp]) -> Result<(), CliError> {
    for op in ops {
        op.apply_to(doc).map_err(|e| CliError::Input(op.describe_error(&e)))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    fn run(args: &[&str]) -> (u8, String, String) {
        let args: Vec<OsString> = args.iter().map(OsString::from).collect();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = crate::run(&args, &mut out, &mut err);
        (code, String::from_utf8(out).unwrap(), String::from_utf8(err).unwrap())
    }

    const MODEL: &str = r#"{"schema":4,"ops":[
      {"op":"create","id":"L0","kind":"Level","props":{"elevation":0}},
      {"op":"create","id":"MC","kind":"Material","props":{"name":"Concrete"}},
      {"op":"create","id":"WT","kind":"WallType","props":{"layer_thickness":[0.2],"layer_material":[{"ref":"MC"}],"layer_role":["core"]}},
      {"op":"create","id":"W1","kind":"Wall","props":{"level":{"ref":"L0"},"type":{"ref":"WT"},"x1":0,"y1":0,"x2":5,"y2":0,"height":3}},
      {"op":"create","id":"W2","kind":"Wall","props":{"level":{"ref":"L0"},"type":{"ref":"WT"},"x1":5,"y1":0,"x2":5,"y2":4,"height":3}},
      {"op":"create","id":"01ARZ3NDEKTSV4RRFFQ69G5FAV","kind":"Level","props":{"elevation":3}}
    ]}"#;

    /// A project directory `name` holding `MODEL`, and the directory's journal path.
    fn project(tmp: &TempDir, name: &str) -> String {
        let dir = tmp.path().join(name).to_str().unwrap().to_string();
        assert_eq!(run(&["init", &dir]).0, 0);
        let ops = tmp.path().join(format!("{name}.json"));
        std::fs::write(&ops, MODEL).unwrap();
        assert_eq!(run(&["apply", &dir, ops.to_str().unwrap()]).0, 0);
        dir
    }

    fn journal(dir: &str) -> Vec<u8> {
        std::fs::read(Path::new(dir).join("doc.oplog")).unwrap()
    }

    fn create_topic(dir: &str, title: &str, entities: &[&str]) -> String {
        let mut args = vec!["bcf", dir, "create", "--title", title, "--entity"];
        args.extend(entities);
        let (code, out, err) = run(&args);
        assert_eq!(code, 0, "{err}");
        assert_eq!(out.lines().count(), 1, "{out:?}");
        let guid = out.trim_end().to_string();
        assert!(guid::is_guid(&guid), "{guid}");
        guid
    }

    fn show(dir: &str, guid: &str) -> String {
        let (code, out, err) = run(&["show", dir, guid, "--json"]);
        assert_eq!(code, 0, "{err}");
        out
    }

    #[test]
    fn create_mirrors_a_topic_as_an_issue() {
        let tmp = TempDir::new();
        let dir = project(&tmp, "p");
        let g1 = create_topic(&dir, "Crack above door", &["W1"]);
        let g2 = create_topic(&dir, "Wall \"W2\" <&> – prüfen", &["W2", "01ARZ3NDEKTSV4RRFFQ69G5FAV", "W2"]);
        assert_ne!(g1, g2);
        let first = show(&dir, &g1);
        assert!(first.starts_with(&format!("{{\"id\":\"{g1}\",\"kind\":\"Issue\",\"props\":{{")), "{first}");
        assert!(first.contains("\"title\":\"Crack above door\"") && first.contains("\"status\":\"Open\""), "{first}");
        assert!(first.contains("\"entities\":[{\"ref\":\"W1\"}]"), "{first}");
        let second = show(&dir, &g2);
        assert!(second.contains("\"entities\":[{\"ref\":\"W2\"},{\"ref\":\"01ARZ3NDEKTSV4RRFFQ69G5FAV\"}]"), "duplicates collapse: {second}");
        assert!(second.contains("\"title\":\"Wall \\\"W2\\\" <&> – prüfen\""), "{second}");
        // The journal replays: a fresh process (every command here) sees the Issue and no dangling ref.
        assert_eq!(run(&["validate", &dir]).0, 0);
    }

    #[test]
    fn export_then_import_into_another_project_keeps_the_issues() {
        let tmp = TempDir::new();
        let (a, b) = (project(&tmp, "a"), project(&tmp, "b"));
        create_topic(&a, "Crack above door", &["W1"]);
        create_topic(&a, "Two", &["W1", "W2"]);
        let file = tmp.path().join("a.bcfzip");
        let file = file.to_str().unwrap();
        let exported_from = journal(&a);
        let (code, out, err) = run(&["bcf", &a, "export", file]);
        assert_eq!((code, out.as_str()), (0, ""), "{err}");
        assert_eq!(journal(&a), exported_from, "export does not change the project");
        let before = journal(&b);
        assert_eq!(run(&["bcf", &b, "import", file]).0, 0);
        assert_ne!(journal(&b), before);
        // Same document in the Issues' props: the hashes of the two projects agree.
        let (code, out, _) = run(&["diff", &a, &b]);
        assert_eq!((code, out.as_str()), (0, "same\n"));
        // Importing the same file again applies nothing.
        let journal_after_first = journal(&b);
        assert_eq!(run(&["bcf", &b, "import", file]).0, 0);
        assert_eq!(journal(&b), journal_after_first);
        // And exporting again gives the same archive.
        let again = tmp.path().join("b.bcfzip");
        assert_eq!(run(&["bcf", &b, "export", again.to_str().unwrap()]).0, 0);
        assert_eq!(std::fs::read(file).unwrap(), std::fs::read(&again).unwrap());
    }

    #[test]
    fn import_updates_a_topic_that_is_already_there() {
        let tmp = TempDir::new();
        let (a, b) = (project(&tmp, "a"), project(&tmp, "b"));
        let g = create_topic(&a, "Original", &["W1"]);
        let file = tmp.path().join("a.bcfzip");
        let file = file.to_str().unwrap();
        assert_eq!(run(&["bcf", &a, "export", file]).0, 0);
        assert_eq!(run(&["bcf", &b, "import", file]).0, 0);
        // Someone edits the title in b and closes the topic; re-importing a's version restores it.
        let edit = tmp.path().join("edit.ops");
        std::fs::write(&edit, format!("set {g} status text Closed\nset {g} bcf_description text late\n")).unwrap();
        assert_eq!(run(&["apply", &b, edit.to_str().unwrap()]).0, 0);
        assert!(show(&b, &g).contains("\"status\":\"Closed\""));
        assert_eq!(run(&["bcf", &b, "import", file]).0, 0);
        let restored = show(&b, &g);
        assert!(restored.contains("\"status\":\"Open\"") && restored.contains("\"bcf_description\":\"\""), "{restored}");
        assert_eq!(run(&["diff", &a, &b]).1, "same\n");
    }

    #[test]
    fn an_issue_made_by_apply_exports_as_a_topic() {
        let tmp = TempDir::new();
        let dir = project(&tmp, "p");
        let ops = tmp.path().join("issue.json");
        std::fs::write(&ops, r#"{"schema":4,"ops":[{"op":"create","id":"I1","kind":"Issue","props":{"title":"From apply","status":"Closed","entities":[{"ref":"W1"}]}}]}"#).unwrap();
        assert_eq!(run(&["apply", &dir, ops.to_str().unwrap()]).0, 0);
        let file = tmp.path().join("i.bcfzip");
        assert_eq!(run(&["bcf", &dir, "export", file.to_str().unwrap()]).0, 0);
        let topics = bim_bcf::read_bcfzip(&std::fs::read(&file).unwrap()).unwrap();
        assert_eq!(topics.len(), 1);
        assert_eq!((topics[0].title.as_str(), topics[0].status.as_str()), ("From apply", "Closed"));
        assert_eq!(topics[0].viewpoints.len(), 1);
        assert_eq!(topics[0].viewpoints[0].components, vec![mirror::component_guid(EntityId::derive("W1"))]);
    }

    #[test]
    fn rejected_commands_exit_2_and_change_nothing() {
        let tmp = TempDir::new();
        let dir = project(&tmp, "p");
        create_topic(&dir, "Crack", &["W1"]);
        let good = tmp.path().join("good.bcfzip");
        assert_eq!(run(&["bcf", &dir, "export", good.to_str().unwrap()]).0, 0);
        let other = project(&tmp, "other");
        let before = (journal(&dir), journal(&other));
        let not_zip = tmp.path().join("bad.bcfzip");
        std::fs::write(&not_zip, "not a zip").unwrap();
        let missing_component = {
            // The same archive imported into a project that lacks the entities of its viewpoints.
            let bare = tmp.path().join("bare").to_str().unwrap().to_string();
            assert_eq!(run(&["init", &bare]).0, 0);
            bare
        };
        let missing_before = journal(&missing_component);
        let (g, p) = (good.to_str().unwrap(), not_zip.to_str().unwrap());
        for args in [
            vec!["bcf", &dir, "import", p],
            vec!["bcf", &dir, "import", "/nonexistent/x.bcfzip"],
            vec!["bcf", &missing_component, "import", g],
            vec!["bcf", &dir, "create", "--title", "x", "--entity", "no-such-entity"],
            vec!["bcf", &dir, "create", "--title", "x", "--entity", "W1", "no-such-entity"],
            vec!["bcf", &dir, "create", "--title", "  ", "--entity", "W1"],
            vec!["bcf", &dir, "create", "--title", "a\u{1}b", "--entity", "W1"],
            vec!["bcf", "/nonexistent/project", "export", "/tmp/x.bcfzip"],
            vec!["bcf", &dir, "export", "/nonexistent/dir/x.bcfzip"],
        ] {
            let (code, out, err) = run(&args);
            assert_eq!((code, out.as_str()), (2, ""), "{args:?}: {err}");
            assert!(err.starts_with("bim: "), "{err}");
        }
        assert_eq!((journal(&dir), journal(&other)), before);
        assert_eq!(journal(&missing_component), missing_before);
        let (_, _, err) = run(&["bcf", &missing_component, "import", g]);
        assert!(err.contains("is not an entity of this project"), "{err}");
    }

    #[test]
    fn a_failing_topic_leaves_every_topic_unapplied() {
        let tmp = TempDir::new();
        let (a, partial) = (project(&tmp, "a"), tmp.path().join("partial").to_str().unwrap().to_string());
        create_topic(&a, "needs W1", &["W1"]);
        create_topic(&a, "needs W2", &["W2"]);
        create_topic(&a, "needs both", &["W1", "W2"]);
        let file = tmp.path().join("a.bcfzip");
        assert_eq!(run(&["bcf", &a, "export", file.to_str().unwrap()]).0, 0);
        // `partial` has W1 but not W2: whichever topics come first, none may be applied.
        assert_eq!(run(&["init", &partial]).0, 0);
        let ops = tmp.path().join("partial.ops");
        std::fs::write(&ops, "create L0 Level\ncreate W1 Wall\n").unwrap();
        assert_eq!(run(&["apply", &partial, ops.to_str().unwrap()]).0, 0);
        let before = journal(&partial);
        let (code, out, err) = run(&["bcf", &partial, "import", file.to_str().unwrap()]);
        assert_eq!((code, out.as_str()), (2, ""), "{err}");
        assert!(err.contains("is not an entity of this project"), "{err}");
        assert_eq!(journal(&partial), before);
        assert_eq!(run(&["hash", &partial]).1.trim().len(), 16);
    }

    #[test]
    fn usage_errors() {
        let tmp = TempDir::new();
        let dir = project(&tmp, "p");
        let before = journal(&dir);
        for args in [
            vec!["bcf"],
            vec!["bcf", &dir],
            vec!["bcf", &dir, "frobnicate"],
            vec!["bcf", &dir, "create"],
            vec!["bcf", &dir, "create", "--title", "t"],
            vec!["bcf", &dir, "create", "--entity", "W1"],
            vec!["bcf", &dir, "create", "--title", "--entity", "W1"],
            vec!["bcf", &dir, "create", "--title", "t", "--entity"],
            vec!["bcf", &dir, "create", "--title", "t", "--entity", "--title", "u"],
            vec!["bcf", &dir, "create", "--title", "t", "--title", "u", "--entity", "W1"],
            vec!["bcf", &dir, "create", "stray", "--title", "t", "--entity", "W1"],
            vec!["bcf", &dir, "create", "--title", "t", "stray", "--entity", "W1"],
            vec!["bcf", &dir, "create", "--title", "t", "--entity", "W1", "--bogus"],
            vec!["bcf", &dir, "create", "t", "W1"],
            vec!["bcf", &dir, "export"],
            vec!["bcf", &dir, "export", "a", "b"],
            vec!["bcf", &dir, "import"],
            vec!["bcf", &dir, "import", "a", "b"],
        ] {
            let (code, out, err) = run(&args);
            assert_eq!((code, out.as_str()), (2, ""), "{args:?}: {err}");
            assert!(err.starts_with("bim: ") && err.contains("usage:"), "{args:?}: {err}");
        }
        assert_eq!(journal(&dir), before);
    }

    #[test]
    fn create_accepts_its_arguments_in_either_order_and_repeated() {
        let tmp = TempDir::new();
        let dir = project(&tmp, "p");
        let g = create_topic_raw(&dir, &["--entity", "W1", "--title", "t", "--entity", "W2"]);
        let shown = show(&dir, &g);
        assert!(shown.contains("\"entities\":[{\"ref\":\"W1\"},{\"ref\":\"W2\"}]"), "{shown}");
    }

    fn create_topic_raw(dir: &str, rest: &[&str]) -> String {
        let mut args = vec!["bcf", dir, "create"];
        args.extend(rest);
        let (code, out, err) = run(&args);
        assert_eq!(code, 0, "{err}");
        out.trim_end().to_string()
    }

    #[test]
    fn an_import_that_names_a_non_issue_entity_is_refused() {
        let tmp = TempDir::new();
        let (a, b) = (project(&tmp, "a"), project(&tmp, "b"));
        let g = create_topic(&a, "t", &["W1"]);
        let file = tmp.path().join("a.bcfzip");
        assert_eq!(run(&["bcf", &a, "export", file.to_str().unwrap()]).0, 0);
        let squat = tmp.path().join("squat.ops");
        std::fs::write(&squat, format!("create {g} Level\n")).unwrap();
        assert_eq!(run(&["apply", &b, squat.to_str().unwrap()]).0, 0);
        let before = journal(&b);
        let (code, _, err) = run(&["bcf", &b, "import", file.to_str().unwrap()]);
        assert_eq!(code, 2, "{err}");
        assert!(err.contains("not an Issue"), "{err}");
        assert_eq!(journal(&b), before);
    }

    #[test]
    fn an_empty_project_exports_an_archive_with_no_topics_and_imports_it() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("e").to_str().unwrap().to_string();
        assert_eq!(run(&["init", &dir]).0, 0);
        let file = tmp.path().join("e.bcfzip");
        assert_eq!(run(&["bcf", &dir, "export", file.to_str().unwrap()]).0, 0);
        assert_eq!(bim_bcf::read_bcfzip(&std::fs::read(&file).unwrap()).unwrap(), Vec::new());
        let before = journal(&dir);
        assert_eq!(run(&["bcf", &dir, "import", file.to_str().unwrap()]).0, 0);
        assert_eq!(journal(&dir), before);
    }

    #[test]
    fn the_camera_frames_the_entities_with_geometry() {
        let tmp = TempDir::new();
        let dir = project(&tmp, "p");
        let g = create_topic(&dir, "t", &["W1"]);
        let file = tmp.path().join("p.bcfzip");
        assert_eq!(run(&["bcf", &dir, "export", file.to_str().unwrap()]).0, 0);
        let topics = bim_bcf::read_bcfzip(&std::fs::read(&file).unwrap()).unwrap();
        let camera = topics[0].viewpoints[0].camera.unwrap();
        assert!(camera.is_valid());
        assert_ne!(camera, Camera::default_view(), "W1 has geometry, so the view is fitted to it");
        // An entity without geometry gets the default view.
        let g2 = create_topic(&dir, "level only", &["L0"]);
        assert_ne!(g, g2);
        assert_eq!(run(&["bcf", &dir, "export", file.to_str().unwrap()]).0, 0);
        let topics = bim_bcf::read_bcfzip(&std::fs::read(&file).unwrap()).unwrap();
        let level_topic = topics.iter().find(|t| t.guid == g2).unwrap();
        assert_eq!(level_topic.viewpoints[0].camera, Some(Camera::default_view()));
    }

    #[test]
    fn viewpoint_flag_round_trips_camera_section_box_visibility_and_snapshot() {
        let tmp = TempDir::new();
        let dir = project(&tmp, "vp");
        let vp_json = r#"{"eye":[8,-8,6],"target":[2.5,0,1.5],"fov":50,"section_box":[-1,-1,-1,6,5,4],"selection":["W2"],"visibility":{"default_visibility":false,"exceptions":["W1"]}}"#;
        let (code, out, err) = run(&["bcf", &dir, "create", "--title", "Section view", "--entity", "W1", "--viewpoint", vp_json]);
        assert_eq!(code, 0, "{err}");
        let g = out.trim();
        let file = tmp.path().join("vp.bcfzip");
        let (code, _, err) = run(&["bcf", &dir, "export", file.to_str().unwrap()]);
        assert_eq!(code, 0, "{err}");
        let raw = std::fs::read(&file).unwrap();
        let topics = bim_bcf::read_bcfzip(&raw).unwrap();
        let topic = topics.iter().find(|t| t.guid == g).unwrap();
        let vp = &topic.viewpoints[0];
        let cam = vp.camera.unwrap();
        assert_eq!(cam.view_point, [8.0, -8.0, 6.0]);
        assert_eq!(cam.projection, Projection::Perspective { field_of_view: 50.0 });
        assert_eq!(vp.clipping_planes.len(), 6);
        assert_eq!(vp.components.len(), 2);
        let vis = vp.visibility.as_ref().unwrap();
        assert!(!vis.default_visibility);
        assert_eq!(vis.exceptions, vec![mirror::component_guid(EntityId::derive("W1"))]);
        if let Some(snap) = &vp.snapshot {
            assert!(snap.starts_with(b"\x89PNG\r\n\x1a\n"));
            assert_eq!(vp.snapshot_name.as_deref(), Some("snapshot.png"));
        }
        // Re-import into a second project and verify clipping planes + visibility survive.
        let other = project(&tmp, "vp2");
        assert_eq!(run(&["bcf", &other, "import", file.to_str().unwrap()]).0, 0);
        let (code, _, err) = run(&["diff", &dir, &other]);
        assert_eq!(code, 0, "{err}");
        // Invalid --viewpoint JSON exits 2 without modifying project.
        let before = journal(&dir);
        for bad_vp in ["{bad", r#"{"eye":[0,0,0]}"#, r#"{"eye":[0,0,0],"target":[1,0,0],"fov":200}"#, r#"{"section_box":[5,0,0,1,2,3]}"#, r#"{"visibility":{"default_visibility":true,"exceptions":["MISSING"]}}"#] {
            let (code, _, _) = run(&["bcf", &dir, "create", "--title", "Bad", "--entity", "W1", "--viewpoint", bad_vp]);
            assert_eq!(code, 2, "{bad_vp}");
        }
        assert_eq!(journal(&dir), before);
    }
}
