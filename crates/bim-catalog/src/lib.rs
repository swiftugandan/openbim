//! `bim-catalog`: product catalogue discovery, validation and conversion to `Product` entity
//! props (spec/catalogs.md).
//!
//! Catalogues live at `<dir>/catalogs/<catalog>/catalog.json`, where `<catalog>` matches
//! `[a-z][a-z0-9-]*` and equals the file's `catalog` field. Every defect is reported via
//! [`CatalogError`] naming the `catalog.json` file.

#![forbid(unsafe_code)]

mod json;

use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use bim_doc::Value;

use json::Json;

/// The manifest file inside each catalogue directory.
const MANIFEST: &str = "catalog.json";

/// Reserved metadata prop keys set on every `Product` entity (spec/catalogs.md).
const PRODUCT_META_KEYS: [&str; 6] = ["catalog", "catalog_version", "sku", "category", "name", "manufacturer"];

/// A validated product catalogue.
#[derive(Debug, Clone, PartialEq)]
pub struct Catalog {
    pub catalog: String,
    pub version: String,
    pub manufacturer: String,
    /// Products sorted by `sku`.
    pub products: Vec<Product>,
}

/// One validated product inside a [`Catalog`].
#[derive(Debug, Clone, PartialEq)]
pub struct Product {
    pub sku: String,
    pub category: String,
    pub name: String,
    /// Effective manufacturer: product's own if specified, else its catalogue's.
    pub manufacturer: String,
    pub props: BTreeMap<String, Value>,
}

impl Product {
    /// The `Product` entity id string (`<catalog>:<sku>`).
    pub fn entity_id_str(&self, catalog: &str) -> String {
        format!("{catalog}:{}", self.sku)
    }

    /// All non-reserved props of the `Product` entity (spec/catalogs.md): `catalog`,
    /// `catalog_version`, `sku`, `category`, `name`, `manufacturer` and each product prop.
    pub fn entity_props(&self, catalog: &Catalog) -> BTreeMap<String, Value> {
        let mut out = BTreeMap::new();
        out.insert("catalog".to_string(), Value::Text(catalog.catalog.clone()));
        out.insert("catalog_version".to_string(), Value::Text(catalog.version.clone()));
        out.insert("sku".to_string(), Value::Text(self.sku.clone()));
        out.insert("category".to_string(), Value::Text(self.category.clone()));
        out.insert("name".to_string(), Value::Text(self.name.clone()));
        out.insert("manufacturer".to_string(), Value::Text(self.manufacturer.clone()));
        for (k, v) in &self.props {
            out.insert(k.clone(), v.clone());
        }
        out
    }
}

/// Why loading or validating a catalogue failed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CatalogError {
    pub file: PathBuf,
    pub reason: String,
}

impl fmt::Display for CatalogError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.file.display(), self.reason)
    }
}

impl std::error::Error for CatalogError {}

/// Loads and validates every catalogue under `<dir>/catalogs/`, sorted by catalogue name.
///
/// A project without a `catalogs` directory has no catalogues. Entries that are not directories
/// and dot-prefixed directory names are skipped; every other directory must hold a valid
/// `catalog.json`. Stops at the first defect in directory-name order.
pub fn load_all(dir: &Path) -> Result<Vec<Catalog>, CatalogError> {
    let root = dir.join("catalogs");
    let fail = |file: &Path, reason: String| CatalogError { file: file.to_path_buf(), reason };

    let listing = match fs::metadata(&root) {
        Ok(meta) if meta.is_dir() => fs::read_dir(&root).map_err(|e| fail(&root, e.to_string()))?,
        Ok(_) => return Err(fail(&root, "not a directory".to_string())),
        Err(e) if matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => return Ok(Vec::new()),
        Err(e) => return Err(fail(&root, e.to_string())),
    };
    let mut names: Vec<OsString> = Vec::new();
    for entry in listing {
        names.push(entry.map_err(|e| fail(&root, e.to_string()))?.file_name());
    }
    names.sort();

    let mut catalogs = Vec::new();
    for name in names {
        if name.to_string_lossy().starts_with('.') {
            continue;
        }
        let cat_dir = root.join(&name);
        let file = cat_dir.join(MANIFEST);
        match fs::metadata(&cat_dir) {
            Ok(meta) if meta.is_dir() => {}
            Ok(_) => continue,
            Err(e) => return Err(fail(&file, e.to_string())),
        }
        let bytes = match fs::read(&file) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                return Err(fail(&file, format!("missing {MANIFEST}")));
            }
            Err(e) => return Err(fail(&file, e.to_string())),
        };
        let text = String::from_utf8(bytes).map_err(|_| fail(&file, "not valid UTF-8".to_string()))?;
        let dir_name = name
            .to_str()
            .ok_or_else(|| fail(&file, "catalogue directory name is not valid UTF-8".to_string()))?;
        let cat = parse(dir_name, &text).map_err(|reason| fail(&file, reason))?;
        catalogs.push(cat);
    }
    catalogs.sort_by(|a, b| a.catalog.cmp(&b.catalog));
    Ok(catalogs)
}

