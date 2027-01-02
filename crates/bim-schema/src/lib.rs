//! `bim-schema`: the kind registry (spec/schema.md, Entity kinds and Extension kinds).
//!
//! A [`KindRegistry`] knows every kind an entity may have:
//!
//! * the **core kinds**, [`CORE_KINDS`]: every row of the spec/schema.md kinds table, the direct-modelling
//!   kinds it delegates to spec/sketch.md, and the kernel-materialized `ConflictDiagnostic` and
//!   `GeometryDiagnostic`. All 55 core kinds carry complete built-in typed schemas (54 strictly closed;
//!   `Product` validates declared props strictly plus an open typed manufacturer extension bag);
//! * the **extension kinds** that trade packages declare in `<dir>/plugins/<package>/trade.json`
//!   (spec/plugins.md, Trade packages): `<package>:<Kind>` with typed props and an optional geometry
//!   template.
//!
//! [`KindRegistry::load`] reads a project's packages and fails with a [`SchemaError::Package`] naming the
//! `trade.json` of the first package (in directory-name order) that is malformed or inconsistent.
//! [`KindRegistry::check_create`] and [`KindRegistry::check_set`] enforce strict typed validation on
//! both core and extension kinds (plus reserved `_` props, which this crate never judges: who may
//! set them is the front end's rule).
//!
//! The registry is not part of the document: installing a package changes no entity and no hash.

#![forbid(unsafe_code)]

mod core;
#[doc(hidden)]
pub mod json;
mod package;
#[cfg(not(target_arch = "wasm32"))]
pub mod signing;

pub use core::{
    check_entity_invariants, check_required_props, core_spec, is_kernel_only, prop_spec, CoreKindSpec, FieldType,
    PropSpec, CORE_SPECS, KERNEL_ONLY_KINDS, MATERIAL_ONLY_PROPS,
};

use std::collections::BTreeMap;
use std::fmt;
use std::path::{Path, PathBuf};

use bim_doc::Value;

/// The canonical trade plugin ABI semver version supported by this host.
pub const ABI_VERSION: &str = "1.0.0";

/// The canonical ABI identifier (spec/plugins.md, Trade packages).
pub const ABI: &str = "openbim:trade@1.0.0";

/// Validates a trade package `abi` declaration (`openbim:trade@<semver-req>`) against
/// [`ABI_VERSION`] (`1.0.0`).
pub fn check_abi(abi: &str) -> Result<(), String> {
    let Some((pkg, req_str)) = abi.split_once('@') else {
        return Err(format!(
            "unsupported abi `{abi}` (expected `openbim:trade@<semver-req>` matching `{ABI_VERSION}`)"
        ));
    };
    if pkg != "openbim:trade" {
        return Err(format!(
            "unsupported abi `{abi}` (expected package `openbim:trade`, matching `{ABI}`)"
        ));
    }
    if req_str.is_empty() || req_str.trim() != req_str {
        return Err(format!("unsupported abi `{abi}`: invalid semver requirement"));
    }
    let req = semver::VersionReq::parse(req_str)
        .map_err(|e| format!("unsupported abi `{abi}`: invalid semver requirement: {e}"))?;
    let host = semver::Version::parse(ABI_VERSION).expect("valid ABI_VERSION");
    if !req.matches(&host) {
        return Err(format!(
            "unsupported abi `{abi}`: incompatible with host ABI `{ABI}`"
        ));
    }
    Ok(())
}

/// Names a trade package may not take: the built-in trades and the shipped pack ids
/// (spec/plugins.md, Trade packages).
pub const RESERVED_PACKAGES: [&str; 10] = [
    "arch",
    "struct",
    "mep",
    "energy",
    "carbon",
    "cost_schedule",
    "ibc",
    "eurocode",
    "uk-regs",
    "accessibility",
];

/// The 55 core kinds, sorted byte-wise: every row of the spec/schema.md kinds table (spec/sketch.md's
/// `Shape`, `ComponentDefinition`, `ComponentInstance`, `Guide` and `Scene` included, plus the
/// kernel-materialized `ConflictDiagnostic` and `GeometryDiagnostic`).
pub const CORE_KINDS: [&str; 55] = [
    "AreaLoad",
    "AssemblyDefinition",
    "AssemblyInstance",
    "Beam",
    "Chimney",
    "Circuit",
    "Column",
    "ComponentDefinition",
    "ComponentInstance",
    "ConflictDiagnostic",
    "Constraint",
    "CurtainWall",
    "DesignOption",
    "DetailMarker",
    "Dimension",
    "Foundation",
    "Furniture",
    "GeometryDiagnostic",
    "GradingPad",
    "Grid",
    "Guide",
    "Issue",
    "Level",
    "LineLoad",
    "LoadCombination",
    "Material",
    "MepSystem",
    "ModelLink",
    "Opening",
    "Panelboard",
    "Phase",
    "Point",
    "PointLoad",
    "Port",
    "Product",
    "Railing",
    "Ramp",
    "Roof",
    "RoofOpening",
    "RoofPlane",
    "Scene",
    "ScheduleTask",
    "SectionMarker",
    "Segment",
    "Shape",
    "Site",
    "Slab",
    "SlabOpening",
    "Space",
    "Stair",
    "StairFlight",
    "StairLanding",
    "Support",
    "Wall",
    "WallType",
];

/// The canonical discipline of a kind (spec/schema.md, "Disciplines and plan representation policy").
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Discipline {
    /// Architecture.
    Arch,
    /// Structure.
    Struct,
    /// Mechanical, electrical and plumbing services.
    Mep,
    /// Site and terrain.
    Site,
    /// Annotation, sketching and coordination kinds.
    Annotation,
}

