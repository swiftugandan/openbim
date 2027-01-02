import {
  type DocOp,
  type Entity,
  type Value,
  asNumList,
  asRef,
  asText,
  cloneValue,
  isRefValue,
} from "./types";

const MAX_JSON_DEPTH = 128;
const PRODUCT_META_KEYS = new Set([
  "catalog",
  "catalog_version",
  "sku",
  "category",
  "name",
  "manufacturer",
]);
const CATALOG_NAME_RE = /^[a-z][a-z0-9-]*$/;
const SKU_RE = /^[A-Za-z0-9._-]+$/;
const HEX_COLOUR_RE = /^#[0-9A-Fa-f]{6}$/;
const NAMED_COLOUR_RE = /^[A-Za-z]+$/;

type JsonVal =
  | { readonly t: "null" }
  | { readonly t: "bool"; readonly v: boolean }
  | { readonly t: "num"; readonly v: number }
  | { readonly t: "str"; readonly v: string }
  | { readonly t: "arr"; readonly v: JsonVal[] }
  | { readonly t: "obj"; readonly v: Array<[string, JsonVal]> };

function jsonTypeName(v: JsonVal): string {
  switch (v.t) {
    case "null":
      return "null";
    case "bool":
      return "a boolean";
    case "num":
      return "a number";
    case "str":
      return "a string";
    case "arr":
      return "an array";
    case "obj":
      return "an object";
  }
}

class StrictJsonParser {
  private i = 0;

  constructor(private readonly text: string) {}

  private err(msg: string): Error {
    return new Error(`invalid JSON at offset ${this.i}: ${msg}`);
  }

  private ws(): void {
    while (this.i < this.text.length) {
      const ch = this.text.charCodeAt(this.i);
      if (ch === 0x20 || ch === 0x09 || ch === 0x0a || ch === 0x0d) {
        this.i++;
      } else {
        break;
      }
    }
  }

  private peek(): number {
    return this.i < this.text.length ? this.text.charCodeAt(this.i) : -1;
  }

  private expect(code: number, ch: string): void {
    if (this.peek() !== code) {
      throw this.err(`expected \`${ch}\``);
    }
    this.i++;
  }

  private literal(word: string, val: JsonVal): JsonVal {
    if (this.text.startsWith(word, this.i)) {
      this.i += word.length;
      return val;
    }
    throw this.err("unexpected character");
  }

  parseRoot(): JsonVal {
    this.ws();
    const v = this.value(0);
    this.ws();
    if (this.i !== this.text.length) {
      throw this.err("unexpected text after the JSON value");
    }
    return v;
  }

  private value(depth: number): JsonVal {
    const ch = this.peek();
    if (ch === -1) throw this.err("unexpected end of input");
    if (ch === 0x6e) return this.literal("null", { t: "null" }); // n
    if (ch === 0x74) return this.literal("true", { t: "bool", v: true }); // t
    if (ch === 0x66) return this.literal("false", { t: "bool", v: false }); // f
    if (ch === 0x22) return { t: "str", v: this.str() }; // "
    if (ch === 0x2d || (ch >= 0x30 && ch <= 0x39)) return this.num(); // - or 0..9
    if (ch === 0x5b) return this.arr(depth); // [
    if (ch === 0x7b) return this.obj(depth); // {
    throw this.err("unexpected character");
  }

  private arr(depth: number): JsonVal {
    if (depth >= MAX_JSON_DEPTH) {
      throw this.err(`nesting deeper than ${MAX_JSON_DEPTH}`);
    }
    this.i++;
    const items: JsonVal[] = [];
    this.ws();
    if (this.peek() === 0x5d) {
      this.i++;
      return { t: "arr", v: items };
    }
    while (true) {
      this.ws();
      items.push(this.value(depth + 1));
      this.ws();
      const ch = this.peek();
      if (ch === 0x2c) {
        this.i++;
      } else if (ch === 0x5d) {
        this.i++;
        return { t: "arr", v: items };
      } else {
        throw this.err("expected `,` or `]`");
      }
    }
  }