/// Finds `<catalog>:<sku>` across loaded catalogues.
pub fn find<'a>(catalogs: &'a [Catalog], id: &str) -> Option<(&'a Catalog, &'a Product)> {
    let (cat_name, sku) = id.split_once(':')?;
    if cat_name.is_empty() || sku.is_empty() {
        return None;
    }
    let cat = catalogs.iter().find(|c| c.catalog == cat_name)?;
    let prod = cat.products.iter().find(|p| p.sku == sku)?;
    Some((cat, prod))
}

/// Validates a `catalog.json` document found inside directory `dir_name`.
pub fn parse(dir_name: &str, text: &str) -> Result<Catalog, String> {
    let root = json::parse(text).map_err(|e| format!("malformed JSON: {e}"))?;
    let root = Members::new(&root, "the top level")?;

    let catalog = req_string(&root, "catalog")?;
    if !is_catalog_name(catalog) {
        return Err(format!("catalogue name `{catalog}` must match [a-z][a-z0-9-]*"));
    }
    if catalog != dir_name {
        return Err(format!("`catalog` `{catalog}` does not match directory name `{dir_name}`"));
    }
    let version = req_non_empty_string(&root, "version")?;
    let manufacturer = req_non_empty_string(&root, "manufacturer")?;
    let products_json = match root.require("products")? {
        Json::Array(items) => items,
        other => return Err(format!("`products` must be an array, found {}", other.type_name())),
    };

    let mut seen_skus = HashSet::new();
    let mut products = Vec::with_capacity(products_json.len());
    for (idx, item) in products_json.iter().enumerate() {
        let p = parse_product(item, manufacturer).map_err(|e| format!("products[{idx}]: {e}"))?;
        if !seen_skus.insert(p.sku.clone()) {
            return Err(format!("products[{idx}]: duplicate sku `{}`", p.sku));
        }
        products.push(p);
    }
    products.sort_by(|a, b| a.sku.cmp(&b.sku));

    Ok(Catalog {
        catalog: catalog.to_string(),
        version: version.to_string(),
        manufacturer: manufacturer.to_string(),
        products,
    })
}

fn parse_product(v: &Json, default_manufacturer: &str) -> Result<Product, String> {
    let obj = Members::new(v, "product")?;
    let sku = req_string(&obj, "sku")?;
    if !is_sku(sku) {
        return Err(format!("`sku` `{sku}` must match [A-Za-z0-9._-]+"));
    }
    let category = req_non_empty_string(&obj, "category")?;
    let name = req_non_empty_string(&obj, "name")?;
    let manufacturer = match obj.get("manufacturer") {
        None => default_manufacturer,
        Some(Json::Str(s)) if !s.is_empty() => s.as_str(),
        Some(Json::Str(_)) => return Err("`manufacturer` must not be empty".to_string()),
        Some(other) => return Err(format!("`manufacturer` must be a string, found {}", other.type_name())),
    };

    let mut props = BTreeMap::new();
    if let Some(raw_props) = obj.get("props") {
        let pm = Members::new(raw_props, "`props`")?;
        for (key, val) in pm.members {
            if key.starts_with('_') {
                return Err(format!("prop `{key}` is reserved (keys starting with `_` are not allowed)"));
            }
            if PRODUCT_META_KEYS.contains(&key.as_str()) {
                return Err(format!("prop `{key}` collides with a reserved Product field"));
            }
            let parsed = parse_prop_value(key, val)?;
            if key == "colour" {
                check_colour(&parsed)?;
            }
            props.insert(key.clone(), parsed);
        }
    }

    check_category_props(category, &props)?;

    Ok(Product {
        sku: sku.to_string(),
        category: category.to_string(),
        name: name.to_string(),
        manufacturer: manufacturer.to_string(),
        props,
    })
}

fn parse_prop_value(key: &str, val: &Json) -> Result<Value, String> {
    match val {
        Json::Num(x) => Ok(Value::Num(*x)),
        Json::Str(s) => Ok(Value::Text(s.clone())),
        Json::Bool(b) => Ok(Value::Bool(*b)),
        Json::Array(items) => {
            let mut nums = Vec::with_capacity(items.len());
            for item in items {
                match item {
                    Json::Num(x) => nums.push(Value::Num(*x)),
                    other => {
                        return Err(format!(
                            "prop `{key}` list elements must be numbers, found {}",
                            other.type_name()
                        ));
                    }
                }
            }
            Ok(Value::List(nums))
        }
        other => Err(format!(
            "prop `{key}` must be a number, string, boolean or list of numbers, found {}",
            other.type_name()
        )),
    }
}