impl Discipline {
    /// The lower-case name the CLI uses (`arch`, `struct`, `mep`, `site`, `annotation`).
    pub fn name(self) -> &'static str {
        match self {
            Discipline::Arch => "arch",
            Discipline::Struct => "struct",
            Discipline::Mep => "mep",
            Discipline::Site => "site",
            Discipline::Annotation => "annotation",
        }
    }

    /// The discipline named `name`; `None` for any other word.
    pub fn parse(name: &str) -> Option<Discipline> {
        Some(match name {
            "arch" => Discipline::Arch,
            "struct" => Discipline::Struct,
            "mep" => Discipline::Mep,
            "site" => Discipline::Site,
            "annotation" => Discipline::Annotation,
            _ => return None,
        })
    }
}

/// The discipline of `kind`, verbatim from spec/schema.md. An extension kind `<package>:<Kind>` takes
/// the discipline its package is named for (`arch`, `struct`, `mep`, `site`, `annotation`); any other
/// trade package is a building service ([`Discipline::Mep`]). An unknown core name is
/// [`Discipline::Annotation`] (it has no geometry).
pub fn kind_discipline(kind: &str) -> Discipline {
    if let Some((package, _)) = kind.split_once(':') {
        return Discipline::parse(package).unwrap_or(Discipline::Mep);
    }
    match kind {
        "Level" | "WallType" | "Wall" | "Opening" | "Slab" | "SlabOpening" | "CurtainWall" | "Stair" | "StairFlight"
        | "StairLanding" | "Ramp" | "Railing" | "Roof" | "RoofPlane" | "RoofOpening" | "Chimney" | "Furniture"
        | "Product" | "Space" | "Shape" | "ComponentDefinition" | "ComponentInstance" | "AssemblyDefinition"
        | "AssemblyInstance" | "Material" | "Phase" | "DesignOption" => Discipline::Arch,
        "Column" | "Beam" | "Foundation" | "Support" | "PointLoad" | "LineLoad" | "AreaLoad" | "LoadCombination" => {
            Discipline::Struct
        }
        "MepSystem" | "Port" | "Segment" | "Circuit" | "Panelboard" => Discipline::Mep,
        "Site" | "GradingPad" | "ModelLink" => Discipline::Site,
        _ => Discipline::Annotation,
    }
}

/// How a kind appears in a 2D plan (spec/schema.md, "Disciplines and plan representation policy").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PlanRepr {
    /// Section cut polygon + hatch + far-side projection.
    Cut3D,
    /// 3D parts suppressed in plan, replaced by 2D symbology.
    Symbolic2D,
    /// 3D cut/frame geometry combined with a 2D annotation overlay.
    Hybrid,
}

/// The plan representation policy of `kind`: openings (door/window frames + swing/glazing symbols),
/// curtain walls, stairs, flights and railings are [`PlanRepr::Hybrid`]; rooms, furniture/fixtures and
/// every non-buildable kind are [`PlanRepr::Symbolic2D`]; every other buildable kind (walls, columns,
/// slabs, beams, roofs, chimneys, foundations, landings, ramps, segments, shapes, site, grading pads,
/// model links, assembly instances, extension kinds) is [`PlanRepr::Cut3D`].
pub fn kind_plan_repr(kind: &str) -> PlanRepr {
    if kind.contains(':') {
        return PlanRepr::Cut3D;
    }
    match kind {
        "Opening" | "CurtainWall" | "Stair" | "StairFlight" | "Railing" => PlanRepr::Hybrid,
        "Wall" | "Column" | "Beam" | "Slab" | "Foundation" | "StairLanding" | "Ramp" | "Roof" | "RoofPlane"
        | "Chimney" | "Segment" | "Shape" | "ComponentInstance" | "AssemblyInstance" | "Site" | "GradingPad"
        | "ModelLink" => PlanRepr::Cut3D,
        _ => PlanRepr::Symbolic2D,
    }
}

/// The declared type of an extension prop: one of the Values of spec/schema.md.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PropType {
    /// `num`: [`Value::Num`]
    Num,
    /// `text`: [`Value::Text`]
    Text,
    /// `bool`: [`Value::Bool`]
    Bool,
    /// `ref`: [`Value::Ref`]
    Ref,
    /// `list`: [`Value::List`], with any contents
    List,
}

impl PropType {
    /// The name `trade.json` uses for the type.
    pub fn name(self) -> &'static str {
        match self {
            PropType::Num => "num",
            PropType::Text => "text",
            PropType::Bool => "bool",
            PropType::Ref => "ref",
            PropType::List => "list",
        }
    }

    /// The type named `name` in a `trade.json`; `None` for any other word.
    pub fn parse(name: &str) -> Option<PropType> {
        Some(match name {
            "num" => PropType::Num,
            "text" => PropType::Text,
            "bool" => PropType::Bool,
            "ref" => PropType::Ref,
            "list" => PropType::List,
            _ => return None,
        })
    }

    /// The type of `value`: the one prop type that accepts it.
    pub fn of(value: &Value) -> PropType {
        match value {
            Value::Num(_) => PropType::Num,
            Value::Text(_) => PropType::Text,
            Value::Bool(_) => PropType::Bool,
            Value::Ref(_) => PropType::Ref,
            Value::List(_) => PropType::List,
        }
    }
}

/// One coordinate, size or diameter entry of a geometry template: the value of a declared prop of
/// the entity, or a number literal (metres). A solid exists only when every named prop is present.
#[derive(Debug, Clone, PartialEq)]
pub enum Term {
    /// The name of a prop declared by the same kind.
    Prop(String),
    /// A literal.
    Num(f64),
}

/// A geometry template of an extension kind (spec/schema.md, Derived geometry rules).
#[derive(Debug, Clone, PartialEq)]
pub enum Geometry {
    /// An axis-aligned cuboid centred at `centre` with edge lengths `size` along x, y, z.
    Box {
        /// The centre (absolute x, y, z).
        centre: [Term; 3],
        /// The edge lengths along x, y, z.
        size: [Term; 3],
    },
    /// A round pipe meshed like an MEP segment, from `from` to `to`, of the given `diameter`.
    Segment {
        /// The start point.
        from: [Term; 3],
        /// The end point.
        to: [Term; 3],
        /// The outer diameter.
        diameter: Term,
    },
}