  private obj(depth: number): JsonVal {
    if (depth >= MAX_JSON_DEPTH) {
      throw this.err(`nesting deeper than ${MAX_JSON_DEPTH}`);
    }
    this.i++;
    const members: Array<[string, JsonVal]> = [];
    this.ws();
    if (this.peek() === 0x7d) {
      this.i++;
      return { t: "obj", v: members };
    }
    while (true) {
      this.ws();
      if (this.peek() !== 0x22) {
        throw this.err("expected a string key");
      }
      const key = this.str();
      this.ws();
      this.expect(0x3a, ":");
      this.ws();
      members.push([key, this.value(depth + 1)]);
      this.ws();
      const ch = this.peek();
      if (ch === 0x2c) {
        this.i++;
      } else if (ch === 0x7d) {
        this.i++;
        return { t: "obj", v: members };
      } else {
        throw this.err("expected `,` or `}`");
      }
    }
  }

  private digits(): number {
    const start = this.i;
    while (this.i < this.text.length) {
      const ch = this.text.charCodeAt(this.i);
      if (ch >= 0x30 && ch <= 0x39) {
        this.i++;
      } else {
        break;
      }
    }
    return this.i - start;
  }

  private num(): JsonVal {
    const start = this.i;
    if (this.peek() === 0x2d) this.i++;
    const first = this.peek();
    if (first === 0x30) {
      this.i++;
    } else if (first >= 0x31 && first <= 0x39) {
      this.digits();
    } else {
      throw this.err("expected a digit");
    }
    if (this.peek() === 0x2e) {
      this.i++;
      if (this.digits() === 0) {
        throw this.err("expected a digit after `.`");
      }
    }
    const exp = this.peek();
    if (exp === 0x65 || exp === 0x45) {
      this.i++;
      const sign = this.peek();
      if (sign === 0x2b || sign === 0x2d) this.i++;
      if (this.digits() === 0) {
        throw this.err("expected a digit in the exponent");
      }
    }
    const word = this.text.slice(start, this.i);
    const n = Number(word);
    if (!Number.isFinite(n)) {
      throw new Error(`invalid JSON at offset ${start}: number \`${word}\` is not a finite 64-bit float`);
    }
    return { t: "num", v: n };
  }

  private hex4(): number {
    if (this.i + 4 > this.text.length) {
      throw this.err("truncated `\\u` escape");
    }
    let val = 0;
    for (let k = 0; k < 4; k++) {
      const ch = this.text.charCodeAt(this.i + k);
      let d: number;
      if (ch >= 0x30 && ch <= 0x39) d = ch - 0x30;
      else if (ch >= 0x41 && ch <= 0x46) d = ch - 0x41 + 10;
      else if (ch >= 0x61 && ch <= 0x66) d = ch - 0x61 + 10;
      else throw this.err("bad hex digit in `\\u` escape");
      val = (val << 4) | d;
    }
    this.i += 4;
    return val;
  }

  private str(): string {
    this.expect(0x22, '"');
    let out = "";
    while (true) {
      const start = this.i;
      while (this.i < this.text.length) {
        const ch = this.text.charCodeAt(this.i);
        if (ch === 0x22 || ch === 0x5c || ch < 0x20) break;
        this.i++;
      }
      out += this.text.slice(start, this.i);
      const ch = this.peek();
      if (ch === -1) throw this.err("unterminated string");
      if (ch === 0x22) {
        this.i++;
        return out;
      }
      if (ch === 0x5c) {
        this.i++;
        const esc = this.peek();
        if (esc === -1) throw this.err("unterminated escape");
        this.i++;
        switch (esc) {
          case 0x22:
            out += '"';
            break;
          case 0x5c:
            out += "\\";
            break;
          case 0x2f:
            out += "/";
            break;
          case 0x62:
            out += "\b";
            break;
          case 0x66:
            out += "\f";
            break;
          case 0x6e:
            out += "\n";
            break;
          case 0x72:
            out += "\r";
            break;
          case 0x74:
            out += "\t";
            break;
          case 0x75: {
            const hi = this.hex4();
            if (hi >= 0xd800 && hi <= 0xdbff) {
              if (!this.text.startsWith("\\u", this.i)) {
                throw this.err("lone high surrogate in `\\u` escape");
              }
              this.i += 2;
              const lo = this.hex4();
              if (lo < 0xdc00 || lo > 0xdfff) {
                throw this.err("high surrogate not followed by a low surrogate");
              }
              const code = 0x10000 + ((hi - 0xd800) << 10) + (lo - 0xdc00);
              out += String.fromCodePoint(code);
            } else if (hi >= 0xdc00 && hi <= 0xdfff) {
              throw this.err("lone low surrogate in `\\u` escape");
            } else {
              out += String.fromCharCode(hi);
            }
            break;
          }
          default:
            this.i--;
            throw this.err("unknown escape");
        }
      } else {
        throw this.err("raw control character in string");
      }
    }
  }
}