/// Validates a `colour` prop (spec/catalogs.md: `#rrggbb` or a CSS colour name).
/// Note: spec/catalogs.md itself uses `"slate"`, which is not in the W3C CSS Color 4 table, so
/// colour names are checked as non-empty ASCII alphabetic words.
fn check_colour(v: &Value) -> Result<(), String> {
    let Value::Text(s) = v else {
        return Err("prop `colour` must be a string (`#rrggbb` or a colour name)".to_string());
    };
    if let Some(hex) = s.strip_prefix('#') {
        if hex.len() == 6 && hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Ok(());
        }
        return Err(format!("prop `colour` `{s}` is not a valid `#rrggbb` colour"));
    }
    if !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphabetic()) {
        return Ok(());
    }
    Err(format!("prop `colour` `{s}` must be `#rrggbb` or a named colour"))
}

fn check_category_props(category: &str, props: &BTreeMap<String, Value>) -> Result<(), String> {
    match category {
        "door" | "window" => {
            for key in ["width", "height"] {
                match props.get(key) {
                    Some(Value::Num(x)) if x.is_finite() && *x > 0.0 => {}
                    Some(_) => return Err(format!("{category} prop `{key}` must be a positive number")),
                    None => return Err(format!("{category} missing required prop `{key}`")),
                }
            }
        }
        "furniture" => match props.get("size") {
            Some(Value::List(items)) if items.len() == 3 => {
                if !items.iter().all(|v| matches!(v, Value::Num(x) if x.is_finite() && *x > 0.0)) {
                    return Err("furniture prop `size` entries must be positive numbers".to_string());
                }
            }
            Some(_) => return Err("furniture prop `size` must be a list of 3 positive numbers [width, depth, height]".to_string()),
            None => return Err("furniture missing required prop `size`".to_string()),
        },
        _ => {}
    }
    Ok(())
}

fn is_catalog_name(s: &str) -> bool {
    let mut bytes = s.bytes();
    let Some(first) = bytes.next() else { return false };
    first.is_ascii_lowercase() && bytes.all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

fn is_sku(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

struct Members<'a> {
    members: &'a [(String, Json)],
}

impl<'a> Members<'a> {
    fn new(v: &'a Json, what: &str) -> Result<Self, String> {
        let Json::Object(members) = v else {
            return Err(format!("{what} must be an object, found {}", v.type_name()));
        };
        for (i, (k, _)) in members.iter().enumerate() {
            if members[..i].iter().any(|(prev, _)| prev == k) {
                return Err(format!("duplicate key `{k}` in {what}"));
            }
        }
        Ok(Members { members })
    }

    fn get(&self, key: &str) -> Option<&'a Json> {
        self.members.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    fn require(&self, key: &str) -> Result<&'a Json, String> {
        self.get(key).ok_or_else(|| format!("missing required field `{key}`"))
    }
}

fn req_string<'a>(obj: &Members<'a>, key: &str) -> Result<&'a str, String> {
    match obj.require(key)? {
        Json::Str(s) => Ok(s.as_str()),
        other => Err(format!("`{key}` must be a string, found {}", other.type_name())),
    }
}