/// A kind of entity.
#[derive(Debug, Clone, PartialEq)]
pub struct KindDef {
    /// The kind's name: `Wall`, or `fire:Sprinkler` for an extension kind.
    pub name: String,
    /// The package that declares it; `None` for a core kind.
    pub package: Option<String>,
    /// The declared props and their coarse types. For a core kind, populated from [`core_spec`].
    pub props: BTreeMap<String, PropType>,
    /// The solid the kind's entities have; `None` when it has none (always, for a core kind).
    pub geometry: Option<Geometry>,
}

/// A loaded trade package, as `bim plugin list` reports it.
#[derive(Debug, Clone, PartialEq)]
pub struct PackageInfo {
    /// The package name, equal to its directory name under `plugins/`.
    pub name: String,
    /// The package's own version, as declared.
    pub version: String,
    /// The ABI declaration as written (validated as a semver range matching [`ABI_VERSION`]).
    pub abi: String,
    /// Whether the package carries a verified Ed25519 manifest (and `.wasm` SHA-256) signature.
    pub signed: bool,
    /// The component file named by `engine`, relative to the package directory; `None` if undeclared.
    /// Whether the file exists matters only when the engine is invoked (or when signed).
    pub engine: Option<String>,
    /// The kinds the package declares, sorted.
    pub kinds: Vec<String>,
}

/// Every kind a project may use: the core kinds plus those of its trade packages.
#[derive(Debug, Clone)]
pub struct KindRegistry {
    kinds: BTreeMap<String, KindDef>,
    packages: Vec<PackageInfo>,
}

impl KindRegistry {
    /// The core kinds only ([`CORE_KINDS`]), with declared prop types from [`CORE_SPECS`].
    pub fn core() -> KindRegistry {
        let kinds = CORE_KINDS
            .iter()
            .map(|&name| {
                let mut props = BTreeMap::new();
                if let Some(spec) = core::core_spec(name) {
                    for ps in spec.props {
                        props.insert(ps.name.to_string(), ps.field.prop_type());
                    }
                }
                let def = KindDef { name: name.to_string(), package: None, props, geometry: None };
                (name.to_string(), def)
            })
            .collect();
        KindRegistry { kinds, packages: Vec::new() }
    }

    /// The core kinds plus the kinds of every package in `<dir>/plugins/*/trade.json`.
    ///
    /// A project without a `plugins` directory has no packages. Every package directory is read: the
    /// first defect (in directory-name order) fails the whole load with a [`SchemaError::Package`]
    /// naming that directory's `trade.json`, so a valid package never hides a broken one.
    pub fn load(dir: &Path) -> Result<KindRegistry, SchemaError> {
        let mut registry = KindRegistry::core();
        for package in package::load_all(dir)? {
            // Kind names carry their package's name, which equals its (unique) directory name: they
            // cannot collide with each other or with a core name (core names have no `:`).
            for kind in package.kinds {
                registry.kinds.insert(kind.name.clone(), kind);
            }
            registry.packages.push(package.info);
        }
        registry.packages.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(registry)
    }

    /// The kind called exactly `name` (case-sensitive, no trimming); `None` if undeclared.
    pub fn kind(&self, name: &str) -> Option<&KindDef> {
        self.kinds.get(name)
    }

    /// Every kind's name, sorted byte-wise.
    pub fn kinds(&self) -> Vec<String> {
        self.kinds.keys().cloned().collect()
    }

    /// The loaded packages, sorted by name. Empty for [`KindRegistry::core`].
    pub fn packages(&self) -> &[PackageInfo] {
        &self.packages
    }

    /// Checks a create of an entity of `kind` carrying `props` (the props it is created with, in
    /// order): the kind must be declared, and for an extension kind every prop must pass
    /// [`KindRegistry::check_set`]. `check_create(kind, &[])` checks the kind alone. Every pair is
    /// checked, so a key repeated with different types fails.
    pub fn check_create(&self, kind: &str, props: &[(String, Value)]) -> Result<(), SchemaError> {
        let def = self.declared(kind)?;
        props.iter().try_for_each(|(key, value)| def.check_prop(key, value))
    }

    /// Checks a set of `key` to `value` on an entity of `kind`: the kind must be declared and
    /// `key` / `value` must pass strict typed validation (for core kinds via [`CORE_SPECS`],
    /// including `Product`'s open typed extension bag; for extension kinds against `trade.json`).
    /// Reserved `_` keys are ignored here (front ends reject user writes to them).
    pub fn check_set(&self, kind: &str, key: &str, value: &Value) -> Result<(), SchemaError> {
        self.declared(kind)?.check_prop(key, value)
    }

    /// Checks a user-authored create (rejecting kernel-materialized kinds `ConflictDiagnostic` and
    /// `GeometryDiagnostic` in addition to [`Self::check_create`]).
    pub fn check_author_create(&self, kind: &str, props: &[(String, Value)]) -> Result<(), SchemaError> {
        if core::is_kernel_only(kind) {
            return Err(SchemaError::KernelOnlyKind(kind.to_string()));
        }
        self.check_create(kind, props)
    }

    /// Checks a user-authored set (rejecting kernel-materialized kinds in addition to [`Self::check_set`]).
    pub fn check_author_set(&self, kind: &str, key: &str, value: &Value) -> Result<(), SchemaError> {
        if core::is_kernel_only(kind) {
            return Err(SchemaError::KernelOnlyKind(kind.to_string()));
        }
        self.check_set(kind, key, value)
    }

    /// Validates cross-prop and `Ref` target-kind invariants for `entity` against `doc`.
    pub fn check_entity(&self, doc: &bim_doc::Document, entity: &bim_doc::Entity) -> Result<(), SchemaError> {
        core::check_entity_invariants(doc, entity)
    }

    fn declared(&self, kind: &str) -> Result<&KindDef, SchemaError> {
        self.kind(kind).ok_or_else(|| SchemaError::UnknownKind(kind.to_string()))
    }
}