export interface CatalogProduct {
  readonly sku: string;
  readonly category: string;
  readonly name: string;
  readonly manufacturer: string;
  readonly props: Record<string, Value>;
}

export interface Catalog {
  readonly catalog: string;
  readonly version: string;
  readonly manufacturer: string;
  readonly products: readonly CatalogProduct[];
}

export function asciiCmp(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

export function productEntityId(catalog: string, sku: string): string {
  return `${catalog}:${sku}`;
}

const MATERIAL_ONLY_KEYS = new Set<string>([
  "E",
  "G",
  "acoustic_rw",
  "base_color",
  "bearing_capacity",
  "color",
  "colour",
  "conductivity",
  "cost_rate",
  "cut_color",
  "density",
  "embodied_carbon",
  "fc",
  "fy",
  "hatch_pattern",
  "join_priority",
  "metallic",
  "roughness",
  "shgc",
  "solar_absorptance",
  "texture",
  "texture_scale",
  "transmission",
]);

export function productEntityProps(
  catalog: Catalog,
  product: CatalogProduct,
): Record<string, Value> {
  const out: Record<string, Value> = {
    catalog: catalog.catalog,
    catalog_version: catalog.version,
    sku: product.sku,
    category: product.category,
    name: product.name,
    manufacturer: product.manufacturer,
  };
  for (const key of Object.keys(product.props).sort(asciiCmp)) {
    if (MATERIAL_ONLY_KEYS.has(key)) continue;
    const val = product.props[key];
    if (val !== undefined) {
      out[key] = cloneValue(val);
    }
  }
  return out;
}

function asMembers(v: JsonVal, what: string): Map<string, JsonVal> {
  if (v.t !== "obj") {
    throw new Error(`${what} must be an object, found ${jsonTypeName(v)}`);
  }
  const map = new Map<string, JsonVal>();
  for (const [k, val] of v.v) {
    if (map.has(k)) {
      throw new Error(`duplicate key \`${k}\` in ${what}`);
    }
    map.set(k, val);
  }
  return map;
}

function reqString(obj: Map<string, JsonVal>, key: string): string {
  const val = obj.get(key);
  if (val === undefined) {
    throw new Error(`missing required field \`${key}\``);
  }
  if (val.t !== "str") {
    throw new Error(`\`${key}\` must be a string, found ${jsonTypeName(val)}`);
  }
  return val.v;
}

function reqNonEmptyString(obj: Map<string, JsonVal>, key: string): string {
  const s = reqString(obj, key);
  if (s.length === 0) {
    throw new Error(`\`${key}\` must not be empty`);
  }
  return s;
}

function parsePropValue(key: string, val: JsonVal): Value {
  if (val.t === "num") return val.v;
  if (val.t === "str") return val.v;
  if (val.t === "bool") return val.v;
  if (val.t === "arr") {
    const nums: number[] = [];
    for (const item of val.v) {
      if (item.t !== "num") {
        throw new Error(`prop \`${key}\` list elements must be numbers, found ${jsonTypeName(item)}`);
      }
      nums.push(item.v);
    }
    return nums;
  }
  throw new Error(
    `prop \`${key}\` must be a number, string, boolean or list of numbers, found ${jsonTypeName(val)}`,
  );
}

function checkColour(v: Value): void {
  if (typeof v !== "string") {
    throw new Error("prop `colour` must be a string (`#rrggbb` or a colour name)");
  }
  if (v.startsWith("#")) {
    if (!HEX_COLOUR_RE.test(v)) {
      throw new Error(`prop \`colour\` \`${v}\` is not a valid \`#rrggbb\` colour`);
    }
    return;
  }
  if (!NAMED_COLOUR_RE.test(v)) {
    throw new Error(`prop \`colour\` \`${v}\` must be \`#rrggbb\` or a named colour`);
  }
}

function checkCategoryProps(category: string, props: Record<string, Value>): void {
  if (category === "door" || category === "window") {
    for (const key of ["width", "height"] as const) {
      const v = props[key];
      if (v === undefined) {
        throw new Error(`${category} missing required prop \`${key}\``);
      }
      if (typeof v !== "number" || !Number.isFinite(v) || v <= 0) {
        throw new Error(`${category} prop \`${key}\` must be a positive number`);
      }
    }
  } else if (category === "furniture") {
    const size = props.size;
    if (size === undefined) {
      throw new Error("furniture missing required prop `size`");
    }
    if (!Array.isArray(size) || size.length !== 3) {
      throw new Error("furniture prop `size` must be a list of 3 positive numbers [width, depth, height]");
    }
    for (const item of size) {
      if (typeof item !== "number" || !Number.isFinite(item) || item <= 0) {
        throw new Error("furniture prop `size` entries must be positive numbers");
      }
    }
  }
}

function parseProduct(v: JsonVal, defaultManufacturer: string): CatalogProduct {
  const obj = asMembers(v, "product");
  const sku = reqString(obj, "sku");
  if (!SKU_RE.test(sku)) {
    throw new Error(`\`sku\` \`${sku}\` must match [A-Za-z0-9._-]+`);
  }
  const category = reqNonEmptyString(obj, "category");
  const name = reqNonEmptyString(obj, "name");

  let manufacturer = defaultManufacturer;
  const rawMfr = obj.get("manufacturer");
  if (rawMfr !== undefined) {
    if (rawMfr.t !== "str") {
      throw new Error(`\`manufacturer\` must be a string, found ${jsonTypeName(rawMfr)}`);
    }
    if (rawMfr.v.length === 0) {
      throw new Error("`manufacturer` must not be empty");
    }
    manufacturer = rawMfr.v;
  }

  const props: Record<string, Value> = {};
  const rawProps = obj.get("props");
  if (rawProps !== undefined) {
    const pm = asMembers(rawProps, "`props`");
    for (const [key, val] of pm) {
      if (key.startsWith("_")) {
        throw new Error(`prop \`${key}\` is reserved (keys starting with \`_\` are not allowed)`);
      }
      if (PRODUCT_META_KEYS.has(key)) {
        throw new Error(`prop \`${key}\` collides with a reserved Product field`);
      }
      const parsed = parsePropValue(key, val);
      if (key === "colour") {
        checkColour(parsed);
      }
      props[key] = parsed;
    }
  }

  checkCategoryProps(category, props);

  return { sku, category, name, manufacturer, props };
}

/**
 * Strictly parses and validates a `catalog.json` document using the same rules as `bim-catalog`
 * (spec/catalogs.md). Directory-name matching does not apply to standalone file uploads.
 */
export function parseCatalogJson(text: string): Catalog {
  const stripped = text.startsWith("\ufeff") ? text.slice(1) : text;
  let rootVal: JsonVal;
  try {
    rootVal = new StrictJsonParser(stripped).parseRoot();
  } catch (err) {
    const msg = err instanceof Error ? err.message : String(err);
    throw new Error(`malformed JSON: ${msg}`);
  }

  const root = asMembers(rootVal, "the top level");
  const catalog = reqString(root, "catalog");
  if (!CATALOG_NAME_RE.test(catalog)) {
    throw new Error(`catalogue name \`${catalog}\` must match [a-z][a-z0-9-]*`);
  }
  const version = reqNonEmptyString(root, "version");
  const manufacturer = reqNonEmptyString(root, "manufacturer");
  const rawProducts = root.get("products");
  if (rawProducts === undefined) {
    throw new Error("missing required field `products`");
  }
  if (rawProducts.t !== "arr") {
    throw new Error(`\`products\` must be an array, found ${jsonTypeName(rawProducts)}`);
  }

  const seenSkus = new Set<string>();
  const products: CatalogProduct[] = [];
  for (let idx = 0; idx < rawProducts.v.length; idx++) {
    let product: CatalogProduct;
    try {
      product = parseProduct(rawProducts.v[idx]!, manufacturer);
    } catch (err) {
      const msg = err instanceof Error ? err.message : String(err);
      throw new Error(`products[${idx}]: ${msg}`);
    }
    if (seenSkus.has(product.sku)) {
      throw new Error(`products[${idx}]: duplicate sku \`${product.sku}\``);
    }
    seenSkus.add(product.sku);
    products.push(product);
  }
  products.sort((a, b) => asciiCmp(a.sku, b.sku));

  return { catalog, version, manufacturer, products };
}

function strictValueEqual(a: Value | undefined, b: Value | undefined): boolean {
  if (a === b) return true;
  if (a === undefined || b === undefined) return false;
  if (typeof a !== typeof b) return false;
  if (isRefValue(a) && isRefValue(b)) return a.ref === b.ref;
  if (Array.isArray(a) && Array.isArray(b)) {
    if (a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!strictValueEqual(a[i], b[i])) return false;
    }
    return true;
  }
  return false;
}