fn req_non_empty_string<'a>(obj: &Members<'a>, key: &str) -> Result<&'a str, String> {
    let s = req_string(obj, key)?;
    if s.is_empty() {
        return Err(format!("`{key}` must not be empty"));
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const SAMPLE: &str = r##"{
        "catalog": "acme",
        "version": "2026.1",
        "manufacturer": "Acme Ltd",
        "products": [
            {"sku": "SOFA-3", "category": "furniture", "name": "Sofa",
             "props": {"size": [2.1, 0.9, 0.85], "colour": "slate"}},
            {"sku": "FD30-926", "category": "door", "name": "Fire door",
             "manufacturer": "SubCo",
             "props": {"width": 0.926, "height": 2.04, "self_closing": true, "fire_rating": "FD30"}},
            {"sku": "CW-1210", "category": "window", "name": "Window",
             "props": {"width": 1.21, "height": 1.05, "colour": "#336699"}},
            {"sku": "WC-01", "category": "sanitary", "name": "WC"}
        ]
    }"##;

    #[test]
    fn parses_sorts_and_builds_entity_props() {
        let cat = parse("acme", SAMPLE).unwrap();
        let skus: Vec<&str> = cat.products.iter().map(|p| p.sku.as_str()).collect();
        assert_eq!(skus, ["CW-1210", "FD30-926", "SOFA-3", "WC-01"]);
        let door = &cat.products[1];
        assert_eq!(door.manufacturer, "SubCo");
        assert_eq!(door.entity_id_str("acme"), "acme:FD30-926");
        let props = door.entity_props(&cat);
        assert_eq!(props.get("catalog"), Some(&Value::Text("acme".into())));
        assert_eq!(props.get("catalog_version"), Some(&Value::Text("2026.1".into())));
        assert_eq!(props.get("sku"), Some(&Value::Text("FD30-926".into())));
        assert_eq!(props.get("category"), Some(&Value::Text("door".into())));
        assert_eq!(props.get("name"), Some(&Value::Text("Fire door".into())));
        assert_eq!(props.get("manufacturer"), Some(&Value::Text("SubCo".into())));
        assert_eq!(props.get("self_closing"), Some(&Value::Bool(true)));
        assert_eq!(cat.products[0].manufacturer, "Acme Ltd");
    }

    #[test]
    fn rejects_invalid_catalogs() {
        let bad: &[(&str, &str)] = &[
            ("acme", r#"{"catalog": "acme""#),
            ("acme", r#"{"catalog": "other", "version": "1", "manufacturer": "M", "products": []}"#),
            ("Bad", r#"{"catalog": "Bad", "version": "1", "manufacturer": "M", "products": []}"#),
            ("acme", r#"{"catalog": "acme", "manufacturer": "M", "products": []}"#),
            ("acme", r#"{"catalog": "acme", "version": "1", "products": []}"#),
            ("acme", r#"{"catalog": "acme", "version": "1", "manufacturer": "M"}"#),
            ("acme", r#"{"catalog": "acme", "version": "1", "manufacturer": "M", "products": [{"sku": "a/b", "category": "x", "name": "X"}]}"#),
            ("acme", r#"{"catalog": "acme", "version": "1", "manufacturer": "M", "products": [{"sku": "D1", "category": "door", "name": "D", "props": {"width": 0.9}}]}"#),
            ("acme", r#"{"catalog": "acme", "version": "1", "manufacturer": "M", "products": [{"sku": "W1", "category": "window", "name": "W", "props": {"height": 1.2}}]}"#),
            ("acme", r#"{"catalog": "acme", "version": "1", "manufacturer": "M", "products": [{"sku": "F1", "category": "furniture", "name": "F", "props": {"size": [1, 2]}}]}"#),
            ("acme", r#"{"catalog": "acme", "version": "1", "manufacturer": "M", "products": [{"sku": "X", "category": "material", "name": "A"}, {"sku": "X", "category": "material", "name": "B"}]}"#),
            ("acme", r#"{"catalog": "acme", "version": "1", "manufacturer": "M", "products": [{"sku": "X", "category": "material", "name": "A", "props": {"list": ["s"]}}]}"#),
            ("acme", r##"{"catalog": "acme", "version": "1", "manufacturer": "M", "products": [{"sku": "X", "category": "material", "name": "A", "props": {"colour": "#12345"}}]}"##),
            ("acme", r#"{"catalog": "acme", "version": "1", "manufacturer": "M", "products": [{"sku": "X", "category": "material", "name": "A", "props": {"colour": "bad colour"}}]}"#),
            ("acme", r#"{"catalog": "acme", "version": "1", "manufacturer": "M", "products": [{"sku": "X", "category": "material", "name": "A", "props": {"_x": 1}}]}"#),
            ("acme", r#"{"catalog": "acme", "version": "1", "manufacturer": "M", "products": [{"sku": "X", "category": "material", "name": "A", "props": {"sku": "Y"}}]}"#),
        ];
        for (dir, text) in bad {
            assert!(parse(dir, text).is_err(), "expected error for {dir}: {text}");
        }
    }

    #[test]
    fn load_all_names_failing_file_and_sorts_catalogs() {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!("bim-catalog-test-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::SeqCst)));
        fs::create_dir_all(root.join("catalogs/zeta")).unwrap();
        fs::create_dir_all(root.join("catalogs/acme")).unwrap();
        fs::write(root.join("catalogs/zeta/catalog.json"), r#"{"catalog":"zeta","version":"1","manufacturer":"Z","products":[]}"#).unwrap();
        fs::write(root.join("catalogs/acme/catalog.json"), SAMPLE).unwrap();
        let cats = load_all(&root).unwrap();
        assert_eq!(cats.iter().map(|c| c.catalog.as_str()).collect::<Vec<_>>(), ["acme", "zeta"]);
        assert!(find(&cats, "acme:FD30-926").is_some());
        assert!(find(&cats, "acme:NOPE").is_none());

        fs::create_dir_all(root.join("catalogs/broken")).unwrap();
        fs::write(root.join("catalogs/broken/catalog.json"), "{").unwrap();
        let err = load_all(&root).unwrap_err().to_string();
        assert!(err.contains("catalogs/broken/catalog.json"), "{err}");

        let _ = fs::remove_dir_all(&root);
    }
}