impl KindDef {
    /// Strict per-prop check for both core and extension kinds; reserved `_` props pass.
    fn check_prop(&self, key: &str, value: &Value) -> Result<(), SchemaError> {
        if key.starts_with('_') {
            return Ok(());
        }
        if self.package.is_none() {
            let spec = core::core_spec(&self.name)
                .ok_or_else(|| SchemaError::UnknownKind(self.name.clone()))?;
            return core::check_core_prop(spec, key, value);
        }
        match self.props.get(key) {
            None => Err(SchemaError::UndeclaredProp { kind: self.name.clone(), key: key.to_string() }),
            Some(&expected) => {
                check_finite_recursive(&self.name, key, value)?;
                match PropType::of(value) {
                    found if found == expected => Ok(()),
                    found => Err(SchemaError::WrongType { kind: self.name.clone(), key: key.to_string(), expected, found }),
                }
            }
        }
    }
}

fn check_finite_recursive(kind: &str, key: &str, value: &Value) -> Result<(), SchemaError> {
    match value {
        Value::Num(x) if !x.is_finite() => {
            Err(SchemaError::NonFinite { kind: kind.to_string(), key: key.to_string() })
        }
        Value::List(items) => {
            for item in items {
                check_finite_recursive(kind, key, item)?;
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// Why a kind registry could not be loaded, or why an op breaks its rules.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SchemaError {
    /// A trade package is malformed or inconsistent (or `plugins` itself is unreadable).
    Package {
        /// The file to fix: `<dir>/plugins/<directory>/trade.json`, built from the package
        /// directory's name (not from the `package` the file declares); `<dir>/plugins` itself when
        /// that cannot be listed.
        file: PathBuf,
        /// What is wrong with it.
        reason: String,
    },
    /// A create of a kind that is neither a core kind nor declared by a loaded package.
    UnknownKind(String),
    /// A create or set of a prop an extension kind does not declare.
    UndeclaredProp {
        /// The extension kind.
        kind: String,
        /// The prop.
        key: String,
    },
    /// A create or set of a declared prop with a value of another type.
    WrongType {
        /// The kind.
        kind: String,
        /// The prop.
        key: String,
        /// The declared type.
        expected: PropType,
        /// The type of the value given.
        found: PropType,
    },
    /// A number was `NaN`, `Infinity`, or `-Infinity`.
    NonFinite { kind: String, key: String },
    /// A numeric value fell outside the declared range bounds.
    OutOfRange { kind: String, key: String, value: String, constraint: String },
    /// A value was not in the declared enum set.
    InvalidEnum { kind: String, key: String, value: String, allowed: Vec<String> },
    /// A `Ref` or `List[Ref]` pointed to an entity of a disallowed kind.
    WrongRefKind { kind: String, key: String, expected: Vec<String>, found: String },
    /// A required prop was missing.
    MissingRequiredProp { kind: String, key: String },
    /// A user tried to author a kernel-materialized kind (`ConflictDiagnostic` / `GeometryDiagnostic`).
    KernelOnlyKind(String),
    /// Any other structured validation failure (list length, modulo, integer requirement, Product bag).
    InvalidValue { kind: String, key: String, reason: String },
}

impl fmt::Display for SchemaError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SchemaError::Package { file, reason } => write!(f, "{}: {reason}", file.display()),
            SchemaError::UnknownKind(kind) => {
                write!(f, "unknown kind `{kind}` (neither a core kind nor declared by a loaded package)")
            }
            SchemaError::UndeclaredProp { kind, key } => write!(f, "kind `{kind}` declares no prop `{key}`"),
            SchemaError::WrongType { kind, key, expected, found } => {
                write!(f, "prop `{key}` of `{kind}` must be {}, got {}", expected.name(), found.name())
            }
            SchemaError::NonFinite { kind, key } => {
                write!(f, "prop `{key}` of `{kind}` must be finite")
            }
            SchemaError::OutOfRange { kind, key, value, constraint } => {
                write!(f, "prop `{key}` of `{kind}` value {value} is out of range (expected {constraint})")
            }
            SchemaError::InvalidEnum { kind, key, value, allowed } => {
                write!(f, "prop `{key}` of `{kind}` has invalid value `{value}` (expected one of: {})", allowed.join(", "))
            }
            SchemaError::WrongRefKind { kind, key, expected, found } => {
                write!(f, "prop `{key}` of `{kind}` must reference {}, got `{found}`", expected.join(" or "))
            }
            SchemaError::MissingRequiredProp { kind, key } => {
                write!(f, "kind `{kind}` is missing required prop `{key}`")
            }
            SchemaError::KernelOnlyKind(kind) => {
                write!(f, "kind `{kind}` is kernel-materialized and cannot be authored")
            }
            SchemaError::InvalidValue { kind, key, reason } => {
                write!(f, "prop `{key}` of `{kind}` is invalid: {reason}")
            }
        }
    }
}

impl std::error::Error for SchemaError {}

/// One canonical OpenBIM authoring convention exposed identically by CLI, MCP, and WASM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ConventionDoc {
    pub key: &'static str,
    pub summary: &'static str,
}

/// Canonical OpenBIM schema-4 authoring conventions (single source of truth).
pub const CONVENTIONS: &[ConventionDoc] = &[
    ConventionDoc {
        key: "wall_type_layers",
        summary: "Layers run left-to-right across wall direction (x1,y1 -> x2,y2). For counter-clockwise exterior perimeter walls, layer 0 is interior (e.g. finish_int/core) and the last layer is exterior (cladding).",
    },
    ConventionDoc {
        key: "roof_plane_elevation",
        summary: "anchor_edge defaults to 0 (boundary vertices 0 -> 1). eave_elevation anchors at the lower projected endpoint of anchor_edge; ridge_elevation anchors at the higher endpoint. Start boundary along the eave edge (or set anchor_edge explicitly) so slopes rise inward toward the ridge.",
    },
    ConventionDoc {
        key: "beam_z_offset",
        summary: "Beam top sits at level.elevation - z_offset (positive z_offset shifts the beam downward).",
    },
    ConventionDoc {
        key: "assembly_instance_level",
        summary: "AssemblyInstance applies level.elevation once to member geometry; define member elevations relative to the instance level.",
    },
    ConventionDoc {
        key: "shape_faces",
        summary: "Shape.faces is a nested list of faces, where each face is a list of vertex-index loops (outer loop first, then optional holes): [[[v0, v1, v2, ...]]]. face_materials maps 1:1 to faces.",
    },
    ConventionDoc {
        key: "datalog_query",
        summary: "Query built-in relations with an empty program: MCP `{\"program\": \"\", \"query\": \"entity(E, \\\"Wall\\\")\"}` or CLI `bim query <dir> --atom 'entity(E, \"Wall\")' --json`.",
    },
];