function buildMaterialProps(product: CatalogProduct): Record<string, Value> | null {
  const out: Record<string, Value> = {};
  let hasAny = false;
  for (const colorKey of ["base_color", "colour", "color"] as const) {
    if (Object.prototype.hasOwnProperty.call(product.props, colorKey)) {
      out.base_color = cloneValue(product.props[colorKey]!);
      hasAny = true;
      break;
    }
  }
  for (const key of MATERIAL_ONLY_KEYS) {
    if (key === "base_color" || key === "colour" || key === "color") continue;
    if (Object.prototype.hasOwnProperty.call(product.props, key)) {
      out[key] = cloneValue(product.props[key]!);
      hasAny = true;
    }
  }
  if (!hasAny) return null;
  out.name = product.name;
  return out;
}

function upsertEntityOps(
  entities: ReadonlyMap<string, Entity>,
  id: string,
  kind: string,
  desired: Record<string, Value>,
): DocOp[] {
  const existing = entities.get(id);
  if (!existing) {
    return [{ op: "create", id, kind, props: desired }];
  }
  if (existing.kind !== kind) {
    throw new Error(`entity \`${id}\` already exists as a ${existing.kind}`);
  }
  const hasRemoved = Object.keys(existing.props).some(
    (k) => !k.startsWith("_") && !Object.prototype.hasOwnProperty.call(desired, k),
  );
  if (hasRemoved) {
    // bim-doc has no unset op; delete and recreate atomically in one transaction so
    // props removed from the catalogue disappear while Refs to `id` stay valid.
    return [
      { op: "delete", id },
      { op: "create", id, kind, props: desired },
    ];
  }
  const ops: DocOp[] = [];
  for (const key of Object.keys(desired).sort(asciiCmp)) {
    const value = desired[key]!;
    if (
      !Object.prototype.hasOwnProperty.call(existing.props, key) ||
      !strictValueEqual(existing.props[key], value)
    ) {
      ops.push({ op: "set", id, key, value: cloneValue(value) });
    }
  }
  return ops;
}