fn levenshtein(a: &str, b: &str) -> usize {
    let b_chars: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b_chars.len()).collect();
    let mut curr = vec![0usize; b_chars.len() + 1];
    for (i, ca) in a.chars().enumerate() {
        curr[0] = i + 1;
        for (j, &cb) in b_chars.iter().enumerate() {
            let cost = usize::from(ca != cb);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[b_chars.len()]
}

fn closest_match<'a>(needle: &str, candidates: impl Iterator<Item = &'a str>) -> Option<&'a str> {
    let needle_lower = needle.to_ascii_lowercase();
    let mut best: Option<(&str, usize)> = None;
    for cand in candidates {
        let cand_lower = cand.to_ascii_lowercase();
        let d = levenshtein(&needle_lower, &cand_lower);
        let is_prefix = needle_lower.len() >= 3
            && (cand_lower.starts_with(&needle_lower) || needle_lower.starts_with(&cand_lower));
        let max_d = if is_prefix { 5 } else { 3 };
        if d <= max_d && best.map_or(true, |(_, bd)| d < bd) {
            best = Some((cand, d));
        }
    }
    best.map(|(s, _)| s)
}

impl SchemaError {
    /// Returns an actionable hint for agents/users without altering [`fmt::Display`] output.
    pub fn hint(&self, kinds: &KindRegistry) -> Option<String> {
        match self {
            SchemaError::UndeclaredProp { kind, key } => {
                let mut parts = Vec::new();
                if let Some(def) = kinds.kind(kind) {
                    let valid: Vec<&str> = def.props.keys().map(String::as_str).collect();
                    if let Some(suggestion) = closest_match(key, valid.iter().copied()) {
                        parts.push(format!("did you mean `{suggestion}`?"));
                    }
                    if !valid.is_empty() {
                        parts.push(format!("valid props for `{kind}`: {}", valid.join(", ")));
                    }
                }
                parts.push(format!("see `bim schema --kind {kind}` or `bim://doc/schema/{kind}`"));
                Some(parts.join("; "))
            }
            SchemaError::UnknownKind(kind) => {
                let all_kinds = kinds.kinds();
                let mut parts = Vec::new();
                if let Some(suggestion) = closest_match(kind, all_kinds.iter().map(String::as_str)) {
                    parts.push(format!("did you mean `{suggestion}`?"));
                }
                parts.push("see `bim schema` or `bim://doc/schema` for valid kinds".to_string());
                Some(parts.join("; "))
            }
            SchemaError::MissingRequiredProp { kind, key } => Some(format!(
                "set `{key}` on `{kind}` (see `bim schema --kind {kind}` or `bim://doc/schema/{kind}`)"
            )),
            SchemaError::InvalidEnum { allowed, .. } => {
                Some(format!("allowed values: {}", allowed.join(", ")))
            }
            SchemaError::WrongRefKind { expected, .. } => {
                Some(format!("reference an entity of kind {}", expected.join(" or ")))
            }
            _ => None,
        }
    }