/**
 * Generates atomic `DocOp`s matching `bim catalog use <dir> <catalog>:<sku>` exactly
 * (including linked `Material` entity creation/update and idempotent updates).
 */
export function buildUseProductOps(
  entities: ReadonlyMap<string, Entity>,
  catalog: Catalog,
  product: CatalogProduct,
): { id: string; ops: DocOp[] } {
  const id = productEntityId(catalog.catalog, product.sku);
  const desired = productEntityProps(catalog, product);
  const ops: DocOp[] = [];
  const matProps = buildMaterialProps(product);
  if (matProps) {
    const matId = `${id}:mat`;
    ops.push(...upsertEntityOps(entities, matId, "Material", matProps));
    desired.material = { ref: matId };
  }
  ops.push(...upsertEntityOps(entities, id, "Product", desired));
  return { id, ops };
}

/**
 * Computes effective props for an entity: its own props win; missing keys are inherited
 * from its referenced `product` entity (spec/catalogs.md).
 */
export function getEffectiveEntityProps(
  entities: ReadonlyMap<string, Entity>,
  entity: Entity,
): { props: Record<string, Value>; inherited: Set<string> } {
  const props: Record<string, Value> = {};
  const inherited = new Set<string>();

  for (const [k, v] of Object.entries(entity.props)) {
    props[k] = v;
  }

  const productId = asRef(entity.props.product);
  if (productId) {
    const product = entities.get(productId);
    if (product && product.kind === "Product") {
      for (const [k, v] of Object.entries(product.props)) {
        if (k.startsWith("_")) continue;
        if (!Object.prototype.hasOwnProperty.call(entity.props, k)) {
          props[k] = v;
          inherited.add(k);
        }
      }
    }
  }

  return { props, inherited };
}