    /// Formats `self` with its [`Self::hint`] appended when available.
    pub fn display_with_hint(&self, kinds: &KindRegistry) -> String {
        match self.hint(kinds) {
            Some(h) => format!("{self} ({h})"),
            None => self.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bim_doc::EntityId;
    use std::fs;
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fresh project directory removed when dropped.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> TempDir {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::SeqCst);
            let dir = std::env::temp_dir().join(format!("bim-schema-unit-{}-{n}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }

        /// Installs `text` as `plugins/<dir>/trade.json`.
        fn install(&self, dir: &str, text: &str) -> &TempDir {
            let package = self.0.join("plugins").join(dir);
            fs::create_dir_all(&package).unwrap();
            fs::write(package.join("trade.json"), text).unwrap();
            self
        }

        fn load(&self) -> Result<KindRegistry, SchemaError> {
            KindRegistry::load(&self.0)
        }

        fn load_error(&self) -> String {
            match self.load() {
                Err(e) => e.to_string(),
                Ok(_) => panic!("load accepted {}", self.0.display()),
            }
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const FIRE: &str = r#"{"package": "fire", "version": "1.0.0", "abi": "openbim:trade@1.0.0",
     "kinds": {
       "fire:Sprinkler": {"props": {"level": "ref", "x": "num", "y": "num", "z": "num", "coverage_radius": "num"},
                          "geometry": {"box": {"centre": ["x", "y", "z"], "size": [0.1, 0.1, 0.1]}}},
       "fire:Zone": {"props": {"name": "text", "active": "bool", "rooms": "list"}}
     },
     "engine": "fire.wasm"}"#;

    const ACOUSTIC: &str = r#"{"package": "acoustic", "version": "2.1.0", "abi": "openbim:trade@^1.0",
     "kinds": {"acoustic:Panel": {"props": {"nrc": "num"}}}}"#;

    fn num(x: f64) -> Value {
        Value::Num(x)
    }

    fn text(s: &str) -> Value {
        Value::Text(s.to_string())
    }

    fn pair(key: &str, value: Value) -> (String, Value) {
        (key.to_string(), value)
    }

    #[test]
    fn core_kinds_are_the_55_spec_kinds_sorted_and_typed() {
        assert_eq!(CORE_KINDS.len(), 55);
        assert_eq!(CORE_SPECS.len(), 55);
        assert!(CORE_KINDS.windows(2).all(|w| w[0] < w[1]), "sorted and distinct");
        assert!(CORE_SPECS.windows(2).all(|w| w[0].name < w[1].name), "specs sorted and distinct");
        for (name, spec) in CORE_KINDS.iter().zip(CORE_SPECS.iter()) {
            assert_eq!(*name, spec.name);
        }
        let core = KindRegistry::core();
        assert_eq!(core.kinds(), CORE_KINDS);
        assert!(core.packages().is_empty());
        for name in CORE_KINDS {
            let def = core.kind(name).unwrap();
            assert_eq!(def.name, name);
            assert!(def.package.is_none() && def.geometry.is_none(), "{name}");
            assert!(!def.props.is_empty(), "core kind {name} must declare props");
        }
        for name in [
            "AssemblyDefinition", "AssemblyInstance", "DesignOption", "DetailMarker", "GeometryDiagnostic",
            "GradingPad", "ModelLink", "Panelboard", "Phase", "ScheduleTask",
            "Roof", "RoofOpening", "Chimney", "SectionMarker", "Furniture", "Product", "Shape", "Scene",
            "ConflictDiagnostic", "Site", "Foundation", "Grid", "LineLoad", "RoofPlane", "StairFlight", "StairLanding",
            "Railing",
        ] {
            assert!(core.kind(name).is_some(), "{name}");
        }
        for name in ["", "wall", "WALL", "Wall ", " Wall", "Wall2", "fire:Sprinkler", "W"] {
            assert!(core.kind(name).is_none(), "{name:?}");
        }
        let counts: BTreeMap<Discipline, usize> = CORE_KINDS.iter().fold(BTreeMap::new(), |mut acc, k| {
            *acc.entry(kind_discipline(k)).or_insert(0) += 1;
            acc
        });
        assert_eq!(counts[&Discipline::Arch], 27);
        assert_eq!(counts[&Discipline::Struct], 8);
        assert_eq!(counts[&Discipline::Mep], 5);
        assert_eq!(counts[&Discipline::Site], 3);
        assert_eq!(counts[&Discipline::Annotation], 12);
    }

    #[test]
    fn core_kinds_are_strictly_typed_and_product_has_open_typed_bag() {
        let core = KindRegistry::core();
        // Valid core props + lifecycle props on physical kinds.
        let wall_props = [
            pair("level", Value::Ref(EntityId::derive("L1"))),
            pair("height", num(3.0)),
            pair("phase_created", Value::Ref(EntityId::derive("P1"))),
            pair("_name", num(1.0)),
        ];
        assert_eq!(core.check_create("Wall", &wall_props), Ok(()));
        // Wrong type, unknown prop, non-finite, out-of-range, invalid enum.
        assert!(matches!(core.check_set("Wall", "height", &text("tall")), Err(SchemaError::WrongType { .. })));
        assert!(matches!(core.check_set("Wall", "hieght", &num(3.0)), Err(SchemaError::UndeclaredProp { .. })));
        assert!(matches!(core.check_set("Wall", "height", &num(-1.0)), Err(SchemaError::OutOfRange { .. })));
        assert!(matches!(core.check_set("Wall", "height", &num(f64::NAN)), Err(SchemaError::NonFinite { .. })));
        assert!(matches!(core.check_set("Level", "elevation", &Value::Bool(true)), Err(SchemaError::WrongType { .. })));
        assert!(matches!(core.check_set("Site", "display_units", &text("cm")), Err(SchemaError::InvalidEnum { .. })));
        assert!(matches!(core.check_set("RoofPlane", "base", &num(0.0)), Err(SchemaError::UndeclaredProp { .. })));
        assert!(matches!(core.check_set("Slab", "auto_voids", &Value::Bool(true)), Err(SchemaError::UndeclaredProp { .. })));
        assert!(matches!(core.check_set("RoofPlane", "auto_voids", &Value::Bool(true)), Err(SchemaError::UndeclaredProp { .. })));
        // Kernel-only kinds rejected by author APIs.
        assert!(matches!(core.check_author_create("ConflictDiagnostic", &[]), Err(SchemaError::KernelOnlyKind(_))));
        assert!(matches!(core.check_author_create("GeometryDiagnostic", &[]), Err(SchemaError::KernelOnlyKind(_))));
        assert_eq!(core.check_create("ConflictDiagnostic", &[]), Ok(()));
        assert_eq!(core.check_create("GeometryDiagnostic", &[]), Ok(()));
        // Product open typed extension bag.
        assert_eq!(core.check_set("Product", "fire_rating", &text("FD30")), Ok(()));
        assert_eq!(core.check_set("Product", "u_value", &num(1.1)), Ok(()));
        assert_eq!(core.check_set("Product", "self_closing", &Value::Bool(true)), Ok(()));
        assert_eq!(core.check_set("Product", "size", &Value::List(vec![num(1.0), num(2.0), num(3.0)])), Ok(()));
        assert!(core.check_set("Product", "ref_bag", &Value::Ref(EntityId::derive("L1"))).is_err());
        assert!(core.check_set("Product", "bad_list", &Value::List(vec![text("a")])).is_err());
        assert!(core.check_set("Product", "nan_bag", &num(f64::INFINITY)).is_err());
        assert!(core.check_set("Product", "colour", &text("#ff0000")).is_err());
        assert!(core.check_set("Product", "roughness", &num(0.5)).is_err());
        // Unknown kinds.
        assert_eq!(core.check_create("Bogus", &[]), Err(SchemaError::UnknownKind("Bogus".to_string())));
        assert_eq!(core.check_set("wall", "h", &num(1.0)), Err(SchemaError::UnknownKind("wall".to_string())));
        assert_eq!(core.check_create("", &[]), Err(SchemaError::UnknownKind(String::new())));
    }

    #[test]
    fn extension_props_are_checked_against_their_declarations() {
        let tmp = TempDir::new();
        tmp.install("fire", FIRE).install("acoustic", ACOUSTIC);
        let reg = tmp.load().unwrap();
        let target = Value::Ref(EntityId::derive("L1"));
        assert_eq!(reg.check_create("fire:Sprinkler", &[]), Ok(()));
        let valid = [pair("level", target.clone()), pair("x", num(1.5)), pair("coverage_radius", num(2.5))];
        assert_eq!(reg.check_create("fire:Sprinkler", &valid), Ok(()));
        assert_eq!(reg.check_set("fire:Zone", "rooms", &Value::List(vec![])), Ok(()));
        assert_eq!(reg.check_set("fire:Zone", "rooms", &Value::List(vec![target.clone(), num(1.0)])), Ok(()));
        assert_eq!(reg.check_set("fire:Zone", "name", &text("north")), Ok(()));
        assert_eq!(reg.check_set("fire:Zone", "active", &Value::Bool(false)), Ok(()));
        assert_eq!(reg.check_set("fire:Sprinkler", "_stamp", &text("reserved keys are not judged")), Ok(()));

        let wrong_type = |kind: &str, key: &str, expected, found| SchemaError::WrongType {
            kind: kind.to_string(),
            key: key.to_string(),
            expected,
            found,
        };
        assert_eq!(
            reg.check_set("fire:Sprinkler", "x", &text("1")),
            Err(wrong_type("fire:Sprinkler", "x", PropType::Num, PropType::Text))
        );
        assert_eq!(
            reg.check_set("fire:Sprinkler", "level", &num(0.0)),
            Err(wrong_type("fire:Sprinkler", "level", PropType::Ref, PropType::Num))
        );
        assert_eq!(
            reg.check_set("fire:Zone", "rooms", &target),
            Err(wrong_type("fire:Zone", "rooms", PropType::List, PropType::Ref))
        );
        assert_eq!(
            reg.check_set("fire:Zone", "active", &num(1.0)),
            Err(wrong_type("fire:Zone", "active", PropType::Bool, PropType::Num))
        );
        // Every pair counts, a repeated key included; the first failure is reported.
        let repeated = [pair("x", num(1.0)), pair("x", text("1"))];
        assert_eq!(
            reg.check_create("fire:Sprinkler", &repeated),
            Err(wrong_type("fire:Sprinkler", "x", PropType::Num, PropType::Text))
        );
        let undeclared = SchemaError::UndeclaredProp { kind: "fire:Sprinkler".to_string(), key: "colour".to_string() };
        assert_eq!(reg.check_set("fire:Sprinkler", "colour", &text("red")), Err(undeclared.clone()));
        assert_eq!(reg.check_create("fire:Sprinkler", &[pair("x", num(1.0)), pair("colour", text("red"))]), Err(undeclared));
        assert!(reg.check_set("fire:Zone", "x", &num(1.0)).is_err(), "props belong to their own kind");
        assert!(reg.check_create("fire:Hose", &[]).is_err());
        assert!(reg.check_create("acoustic:Sprinkler", &[]).is_err());
        assert_eq!(reg.check_create("acoustic:Panel", &[pair("nrc", num(0.9))]), Ok(()));
        // Core kinds are strictly validated next to packages.
        assert!(matches!(reg.check_create("Wall", &[pair("x", text("free-form"))]), Err(SchemaError::UndeclaredProp { .. })));
        assert!(matches!(reg.check_set("fire:Sprinkler", "x", &num(f64::NAN)), Err(SchemaError::NonFinite { .. })));
    }

    #[test]
    fn load_lists_packages_sorted_with_their_kinds() {
        let tmp = TempDir::new();
        assert_eq!(tmp.load().unwrap().kinds(), CORE_KINDS, "no plugins directory");
        fs::create_dir(tmp.0.join("plugins")).unwrap();
        assert_eq!(tmp.load().unwrap().kinds(), CORE_KINDS, "an empty plugins directory");
        tmp.install("fire", FIRE).install("acoustic", ACOUSTIC);
        let reg = tmp.load().unwrap();
        let mut want: Vec<String> = CORE_KINDS.iter().map(|k| k.to_string()).collect();
        want.extend(["acoustic:Panel", "fire:Sprinkler", "fire:Zone"].map(String::from));
        want.sort();
        assert_eq!(reg.kinds(), want);
        let names: Vec<&str> = reg.packages().iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["acoustic", "fire"]);
        assert_eq!(reg.packages()[0].engine, None);
        assert!(!reg.packages()[0].signed);
        assert_eq!(reg.packages()[1].engine.as_deref(), Some("fire.wasm"));
        assert!(!reg.packages()[1].signed);
        assert_eq!(reg.packages()[1].kinds, ["fire:Sprinkler", "fire:Zone"]);
        assert_eq!(reg.packages()[0].version, "2.1.0");
        let def = reg.kind("fire:Sprinkler").unwrap();
        assert_eq!(def.package.as_deref(), Some("fire"));
        assert_eq!(def.props["coverage_radius"], PropType::Num);
        assert!(matches!(def.geometry, Some(Geometry::Box { .. })));
        assert!(reg.kind("fire:Zone").unwrap().geometry.is_none());
    }

    #[test]
    fn a_broken_package_names_its_directorys_trade_json_even_next_to_valid_ones() {
        let mep = FIRE.replace("fire", "mep");
        let cases = [
            ("fire", r#"{"package": "fire", "kinds": {"#, "malformed JSON"),
            ("fire2", FIRE, "does not match its directory name"),
            ("mep", mep.as_str(), "reserved"),
        ];
        for (dir, text, reason) in cases {
            let tmp = TempDir::new();
            // `acoustic` sorts before and `zzz` after every case's directory.
            tmp.install("acoustic", ACOUSTIC).install(dir, text).install("zzz", &ACOUSTIC.replace("acoustic", "zzz"));
            let message = tmp.load_error();
            assert!(message.contains(&format!("plugins/{dir}/trade.json: ")), "{message}");
            assert!(message.contains(reason), "{dir}: {message}");
        }
    }

    #[test]
    fn the_first_defect_in_directory_order_is_reported() {
        let tmp = TempDir::new();
        tmp.install("b", "{").install("a", "[]").install("c", "}");
        assert!(tmp.load_error().contains("plugins/a/trade.json: "), "{}", tmp.load_error());
    }

    #[test]
    fn directories_without_a_manifest_and_unreadable_entries() {
        let tmp = TempDir::new();
        tmp.install("acoustic", ACOUSTIC);
        // Stray files and dot directories are not packages.
        fs::write(tmp.0.join("plugins").join("README.md"), "x").unwrap();
        fs::create_dir(tmp.0.join("plugins").join(".git")).unwrap();
        assert_eq!(tmp.load().unwrap().packages().len(), 1);
        // A package directory without trade.json is a broken package.
        fs::create_dir(tmp.0.join("plugins").join("fire")).unwrap();
        let message = tmp.load_error();
        assert!(message.ends_with("plugins/fire/trade.json: missing trade.json"), "{message}");
        // So is one whose trade.json is not a file, or not UTF-8.
        let manifest = tmp.0.join("plugins").join("fire").join("trade.json");
        fs::create_dir(&manifest).unwrap();
        assert!(tmp.load_error().contains("plugins/fire/trade.json: "));
        fs::remove_dir(&manifest).unwrap();
        fs::write(&manifest, [0xff, 0xfe]).unwrap();
        assert!(tmp.load_error().ends_with("plugins/fire/trade.json: not valid UTF-8"));
    }

    #[test]
    fn plugins_that_is_not_a_directory_is_an_error() {
        let tmp = TempDir::new();
        fs::write(tmp.0.join("plugins"), "x").unwrap();
        let message = tmp.load_error();
        assert!(message.ends_with("plugins: not a directory"), "{message}");
        // A project path that is itself a file has no plugins.
        let file = tmp.0.join("plugins");
        assert_eq!(KindRegistry::load(&file).unwrap().kinds(), CORE_KINDS);
        assert_eq!(KindRegistry::load(&tmp.0.join("missing")).unwrap().kinds(), CORE_KINDS);
    }

    #[cfg(unix)]
    #[test]
    fn symlinked_package_directories_are_followed_and_dangling_ones_fail() {
        use std::os::unix::fs::symlink;
        let tmp = TempDir::new();
        let store = TempDir::new();
        store.install("shared", ACOUSTIC);
        // The directory name is the package name, so the link is called `acoustic`.
        fs::create_dir_all(tmp.0.join("plugins")).unwrap();
        symlink(store.0.join("plugins").join("shared"), tmp.0.join("plugins").join("acoustic")).unwrap();
        assert_eq!(tmp.load().unwrap().kind("acoustic:Panel").map(|k| k.name.as_str()), Some("acoustic:Panel"));
        symlink(tmp.0.join("nowhere"), tmp.0.join("plugins").join("gone")).unwrap();
        assert!(tmp.load_error().contains("plugins/gone/trade.json: "));
    }

    #[test]
    fn errors_display_what_is_wrong() {
        let reg = KindRegistry::core();
        assert_eq!(
            reg.check_create("Bogus", &[]).unwrap_err().to_string(),
            "unknown kind `Bogus` (neither a core kind nor declared by a loaded package)"
        );
        let tmp = TempDir::new();
        tmp.install("fire", FIRE);
        let reg = tmp.load().unwrap();
        assert_eq!(
            reg.check_set("fire:Sprinkler", "colour", &text("red")).unwrap_err().to_string(),
            "kind `fire:Sprinkler` declares no prop `colour`"
        );
        assert_eq!(
            reg.check_set("fire:Sprinkler", "x", &text("1")).unwrap_err().to_string(),
            "prop `x` of `fire:Sprinkler` must be num, got text"
        );
        fn is_error<E: std::error::Error>() {}
        is_error::<SchemaError>();
    }

    #[test]
    fn prop_types_round_trip_through_their_names() {
        for ty in [PropType::Num, PropType::Text, PropType::Bool, PropType::Ref, PropType::List] {
            assert_eq!(PropType::parse(ty.name()), Some(ty));
        }
        assert_eq!(PropType::parse("number"), None);
        assert_eq!(PropType::parse("Num"), None);
        let values = [num(1.0), text("a"), Value::Bool(true), Value::Ref(EntityId::derive("a")), Value::List(vec![])];
        let types: Vec<PropType> = values.iter().map(PropType::of).collect();
        assert_eq!(types, [PropType::Num, PropType::Text, PropType::Bool, PropType::Ref, PropType::List]);
    }

    #[test]
    fn disciplines_and_plan_reprs_follow_the_spec() {
        use Discipline::*;
        let table: [(&str, Discipline); 11] = [
            ("Wall", Arch),
            ("Material", Arch),
            ("RoofPlane", Arch),
            ("Foundation", Struct),
            ("LineLoad", Struct),
            ("Segment", Mep),
            ("Site", Site),
            ("Grid", Annotation),
            ("ConflictDiagnostic", Annotation),
            ("fire:Sprinkler", Mep),
            ("struct:Brace", Struct),
        ];
        for (kind, want) in table {
            assert_eq!(kind_discipline(kind), want, "{kind}");
        }
        for kind in CORE_KINDS {
            let d = kind_discipline(kind);
            assert_eq!(Discipline::parse(d.name()), Some(d));
        }
        assert_eq!(kind_plan_repr("Wall"), PlanRepr::Cut3D);
        assert_eq!(kind_plan_repr("Opening"), PlanRepr::Hybrid);
        assert_eq!(kind_plan_repr("Stair"), PlanRepr::Hybrid);
        assert_eq!(kind_plan_repr("Space"), PlanRepr::Symbolic2D);
        assert_eq!(kind_plan_repr("Furniture"), PlanRepr::Symbolic2D);
    }
}