export function resolveFurnitureSize(
  entities: ReadonlyMap<string, Entity>,
  furniture: Entity,
): readonly [number, number, number] {
  const { props } = getEffectiveEntityProps(entities, furniture);
  const nums = asNumList(props.size);
  if (nums.length >= 3 && nums[0]! > 0 && nums[1]! > 0 && nums[2]! > 0) {
    return [nums[0]!, nums[1]!, nums[2]!];
  }
  return [1.0, 1.0, 0.8];
}

export function resolveProductAssignmentOps(
  entity: Entity,
  productId: string,
  category: string,
): { ops: DocOp[] } | { error: string } {
  const ref: Value = { ref: productId };
  const ops: DocOp[] = [];
  const pushIfChanged = (key: string): void => {
    if (!strictValueEqual(entity.props[key], ref)) {
      ops.push({ op: "set", id: entity.id, key, value: ref });
    }
  };

  if (category === "door" || category === "window") {
    if (entity.kind !== "Opening") {
      return { error: `Select an Opening to assign a ${category} product` };
    }
    const openingKind = asText(entity.props.kind, "");
    if (openingKind !== "" && openingKind !== category) {
      return { error: `Cannot assign ${category} product to ${openingKind} opening ${entity.id}` };
    }
    pushIfChanged("product");
    return { ops };
  }
  if (category === "wall_finish") {
    if (entity.kind !== "Wall") {
      return { error: "Select a Wall to assign a wall finish" };
    }
    pushIfChanged("finish_left");
    pushIfChanged("finish_right");
    return { ops };
  }
  if (category === "floor_finish") {
    if (entity.kind !== "Slab") {
      return { error: "Select a Slab to assign a floor finish" };
    }
    pushIfChanged("finish_top");
    return { ops };
  }
  if (category === "ceiling_finish") {
    if (entity.kind !== "Slab") {
      return { error: "Select a Slab to assign a ceiling finish" };
    }
    pushIfChanged("finish_bottom");
    return { ops };
  }
  if (category === "roof_covering") {
    if (entity.kind !== "Roof") {
      return { error: "Select a Roof to assign a roof covering" };
    }
    pushIfChanged("covering");
    return { ops };
  }
  if (category === "furniture") {
    if (entity.kind !== "Furniture") {
      return { error: "Use the Furniture tool to place furniture, or select an existing Furniture element" };
    }
    pushIfChanged("product");
    return { ops };
  }
  return { error: `Category \`${category}\` cannot be assigned directly to ${entity.kind}` };
}

const CATEGORY_LABELS: Record<string, string> = {
  door: "Doors",
  window: "Windows",
  furniture: "Furniture",
  wall_finish: "Wall Finishes",
  floor_finish: "Floor Finishes",
  ceiling_finish: "Ceiling Finishes",
  roof_covering: "Roof Coverings",
  material: "Materials",
};

export function formatCategoryLabel(category: string): string {
  const known = CATEGORY_LABELS[category];
  if (known) return known;
  return category
    .split("_")
    .filter(Boolean)
    .map((part) => part.charAt(0).toUpperCase() + part.slice(1))
    .join(" ");
}

const EXTRA_COLOUR_HEX: Record<string, string> = {
  slate: "#64748b",
  ochre: "#cc8428",
};

export function resolvePlanColour(colour: Value | undefined): string | null {
  if (typeof colour !== "string" || colour.length === 0) return null;
  if (HEX_COLOUR_RE.test(colour)) return colour;
  const lower = colour.toLowerCase();
  if (EXTRA_COLOUR_HEX[lower]) return EXTRA_COLOUR_HEX[lower];
  if (NAMED_COLOUR_RE.test(colour)) return colour;
  return null;
}
