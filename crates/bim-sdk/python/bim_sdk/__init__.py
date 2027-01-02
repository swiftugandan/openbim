"""Typed zero-dependency Python authoring SDK for OpenBIM schema-4 documents.

Usage:
    from bim_sdk import (
        ProjectBuilder, Ref, DisplayUnits, Texture, HatchPattern, LayerRole,
        OpeningKind, Swing, PanelStyle, RoofFraming, StairStructure,
        MepService, MepMedium, PortKind, rect_boundary,
    )
"""

from __future__ import annotations

from dataclasses import dataclass
from enum import StrEnum
import json
import math
from pathlib import Path
import subprocess
import tempfile
from typing import Any, Mapping, Sequence


class BimSdkError(ValueError):
    """Raised when an authored model fails client-side schema validation or CLI application."""


class DisplayUnits(StrEnum):
    MM = "mm"
    M = "m"
    FT_IN = "ft-in"


class Texture(StrEnum):
    NONE = "none"
    BRICK = "brick"
    SLATE = "slate"
    WOOD = "wood"
    CONCRETE = "concrete"
    PLASTER = "plaster"
    GRASS = "grass"
    TILE = "tile"


class HatchPattern(StrEnum):
    ANSI31 = "ansi31"
    BRICK = "brick"
    CONCRETE = "concrete"
    INSULATION = "insulation"
    WOOD = "wood"
    GLASS = "glass"
    STEEL = "steel"
    SOLID = "solid"


class LayerRole(StrEnum):
    CLADDING = "cladding"
    CAVITY = "cavity"
    INSULATION = "insulation"
    CORE = "core"
    FINISH_INT = "finish_int"


class OpeningKind(StrEnum):
    DOOR = "door"
    WINDOW = "window"


class Swing(StrEnum):
    LEFT_IN = "left_in"
    RIGHT_IN = "right_in"
    LEFT_OUT = "left_out"
    RIGHT_OUT = "right_out"
    DOUBLE = "double"
    SLIDING = "sliding"
    FIXED = "fixed"


class PanelStyle(StrEnum):
    SOLID = "solid"
    HALF_GLAZED = "half_glazed"
    FULL_GLAZED = "full_glazed"
    FRENCH = "french"


class StairStructure(StrEnum):
    WAIST_SLAB = "waist_slab"
    OPEN_RISER = "open_riser"
    SOLID = "solid"


class LandingSupport(StrEnum):
    CANTILEVER = "cantilever"
    WALL_ENCLOSURE = "wall_enclosure"
    COLUMNS = "columns"


class RailingSide(StrEnum):
    LEFT = "left"
    RIGHT = "right"
    BOTH = "both"


class RoofFraming(StrEnum):
    NONE = "none"
    RAFTERS = "rafters"
    TRUSSES = "trusses"


class FoundationKind(StrEnum):
    STRIP = "strip"
    PAD = "pad"


class GridBubbles(StrEnum):
    BOTH = "both"
    START = "start"
    END = "end"


class MepService(StrEnum):
    COLD_WATER = "cold_water"
    HOT_WATER = "hot_water"
    DRAINAGE = "drainage"
    SUPPLY_AIR = "supply_air"
    RETURN_AIR = "return_air"
    HEATING = "heating"
    ELECTRICAL = "electrical"


class MepMedium(StrEnum):
    WATER = "water"
    AIR = "air"
    ELECTRICITY = "electricity"


class PortKind(StrEnum):
    SOURCE = "source"
    SINK = "sink"
    JUNCTION = "junction"


class SegmentShape(StrEnum):
    ROUND = "round"
    RECT = "rect"


class ConstraintKind(StrEnum):
    COINCIDENT = "coincident"
    PARALLEL = "parallel"
    PERPENDICULAR = "perpendicular"
    DISTANCE = "distance"
    ANGLE = "angle"
    DATUM = "datum"
    ALIGN_GRID = "align_grid"
    EXPR = "expr"


class SectionDir(StrEnum):
    LEFT = "left"
    RIGHT = "right"


@dataclass(frozen=True)
class Ref:
    """Explicit entity reference serialized as ``{"ref": id}``."""

    id: str

    def __post_init__(self) -> None:
        if not isinstance(self.id, str) or not self.id:
            raise BimSdkError("Ref.id must be a non-empty string")

    def to_json(self) -> dict[str, str]:
        return {"ref": self.id}


def rect_boundary(x0: float, y0: float, x1: float, y1: float) -> list[tuple[float, float]]:
    """Returns 4 CCW corner points for an axis-aligned rectangle."""
    return [(x0, y0), (x1, y0), (x1, y1), (x0, y1)]


def identity_mat4() -> list[float]:
    """Column-major 4x4 identity matrix."""
    return [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        0.0, 0.0, 0.0, 1.0,
    ]


def translation_mat4(tx: float, ty: float, tz: float) -> list[float]:
    """Column-major 4x4 translation matrix."""
    return [
        1.0, 0.0, 0.0, 0.0,
        0.0, 1.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 0.0,
        float(tx), float(ty), float(tz), 1.0,
    ]


KERNEL_ONLY_KINDS = frozenset({"ConflictDiagnostic", "GeometryDiagnostic"})
MATERIAL_ONLY_PROPS = frozenset({
    "E", "G", "acoustic_rw", "base_color", "bearing_capacity", "color", "colour",
    "conductivity", "cost_rate", "cut_color", "density", "embodied_carbon", "fc", "fy",
    "hatch_pattern", "join_priority", "metallic", "roughness", "shgc", "solar_absorptance",
    "texture", "texture_scale", "transmission",
})

_ENUM_SETS: dict[str, frozenset[str]] = {
    "display_units": frozenset(e.value for e in DisplayUnits),
    "texture": frozenset(e.value for e in Texture),
    "hatch_pattern": frozenset(e.value for e in HatchPattern),
    "layer_role": frozenset(e.value for e in LayerRole),
    "opening_kind": frozenset(e.value for e in OpeningKind),
    "swing": frozenset(e.value for e in Swing),
    "panel_style": frozenset(e.value for e in PanelStyle),
    "stair_structure": frozenset(e.value for e in StairStructure),
    "support": frozenset(e.value for e in LandingSupport),
    "side": frozenset(e.value for e in RailingSide),
    "framing": frozenset(e.value for e in RoofFraming),
    "foundation_kind": frozenset(e.value for e in FoundationKind),
    "bubbles": frozenset(e.value for e in GridBubbles),
    "service": frozenset(e.value for e in MepService),
    "medium": frozenset(e.value for e in MepMedium),
    "port_kind": frozenset(e.value for e in PortKind),
    "seg_shape": frozenset(e.value for e in SegmentShape),
    "constraint_kind": frozenset(e.value for e in ConstraintKind),
    "direction": frozenset(e.value for e in SectionDir),
}

_LIFECYCLE_SPECS: dict[str, tuple[str, Any]] = {
    "phase_created": ("ref", ("Phase",)),
    "phase_demolished": ("ref", ("Phase",)),
    "design_option": ("ref", ("DesignOption",)),
    "wbs_task": ("ref", ("ScheduleTask",)),
}

# Exact mirror of crates/bim-schema/src/core.rs
_KIND_SPECS: dict[str, tuple[bool, bool, dict[str, tuple[bool, str, Any]]]] = {
    "Site": (True, True, {
        "name": (False, "text", None),
        "ground_elevation": (False, "num", None),
        "true_north_angle": (False, "num", None),
        "display_units": (False, "enum", "display_units"),
        "crs": (False, "text", None),
        "survey_point": (False, "list_num", (3, 3, None, None, None, False)),
        "project_base_point": (False, "list_num", (4, 4, None, None, None, False)),
        "latitude": (False, "num", (-90.0, 90.0, False, False)),
        "longitude": (False, "num", (-180.0, 180.0, False, False)),
        "terrain_vertices": (False, "list_num", (None, None, 3, None, None, False)),
        "terrain_triangles": (False, "list_num", (None, None, 3, 0.0, None, True)),
        "earth_depth": (False, "num", (0.0, None, False, False)),
        "material": (False, "ref", ("Material",)),
    }),
    "GradingPad": (True, True, {
        "site": (True, "ref", ("Site",)),
        "elevation": (True, "num", None),
        "boundary": (True, "list_num", (6, None, 2, None, None, False)),
        "batter_slope": (False, "num", (0.0, None, True, False)),
    }),
    "Level": (True, False, {
        "elevation": (True, "num", None),
        "name": (False, "text", None),
    }),
    "Material": (True, False, {
        "name": (True, "text", None),
        "density": (False, "num", (0.0, None, False, False)),
        "conductivity": (False, "num", (0.0, None, True, False)),
        "E": (False, "num", (0.0, None, True, False)),
        "G": (False, "num", (0.0, None, True, False)),
        "fy": (False, "num", (0.0, None, True, False)),
        "fc": (False, "num", (0.0, None, True, False)),
        "bearing_capacity": (False, "num", (0.0, None, True, False)),
        "embodied_carbon": (False, "num", (0.0, None, False, False)),
        "cost_rate": (False, "num", (0.0, None, False, False)),
        "acoustic_rw": (False, "num", (0.0, None, False, False)),
        "solar_absorptance": (False, "num", (0.0, 1.0, False, False)),
        "shgc": (False, "num", (0.0, 1.0, False, False)),
        "join_priority": (False, "num", (0.0, 1000.0, False, False)),
        "base_color": (False, "color", None),
        "roughness": (False, "num", (0.0, 1.0, False, False)),
        "metallic": (False, "num", (0.0, 1.0, False, False)),
        "transmission": (False, "num", (0.0, 1.0, False, False)),
        "texture": (False, "enum", "texture"),
        "texture_scale": (False, "num", (0.0, None, True, False)),
        "hatch_pattern": (False, "enum", "hatch_pattern"),
        "cut_color": (False, "color", None),
    }),
    "WallType": (True, False, {
        "layer_thickness": (True, "list_num", (1, None, None, 0.0, None, False)),
        "layer_material": (True, "list_ref", ("Material",)),
        "layer_role": (True, "list_enum", "layer_role"),
    }),
    "Wall": (True, True, {
        "level": (True, "ref", ("Level",)),
        "x1": (True, "num", None), "y1": (True, "num", None),
        "x2": (True, "num", None), "y2": (True, "num", None),
        "height": (True, "num", (0.0, None, True, False)),
        "type": (True, "ref", ("WallType",)),
        "base_offset": (False, "num", None),
        "arc_bulge": (False, "num", None),
        "slant_angle": (False, "num", None),
        "top_profile": (False, "list_num", (None, None, 2, None, None, False)),
        "top_attach": (False, "list_ref", ("Roof",)),
        "grid_a": (False, "ref", ("Grid",)),
        "grid_b": (False, "ref", ("Grid",)),
        "fire_rating": (False, "text", None),
        "finish_left": (False, "ref", ("Product",)),
        "finish_right": (False, "ref", ("Product",)),
    }),
    "Opening": (True, True, {
        "host": (True, "ref", ("Wall",)),
        "kind": (True, "enum", "opening_kind"),
        "tag": (False, "text", None),
        "offset": (True, "num", (0.0, None, False, False)),
        "sill": (True, "num", (0.0, None, False, False)),
        "width": (True, "num", (0.0, None, True, False)),
        "height": (True, "num", (0.0, None, True, False)),
        "product": (False, "ref", ("Product",)),
        "swing": (False, "enum", "swing"),
        "open_angle": (False, "num", None),
        "panel_style": (False, "enum", "panel_style"),
        "glazing_ratio": (False, "num", (0.0, 1.0, False, False)),
        "casement_sash": (False, "bool", None),
        "mullions_x": (False, "num", (0.0, None, False, True)),
        "mullions_y": (False, "num", (0.0, None, False, True)),
        "frame_width": (False, "num", (0.0, None, True, False)),
        "frame_depth": (False, "num", (0.0, None, True, False)),
        "sill_projection": (False, "num", (0.0, None, False, False)),
        "sill_material": (False, "ref", ("Material",)),
        "lintel": (False, "bool", None),
        "lintel_height": (False, "num", (0.0, None, True, False)),
        "lintel_material": (False, "ref", ("Material",)),
        "frame_material": (False, "ref", ("Material",)),
        "leaf_material": (False, "ref", ("Material",)),
        "glass_material": (False, "ref", ("Material",)),
        "fire_rating": (False, "text", None),
    }),
    "Slab": (True, True, {
        "level": (True, "ref", ("Level",)),
        "boundary": (True, "list_num", (6, None, 2, None, None, False)),
        "thickness": (True, "num", (0.0, None, True, False)),
        "slope": (False, "num", None),
        "slope_angle": (False, "num", None),
        "vertex_z_offsets": (False, "list_num", (None, None, None, None, None, False)),
        "material": (False, "ref", ("Material",)),
        "fire_rating": (False, "text", None),
        "finish_top": (False, "ref", ("Product",)),
        "finish_bottom": (False, "ref", ("Product",)),
    }),
    "SlabOpening": (True, True, {
        "host": (True, "ref", ("Slab",)),
        "boundary": (True, "list_num", (6, None, 2, None, None, False)),
    }),
    "CurtainWall": (True, True, {
        "level": (True, "ref", ("Level",)),
        "x1": (True, "num", None), "y1": (True, "num", None),
        "x2": (True, "num", None), "y2": (True, "num", None),
        "height": (True, "num", (0.0, None, True, False)),
        "u_spacing": (True, "num", (0.0, None, True, False)),
        "v_spacing": (True, "num", (0.0, None, True, False)),
        "mullion_width": (True, "num", (0.0, None, True, False)),
        "mullion_depth": (True, "num", (0.0, None, True, False)),
        "panel_thickness": (True, "num", (0.0, None, True, False)),
        "mullion_material": (False, "ref", ("Material",)),
        "glass_material": (False, "ref", ("Material",)),
    }),
    "Stair": (True, True, {
        "base": (True, "ref", ("Level",)),
        "top": (True, "ref", ("Level",)),
        "structure": (False, "enum", "stair_structure"),
        "waist_thickness": (False, "num", (0.0, None, True, False)),
        "material": (False, "ref", ("Material",)),
    }),
    "StairFlight": (True, True, {
        "stair": (True, "ref", ("Stair",)),
        "x": (True, "num", None), "y": (True, "num", None), "z": (False, "num", None),
        "angle": (True, "num", None),
        "width": (True, "num", (0.0, None, True, False)),
        "riser_count": (True, "num", (1.0, None, False, True)),
        "riser_height": (False, "num", (0.0, None, True, False)),
        "tread": (True, "num", (0.0, None, True, False)),
    }),
    "StairLanding": (True, True, {
        "stair": (True, "ref", ("Stair",)),
        "boundary": (True, "list_num", (6, None, 2, None, None, False)),
        "elevation": (True, "num", None),
        "thickness": (True, "num", (0.0, None, True, False)),
        "support": (False, "enum", "support"),
    }),
    "Railing": (True, True, {
        "level": (False, "ref", ("Level",)),
        "path": (False, "list_num", (6, None, 3, None, None, False)),
        "stair": (False, "ref", ("Stair",)),
        "side": (False, "enum", "side"),
        "height": (True, "num", (0.0, None, True, False)),
        "post_spacing": (False, "num", (0.0, None, True, False)),
        "rail_radius": (False, "num", (0.0, None, True, False)),
        "material": (False, "ref", ("Material",)),
    }),
    "Ramp": (True, True, {
        "base": (True, "ref", ("Level",)),
        "top": (True, "ref", ("Level",)),
        "x": (True, "num", None), "y": (True, "num", None),
        "angle": (True, "num", None),
        "width": (True, "num", (0.0, None, True, False)),
        "length": (True, "num", (0.0, None, True, False)),
        "material": (False, "ref", ("Material",)),
    }),
    "Roof": (True, True, {
        "level": (True, "ref", ("Level",)),
        "covering": (False, "ref", ("Product",)),
        "material": (False, "ref", ("Material",)),
        "fascia_depth": (False, "num", (0.0, None, False, False)),
        "soffit_width": (False, "num", (0.0, None, False, False)),
        "bargeboard_depth": (False, "num", (0.0, None, False, False)),
        "gutter": (False, "bool", None),
        "ridge_cap": (False, "bool", None),
        "downpipe": (False, "bool", None),
        "fascia_material": (False, "ref", ("Material",)),
        "soffit_material": (False, "ref", ("Material",)),
        "gutter_material": (False, "ref", ("Material",)),
        "framing": (False, "enum", "framing"),
        "rafter_spacing": (False, "num", (0.0, None, True, False)),
        "rafter_depth": (False, "num", (0.0, None, True, False)),
        "framing_material": (False, "ref", ("Material",)),
    }),
    "RoofPlane": (True, True, {
        "roof": (True, "ref", ("Roof",)),
        "boundary": (True, "list_num", (6, None, 2, None, None, False)),
        "slope": (True, "num", (0.0, None, False, False)),
        "angle": (True, "num", None),
        "thickness": (True, "num", (0.0, None, True, False)),
        "eave_elevation": (False, "num", None),
        "ridge_elevation": (False, "num", None),
        "anchor_edge": (False, "num", (0.0, None, False, True)),
        "vault_radius": (False, "num", (0.0, None, True, False)),
    }),
    "RoofOpening": (True, True, {
        "host": (True, "ref", ("Roof", "RoofPlane")),
        "boundary": (True, "list_num", (6, None, 2, None, None, False)),
    }),
    "Chimney": (True, True, {
        "level": (True, "ref", ("Level",)),
        "top": (False, "ref", ("Level",)),
        "height": (False, "num", (0.0, None, True, False)),
        "x": (True, "num", None), "y": (True, "num", None),
        "width": (True, "num", (0.0, None, True, False)),
        "depth": (True, "num", (0.0, None, True, False)),
        "coping_overhang": (False, "num", (0.0, None, False, False)),
        "flue_count": (False, "num", (0.0, None, False, True)),
        "flashing": (False, "bool", None),
        "material": (True, "ref", ("Material",)),
        "coping_material": (False, "ref", ("Material",)),
    }),
    "Foundation": (True, True, {
        "kind": (True, "enum", "foundation_kind"),
        "host": (True, "ref", ("Wall", "Column")),
        "width": (True, "num", (0.0, None, True, False)),
        "depth": (True, "num", (0.0, None, False, False)),
        "thickness": (True, "num", (0.0, None, True, False)),
        "stepped": (False, "bool", None),
        "material": (False, "ref", ("Material",)),
    }),
    "Column": (True, True, {
        "x": (True, "num", None), "y": (True, "num", None),
        "base": (True, "ref", ("Level",)),
        "top": (True, "ref", ("Level",)),
        "section_b": (True, "num", (0.0, None, True, False)),
        "section_h": (True, "num", (0.0, None, True, False)),
        "material": (True, "ref", ("Material",)),
    }),
    "Beam": (True, True, {
        "level": (True, "ref", ("Level",)),
        "x1": (True, "num", None), "y1": (True, "num", None),
        "x2": (True, "num", None), "y2": (True, "num", None),
        "section_b": (True, "num", (0.0, None, True, False)),
        "section_h": (True, "num", (0.0, None, True, False)),
        "material": (True, "ref", ("Material",)),
        "z_offset": (False, "num", None),
    }),
    "Support": (True, True, {
        "x": (True, "num", None), "y": (True, "num", None), "z": (True, "num", None),
        "ux": (True, "bool", None), "uy": (True, "bool", None), "uz": (True, "bool", None),
        "rx": (True, "bool", None), "ry": (True, "bool", None), "rz": (True, "bool", None),
    }),
    "PointLoad": (True, False, {
        "x": (False, "num", None), "y": (False, "num", None), "z": (False, "num", None),
        "snap_to": (False, "ref", ("Beam", "Column", "Wall")),
        "t": (False, "num", (0.0, 1.0, False, False)),
        "fx": (True, "num", None), "fy": (True, "num", None), "fz": (True, "num", None),
        "mx": (True, "num", None), "my": (True, "num", None), "mz": (True, "num", None),
        "case": (True, "text", None),
    }),
    "LineLoad": (True, False, {
        "host": (False, "ref", ("Beam", "Wall")),
        "x1": (False, "num", None), "y1": (False, "num", None), "z1": (False, "num", None),
        "x2": (False, "num", None), "y2": (False, "num", None), "z2": (False, "num", None),
        "fx": (True, "num", None), "fy": (True, "num", None), "fz": (True, "num", None),
        "case": (True, "text", None),
    }),
    "AreaLoad": (True, False, {
        "host": (True, "ref", ("Slab",)),
        "pressure": (True, "num", None),
        "case": (True, "text", None),
    }),
    "LoadCombination": (True, False, {
        "name": (True, "text", None),
        "cases": (True, "list_text", None),
        "factors": (True, "list_num", (None, None, None, None, None, False)),
    }),
    "Space": (True, True, {
        "level": (True, "ref", ("Level",)),
        "x": (True, "num", None), "y": (True, "num", None),
        "name": (True, "text", None),
        "use": (False, "text", None),
    }),
    "Furniture": (True, True, {
        "level": (True, "ref", ("Level",)),
        "x": (True, "num", None), "y": (True, "num", None),
        "angle": (True, "num", None),
        "product": (True, "ref", ("Product",)),
        "z_offset": (False, "num", None),
        "size": (False, "list_num", (3, 3, None, 0.0, None, False)),
    }),
    "Product": (False, False, {
        "catalog": (True, "text", None),
        "catalog_version": (True, "text", None),
        "sku": (True, "text", None),
        "category": (True, "text", None),
        "name": (True, "text", None),
        "manufacturer": (True, "text", None),
        "material": (False, "ref", ("Material",)),
        "geometry_template": (False, "text", None),
        "geometry_params": (False, "text", None),
        "geometry_parts": (False, "text", None),
        "plan_symbol": (False, "text", None),
    }),
    "Grid": (True, False, {
        "label": (True, "text", None),
        "x1": (True, "num", None), "y1": (True, "num", None),
        "x2": (True, "num", None), "y2": (True, "num", None),
        "bubbles": (False, "enum", "bubbles"),
    }),
    "Point": (True, False, {
        "x": (True, "num", None), "y": (True, "num", None), "z": (False, "num", None),
    }),
    "Constraint": (True, False, {
        "kind": (True, "enum", "constraint_kind"),
        "a": (True, "ref", ()),
        "b": (False, "ref", ()),
        "value": (False, "num", None),
        "expr": (False, "text", None),
    }),
    "Dimension": (True, False, {
        "a": (False, "ref", ()), "b": (False, "ref", ()),
        "view": (True, "text", None),
        "offset": (False, "num", None),
        "chain": (False, "list_ref", ("Point",)),
    }),
    "SectionMarker": (True, False, {
        "label": (True, "text", None),
        "x1": (True, "num", None), "y1": (True, "num", None),
        "x2": (True, "num", None), "y2": (True, "num", None),
        "direction": (False, "enum", "direction"),
        "sheet_ref": (False, "text", None),
        "view": (False, "text", None),
    }),
    "DetailMarker": (True, False, {
        "label": (True, "text", None),
        "view": (True, "text", None),
        "x": (True, "num", None), "y": (True, "num", None),
        "w": (True, "num", (0.0, None, True, False)),
        "h": (True, "num", (0.0, None, True, False)),
        "scale": (False, "num", (0.0, None, True, False)),
        "sheet_ref": (False, "text", None),
    }),
    "MepSystem": (True, False, {
        "name": (True, "text", None),
        "service": (True, "enum", "service"),
        "medium": (True, "enum", "medium"),
        "density": (False, "num", (0.0, None, True, False)),
        "viscosity": (False, "num", (0.0, None, True, False)),
    }),
    "Port": (True, True, {
        "system": (True, "ref", ("MepSystem",)),
        "x": (False, "num", None), "y": (False, "num", None), "z": (False, "num", None),
        "kind": (True, "enum", "port_kind"),
        "flow": (False, "num", None),
        "pressure": (False, "num", None),
    }),
    "Segment": (True, True, {
        "from": (True, "ref", ("Port",)),
        "to": (True, "ref", ("Port",)),
        "shape": (True, "enum", "seg_shape"),
        "diameter": (False, "num", (0.0, None, True, False)),
        "width": (False, "num", (0.0, None, True, False)),
        "height": (False, "num", (0.0, None, True, False)),
        "waypoints": (False, "list_num", (None, None, 3, None, None, False)),
        "slope": (False, "num", (0.0, None, False, False)),
        "invert_start": (False, "num", None),
        "invert_end": (False, "num", None),
        "fittings": (False, "list_text", None),
        "roughness": (True, "num", (0.0, None, False, False)),
        "minor_k": (False, "num", (0.0, None, False, False)),
        "service": (False, "enum", "service"),
        "material": (False, "ref", ("Material",)),
    }),
    "Panelboard": (True, True, {
        "system": (True, "ref", ("MepSystem",)),
        "level": (True, "ref", ("Level",)),
        "x": (True, "num", None), "y": (True, "num", None), "z": (True, "num", None),
        "voltage": (True, "num", (0.0, None, True, False)),
        "max_amps": (True, "num", (0.0, None, True, False)),
        "demand_factor": (False, "num", (0.0, 1.0, False, False)),
        "phases": (False, "num_enum", (1.0, 3.0)),
        "circuit_breaker_amps": (False, "num", (0.0, None, True, False)),
    }),
    "Circuit": (True, False, {
        "panel": (True, "ref", ("Panelboard",)),
        "voltage": (True, "num", (0.0, None, True, False)),
        "loads": (True, "list_ref", ("Port",)),
        "load_watts": (True, "list_num", (None, None, None, 0.0, None, False)),
        "conductor_area": (True, "num", (0.0, None, True, False)),
        "resistivity": (True, "num", (0.0, None, True, False)),
        "length": (True, "num", (0.0, None, False, False)),
    }),
    "Phase": (True, False, {
        "name": (True, "text", None),
        "order": (True, "num", None),
    }),
    "DesignOption": (True, False, {
        "name": (True, "text", None),
        "set": (True, "text", None),
        "is_primary": (False, "bool", None),
    }),
    "ScheduleTask": (True, False, {
        "wbs": (True, "text", None),
        "name": (True, "text", None),
        "start_day": (True, "num", None),
        "duration_days": (True, "num", (0.0, None, False, False)),
        "predecessors": (False, "list_ref", ("ScheduleTask",)),
    }),
    "ModelLink": (True, True, {
        "path": (True, "text_ne", None),
        "discipline": (True, "text", None),
        "transform": (False, "list_num", (16, 16, None, None, None, False)),
        "active": (False, "bool", None),
    }),
    "AssemblyDefinition": (True, False, {
        "name": (True, "text", None),
        "members": (True, "list_ref", ()),
    }),
    "AssemblyInstance": (True, True, {
        "definition": (True, "ref", ("AssemblyDefinition",)),
        "level": (False, "ref", ("Level",)),
        "transform": (True, "list_num", (16, 16, None, None, None, False)),
        "overrides": (False, "list_text", None),
    }),
    "Issue": (True, False, {
        "title": (True, "text", None),
        "status": (True, "text", None),
        "entities": (True, "list_ref", ()),
        "bcf_type": (False, "text", None),
        "bcf_date": (False, "text", None),
        "bcf_author": (False, "text", None),
        "bcf_description": (False, "text", None),
        "bcf_labels": (False, "list_text", None),
        "bcf_comments": (False, "any_list", None),
        "bcf_viewpoints": (False, "any_list", None),
    }),
    "Shape": (True, True, {
        "vertices": (True, "list_num", (None, None, 3, None, None, False)),
        "faces": (True, "any_list", None),
        "face_ids": (True, "list_num", (None, None, None, 0.0, None, True)),
        "edges": (True, "list_num", (None, None, 2, 0.0, None, True)),
        "transform": (False, "list_num", (16, 16, None, None, None, False)),
        "level": (False, "ref", ("Level",)),
        "face_materials": (False, "list_ref", ("Material",)),
        "classification": (False, "text", None),
    }),
}


def _to_ref(val: Ref | EntityHandle | str) -> Ref:
    if isinstance(val, Ref):
        return val
    if isinstance(val, EntityHandle):
        return val.ref()
    if isinstance(val, str):
        return Ref(val)
    raise BimSdkError(f"Expected Ref, EntityHandle, or str, got {type(val).__name__}")


def _unwrap_enum(val: Any) -> Any:
    return val.value if isinstance(val, StrEnum) else val


def _is_num(val: Any) -> bool:
    return isinstance(val, (int, float)) and not isinstance(val, bool)


def _check_num(kind: str, key: str, x: Any, spec: Any) -> None:
    if not _is_num(x):
        raise BimSdkError(f"{kind}.{key}: expected number, got {type(x).__name__}")
    xf = float(x)
    if not math.isfinite(xf):
        raise BimSdkError(f"{kind}.{key}: number must be finite")
    if spec is None:
        return
    lo, hi, min_excl, integer = spec
    if integer and (xf != math.trunc(xf) or abs(xf) > 9_007_199_254_740_992.0):
        raise BimSdkError(f"{kind}.{key}: expected integer, got {x}")
    if lo is not None and ((xf <= lo) if min_excl else (xf < lo)):
        op = ">" if min_excl else ">="
        raise BimSdkError(f"{kind}.{key}: value {x} must be {op} {lo}")
    if hi is not None and xf > hi:
        raise BimSdkError(f"{kind}.{key}: value {x} must be <= {hi}")


def _check_finite_nested(kind: str, key: str, val: Any) -> None:
    if _is_num(val):
        if not math.isfinite(float(val)):
            raise BimSdkError(f"{kind}.{key}: non-finite number")
    elif isinstance(val, list):
        for item in val:
            _check_finite_nested(kind, key, item)


def _serialize_val(val: Any) -> Any:
    if isinstance(val, Ref):
        return val.to_json()
    if isinstance(val, EntityHandle):
        return val.ref().to_json()
    if isinstance(val, StrEnum):
        return val.value
    if isinstance(val, list):
        return [_serialize_val(v) for v in val]
    if isinstance(val, tuple):
        return [_serialize_val(v) for v in val]
    return val


def _flatten_pairs(pts: Sequence[Sequence[float]]) -> list[float]:
    out: list[float] = []
    for p in pts:
        if len(p) != 2:
            raise BimSdkError("Boundary/profile points must be 2D (x, y) pairs")
        out.extend([float(p[0]), float(p[1])])
    return out


def _flatten_triples(pts: Sequence[Sequence[float]]) -> list[float]:
    out: list[float] = []
    for p in pts:
        if len(p) != 3:
            raise BimSdkError("3D points must be (x, y, z) triples")
        out.extend([float(p[0]), float(p[1]), float(p[2])])
    return out


def _validate_prop(kind: str, key: str, ftype: str, extra: Any, val: Any) -> None:
    if ftype == "num":
        _check_num(kind, key, val, extra)
    elif ftype == "num_enum":
        _check_num(kind, key, val, None)
        if float(val) not in extra:
            raise BimSdkError(f"{kind}.{key}: value {val} not in {extra}")
    elif ftype == "text":
        if not isinstance(val, str):
            raise BimSdkError(f"{kind}.{key}: expected str, got {type(val).__name__}")
    elif ftype == "text_ne":
        if not isinstance(val, str) or not val:
            raise BimSdkError(f"{kind}.{key}: expected non-empty str")
    elif ftype == "enum":
        if not isinstance(val, str) or val not in _ENUM_SETS[extra]:
            raise BimSdkError(f"{kind}.{key}: invalid value {val!r} (expected one of {sorted(_ENUM_SETS[extra])})")
    elif ftype == "bool":
        if not isinstance(val, bool):
            raise BimSdkError(f"{kind}.{key}: expected bool, got {type(val).__name__}")
    elif ftype == "ref":
        if not isinstance(val, Ref):
            raise BimSdkError(f"{kind}.{key}: expected Ref, got {type(val).__name__}")
    elif ftype == "color":
        if isinstance(val, str):
            if not val:
                raise BimSdkError(f"{kind}.{key}: colour string must not be empty")
        elif isinstance(val, list) and len(val) in (3, 4):
            for c in val:
                _check_num(kind, key, c, (0.0, 1.0, False, False))
        else:
            raise BimSdkError(f"{kind}.{key}: expected non-empty colour string or 3/4-float list")
    elif ftype == "list_num":
        if not isinstance(val, list):
            raise BimSdkError(f"{kind}.{key}: expected list of numbers")
        min_len, max_len, modulo, lo, hi, integer = extra
        if min_len is not None and len(val) < min_len:
            raise BimSdkError(f"{kind}.{key}: expected at least {min_len} items, got {len(val)}")
        if max_len is not None and len(val) > max_len:
            raise BimSdkError(f"{kind}.{key}: expected at most {max_len} items, got {len(val)}")
        if modulo is not None and len(val) % modulo != 0:
            raise BimSdkError(f"{kind}.{key}: length {len(val)} must be a multiple of {modulo}")
        for x in val:
            _check_num(kind, key, x, (lo, hi, False, integer))
    elif ftype == "list_text":
        if not isinstance(val, list) or not all(isinstance(x, str) for x in val):
            raise BimSdkError(f"{kind}.{key}: expected list of str")
    elif ftype == "list_ref":
        if not isinstance(val, list) or not all(isinstance(x, Ref) for x in val):
            raise BimSdkError(f"{kind}.{key}: expected list of Ref")
    elif ftype == "any_list":
        if not isinstance(val, list):
            raise BimSdkError(f"{kind}.{key}: expected list")
        _check_finite_nested(kind, key, val)


class EntityHandle:
    """Fluent handle wrapping an authored entity inside a :class:`ProjectBuilder`."""

    def __init__(self, builder: ProjectBuilder, entity_id: str, kind: str, props: dict[str, Any]) -> None:
        self._builder = builder
        self.id = entity_id
        self.kind = kind
        self._props = props

    def ref(self) -> Ref:
        return Ref(self.id)

    def set(self, key: str, value: Any) -> EntityHandle:
        if key.startswith("_"):
            raise BimSdkError(f"{self.id}: key `{key}` is reserved")
        self._props[key] = value
        return self

    def phase_created(self, phase: Ref | EntityHandle | str) -> EntityHandle:
        return self.set("phase_created", _to_ref(phase))

    def phase_demolished(self, phase: Ref | EntityHandle | str) -> EntityHandle:
        return self.set("phase_demolished", _to_ref(phase))

    def design_option(self, opt: Ref | EntityHandle | str) -> EntityHandle:
        return self.set("design_option", _to_ref(opt))

    def wbs_task(self, task: Ref | EntityHandle | str) -> EntityHandle:
        return self.set("wbs_task", _to_ref(task))

    def layer(self, thickness: float, material: Ref | EntityHandle | str, role: LayerRole | str) -> EntityHandle:
        """Appends one parallel layer to a ``WallType``."""
        if self.kind != "WallType":
            raise BimSdkError(f"layer() is only valid on WallType, not {self.kind}")
        self._props.setdefault("layer_thickness", []).append(float(thickness))
        self._props.setdefault("layer_material", []).append(_to_ref(material))
        self._props.setdefault("layer_role", []).append(_unwrap_enum(role))
        return self


class ProjectBuilder:
    """Typed fluent builder emitting strictly validated OpenBIM ``\"schema\": 4`` JSON ops."""

    def __init__(self) -> None:
        self._entities: list[EntityHandle] = []
        self._by_id: dict[str, EntityHandle] = {}

    def _add(self, entity_id: str, kind: str, props: Mapping[str, Any]) -> EntityHandle:
        if not isinstance(entity_id, str) or not entity_id:
            raise BimSdkError("Entity id must be a non-empty string")
        if entity_id in self._by_id:
            raise BimSdkError(f"Duplicate entity id `{entity_id}`")
        if kind in KERNEL_ONLY_KINDS:
            raise BimSdkError(f"Kind `{kind}` is kernel-materialized and cannot be authored")
        clean: dict[str, Any] = {}
        for k, v in props.items():
            if v is not None:
                clean[k] = _unwrap_enum(v)
        handle = EntityHandle(self, entity_id, kind, clean)
        self._entities.append(handle)
        self._by_id[entity_id] = handle
        return handle

    def site(
        self, entity_id: str, *, name: str | None = None, ground_elevation: float | None = None,
        true_north_angle: float | None = None, display_units: DisplayUnits | str | None = None,
        crs: str | None = None, survey_point: Sequence[float] | None = None,
        project_base_point: Sequence[float] | None = None, latitude: float | None = None,
        longitude: float | None = None, terrain_vertices: Sequence[Sequence[float]] | None = None,
        terrain_triangles: Sequence[Sequence[int]] | None = None, earth_depth: float | None = None,
        material: Ref | EntityHandle | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Site", {
            "name": name, "ground_elevation": ground_elevation, "true_north_angle": true_north_angle,
            "display_units": display_units, "crs": crs,
            "survey_point": list(survey_point) if survey_point is not None else None,
            "project_base_point": list(project_base_point) if project_base_point is not None else None,
            "latitude": latitude, "longitude": longitude,
            "terrain_vertices": _flatten_triples(terrain_vertices) if terrain_vertices is not None else None,
            "terrain_triangles": [int(i) for t in terrain_triangles for i in t] if terrain_triangles is not None else None,
            "earth_depth": earth_depth,
            "material": _to_ref(material) if material is not None else None,
        })

    def grading_pad(
        self, entity_id: str, site: Ref | EntityHandle | str, elevation: float,
        boundary: Sequence[Sequence[float]], *, batter_slope: float | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "GradingPad", {
            "site": _to_ref(site), "elevation": elevation,
            "boundary": _flatten_pairs(boundary), "batter_slope": batter_slope,
        })

    def level(self, entity_id: str, elevation: float, *, name: str | None = None) -> EntityHandle:
        return self._add(entity_id, "Level", {"elevation": elevation, "name": name})

    def material(
        self, entity_id: str, name: str, *, density: float | None = None, conductivity: float | None = None,
        E: float | None = None, G: float | None = None, fy: float | None = None, fc: float | None = None,
        bearing_capacity: float | None = None, embodied_carbon: float | None = None,
        cost_rate: float | None = None, acoustic_rw: float | None = None,
        solar_absorptance: float | None = None, shgc: float | None = None,
        join_priority: float | None = None, base_color: str | Sequence[float] | None = None,
        roughness: float | None = None, metallic: float | None = None, transmission: float | None = None,
        texture: Texture | str | None = None, texture_scale: float | None = None,
        hatch_pattern: HatchPattern | str | None = None, cut_color: str | Sequence[float] | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Material", {
            "name": name, "density": density, "conductivity": conductivity, "E": E, "G": G,
            "fy": fy, "fc": fc, "bearing_capacity": bearing_capacity, "embodied_carbon": embodied_carbon,
            "cost_rate": cost_rate, "acoustic_rw": acoustic_rw, "solar_absorptance": solar_absorptance,
            "shgc": shgc, "join_priority": join_priority,
            "base_color": list(base_color) if isinstance(base_color, (list, tuple)) else base_color,
            "roughness": roughness, "metallic": metallic, "transmission": transmission,
            "texture": texture, "texture_scale": texture_scale, "hatch_pattern": hatch_pattern,
            "cut_color": list(cut_color) if isinstance(cut_color, (list, tuple)) else cut_color,
        })

    def wall_type(self, entity_id: str) -> EntityHandle:
        return self._add(entity_id, "WallType", {})

    def wall_type_exterior(
        self,
        entity_id: str,
        core: tuple[float, Ref | EntityHandle | str],
        cladding: tuple[float, Ref | EntityHandle | str],
        *,
        insulation: tuple[float, Ref | EntityHandle | str] | None = None,
    ) -> EntityHandle:
        """Creates an exterior WallType ordered interior -> exterior (core -> insulation? -> cladding)."""
        thicknesses = [float(core[0])]
        materials = [_to_ref(core[1])]
        roles = [LayerRole.CORE.value]
        if insulation is not None:
            thicknesses.append(float(insulation[0]))
            materials.append(_to_ref(insulation[1]))
            roles.append(LayerRole.INSULATION.value)
        thicknesses.append(float(cladding[0]))
        materials.append(_to_ref(cladding[1]))
        roles.append(LayerRole.CLADDING.value)
        return self._add(entity_id, "WallType", {
            "layer_thickness": thicknesses,
            "layer_material": materials,
            "layer_role": roles,
        })

    def wall(
        self, entity_id: str, level: Ref | EntityHandle | str, start: Sequence[float],
        end: Sequence[float], height: float, wall_type: Ref | EntityHandle | str, *,
        base_offset: float | None = None, arc_bulge: float | None = None,
        slant_angle: float | None = None, top_profile: Sequence[Sequence[float]] | None = None,
        top_attach: Sequence[Ref | EntityHandle | str] | None = None,
        grid_a: Ref | EntityHandle | str | None = None, grid_b: Ref | EntityHandle | str | None = None,
        fire_rating: str | None = None, finish_left: Ref | EntityHandle | str | None = None,
        finish_right: Ref | EntityHandle | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Wall", {
            "level": _to_ref(level), "x1": start[0], "y1": start[1], "x2": end[0], "y2": end[1],
            "height": height, "type": _to_ref(wall_type), "base_offset": base_offset,
            "arc_bulge": arc_bulge, "slant_angle": slant_angle,
            "top_profile": _flatten_pairs(top_profile) if top_profile is not None else None,
            "top_attach": [_to_ref(r) for r in top_attach] if top_attach is not None else None,
            "grid_a": _to_ref(grid_a) if grid_a is not None else None,
            "grid_b": _to_ref(grid_b) if grid_b is not None else None,
            "fire_rating": fire_rating,
            "finish_left": _to_ref(finish_left) if finish_left is not None else None,
            "finish_right": _to_ref(finish_right) if finish_right is not None else None,
        })

    def opening(
        self, entity_id: str, host: Ref | EntityHandle | str, kind: OpeningKind | str,
        offset: float, sill: float, width: float, height: float, *,
        tag: str | None = None, product: Ref | EntityHandle | str | None = None,
        swing: Swing | str | None = None, open_angle: float | None = None,
        panel_style: PanelStyle | str | None = None, glazing_ratio: float | None = None,
        casement_sash: bool | None = None, mullions_x: int | None = None, mullions_y: int | None = None,
        frame_width: float | None = None, frame_depth: float | None = None,
        sill_projection: float | None = None, sill_material: Ref | EntityHandle | str | None = None,
        lintel: bool | None = None, lintel_height: float | None = None,
        lintel_material: Ref | EntityHandle | str | None = None,
        frame_material: Ref | EntityHandle | str | None = None,
        leaf_material: Ref | EntityHandle | str | None = None,
        glass_material: Ref | EntityHandle | str | None = None, fire_rating: str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Opening", {
            "host": _to_ref(host), "kind": kind, "tag": tag, "offset": offset, "sill": sill,
            "width": width, "height": height, "product": _to_ref(product) if product is not None else None,
            "swing": swing, "open_angle": open_angle, "panel_style": panel_style,
            "glazing_ratio": glazing_ratio, "casement_sash": casement_sash,
            "mullions_x": mullions_x, "mullions_y": mullions_y,
            "frame_width": frame_width, "frame_depth": frame_depth,
            "sill_projection": sill_projection,
            "sill_material": _to_ref(sill_material) if sill_material is not None else None,
            "lintel": lintel, "lintel_height": lintel_height,
            "lintel_material": _to_ref(lintel_material) if lintel_material is not None else None,
            "frame_material": _to_ref(frame_material) if frame_material is not None else None,
            "leaf_material": _to_ref(leaf_material) if leaf_material is not None else None,
            "glass_material": _to_ref(glass_material) if glass_material is not None else None,
            "fire_rating": fire_rating,
        })

    def slab(
        self, entity_id: str, level: Ref | EntityHandle | str, boundary: Sequence[Sequence[float]],
        thickness: float, *, slope: float | None = None, slope_angle: float | None = None,
        vertex_z_offsets: Sequence[float] | None = None,
        material: Ref | EntityHandle | str | None = None, fire_rating: str | None = None,
        finish_top: Ref | EntityHandle | str | None = None,
        finish_bottom: Ref | EntityHandle | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Slab", {
            "level": _to_ref(level), "boundary": _flatten_pairs(boundary), "thickness": thickness,
            "slope": slope, "slope_angle": slope_angle,
            "vertex_z_offsets": list(vertex_z_offsets) if vertex_z_offsets is not None else None,
            "material": _to_ref(material) if material is not None else None, "fire_rating": fire_rating,
            "finish_top": _to_ref(finish_top) if finish_top is not None else None,
            "finish_bottom": _to_ref(finish_bottom) if finish_bottom is not None else None,
        })

    def slab_opening(self, entity_id: str, host: Ref | EntityHandle | str, boundary: Sequence[Sequence[float]]) -> EntityHandle:
        return self._add(entity_id, "SlabOpening", {"host": _to_ref(host), "boundary": _flatten_pairs(boundary)})

    def curtain_wall(
        self, entity_id: str, level: Ref | EntityHandle | str, start: Sequence[float],
        end: Sequence[float], height: float, u_spacing: float, v_spacing: float,
        mullion_width: float, mullion_depth: float, panel_thickness: float, *,
        mullion_material: Ref | EntityHandle | str | None = None,
        glass_material: Ref | EntityHandle | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "CurtainWall", {
            "level": _to_ref(level), "x1": start[0], "y1": start[1], "x2": end[0], "y2": end[1],
            "height": height, "u_spacing": u_spacing, "v_spacing": v_spacing,
            "mullion_width": mullion_width, "mullion_depth": mullion_depth,
            "panel_thickness": panel_thickness,
            "mullion_material": _to_ref(mullion_material) if mullion_material is not None else None,
            "glass_material": _to_ref(glass_material) if glass_material is not None else None,
        })

    def stair(
        self, entity_id: str, base: Ref | EntityHandle | str, top: Ref | EntityHandle | str, *,
        structure: StairStructure | str | None = None, waist_thickness: float | None = None,
        material: Ref | EntityHandle | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Stair", {
            "base": _to_ref(base), "top": _to_ref(top), "structure": structure,
            "waist_thickness": waist_thickness,
            "material": _to_ref(material) if material is not None else None,
        })

    def stair_flight(
        self, entity_id: str, stair: Ref | EntityHandle | str, origin: Sequence[float],
        angle: float, width: float, riser_count: int, tread: float, *,
        z: float | None = None, riser_height: float | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "StairFlight", {
            "stair": _to_ref(stair), "x": origin[0], "y": origin[1], "z": z, "angle": angle,
            "width": width, "riser_count": riser_count, "riser_height": riser_height, "tread": tread,
        })

    def stair_landing(
        self, entity_id: str, stair: Ref | EntityHandle | str, boundary: Sequence[Sequence[float]],
        elevation: float, thickness: float, *, support: LandingSupport | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "StairLanding", {
            "stair": _to_ref(stair), "boundary": _flatten_pairs(boundary),
            "elevation": elevation, "thickness": thickness, "support": support,
        })

    def railing(
        self, entity_id: str, height: float, *, level: Ref | EntityHandle | str | None = None,
        path: Sequence[Sequence[float]] | None = None, stair: Ref | EntityHandle | str | None = None,
        side: RailingSide | str | None = None, post_spacing: float | None = None,
        rail_radius: float | None = None, material: Ref | EntityHandle | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Railing", {
            "height": height, "level": _to_ref(level) if level is not None else None,
            "path": _flatten_triples(path) if path is not None else None,
            "stair": _to_ref(stair) if stair is not None else None, "side": side,
            "post_spacing": post_spacing, "rail_radius": rail_radius,
            "material": _to_ref(material) if material is not None else None,
        })

    def ramp(
        self, entity_id: str, base: Ref | EntityHandle | str, top: Ref | EntityHandle | str,
        origin: Sequence[float], angle: float, width: float, length: float, *,
        material: Ref | EntityHandle | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Ramp", {
            "base": _to_ref(base), "top": _to_ref(top), "x": origin[0], "y": origin[1],
            "angle": angle, "width": width, "length": length,
            "material": _to_ref(material) if material is not None else None,
        })

    def roof(
        self, entity_id: str, level: Ref | EntityHandle | str, *,
        covering: Ref | EntityHandle | str | None = None,
        material: Ref | EntityHandle | str | None = None,
        fascia_depth: float | None = None, soffit_width: float | None = None,
        bargeboard_depth: float | None = None, gutter: bool | None = None,
        ridge_cap: bool | None = None, downpipe: bool | None = None,
        fascia_material: Ref | EntityHandle | str | None = None,
        soffit_material: Ref | EntityHandle | str | None = None,
        gutter_material: Ref | EntityHandle | str | None = None,
        framing: RoofFraming | str | None = None, rafter_spacing: float | None = None,
        rafter_depth: float | None = None, framing_material: Ref | EntityHandle | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Roof", {
            "level": _to_ref(level), "covering": _to_ref(covering) if covering is not None else None,
            "material": _to_ref(material) if material is not None else None,
            "fascia_depth": fascia_depth, "soffit_width": soffit_width,
            "bargeboard_depth": bargeboard_depth, "gutter": gutter, "ridge_cap": ridge_cap,
            "downpipe": downpipe,
            "fascia_material": _to_ref(fascia_material) if fascia_material is not None else None,
            "soffit_material": _to_ref(soffit_material) if soffit_material is not None else None,
            "gutter_material": _to_ref(gutter_material) if gutter_material is not None else None,
            "framing": framing, "rafter_spacing": rafter_spacing, "rafter_depth": rafter_depth,
            "framing_material": _to_ref(framing_material) if framing_material is not None else None,
        })

    def roof_plane(
        self, entity_id: str, roof: Ref | EntityHandle | str, boundary: Sequence[Sequence[float]],
        slope: float, angle: float, thickness: float, *,
        eave_elevation: float | None = None, ridge_elevation: float | None = None,
        anchor_edge: int | None = None, vault_radius: float | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "RoofPlane", {
            "roof": _to_ref(roof), "boundary": _flatten_pairs(boundary), "slope": slope,
            "angle": angle, "thickness": thickness, "eave_elevation": eave_elevation,
            "ridge_elevation": ridge_elevation, "anchor_edge": anchor_edge, "vault_radius": vault_radius,
        })

    def roof_plane_from_eave(
        self, entity_id: str, roof: Ref | EntityHandle | str, boundary: Sequence[Sequence[float]],
        eave_elevation: float, slope: float, angle: float, thickness: float,
    ) -> EntityHandle:
        """Creates a RoofPlane with boundary rotated so its lowest eave edge along angle is edge 0."""
        pts = [(float(p[0]), float(p[1])) for p in boundary]
        if len(pts) >= 3 and slope > 0.0:
            ca, sa = math.cos(angle), math.sin(angle)
            projs = [x * ca + y * sa for x, y in pts]
            n = len(pts)
            best = min(range(n), key=lambda i: (max(projs[i], projs[(i + 1) % n]), i))
            pts = pts[best:] + pts[:best]
        return self.roof_plane(
            entity_id, roof, pts, slope, angle, thickness,
            eave_elevation=eave_elevation, anchor_edge=0,
        )

    def roof_opening(self, entity_id: str, host: Ref | EntityHandle | str, boundary: Sequence[Sequence[float]]) -> EntityHandle:
        return self._add(entity_id, "RoofOpening", {"host": _to_ref(host), "boundary": _flatten_pairs(boundary)})

    def chimney(
        self, entity_id: str, level: Ref | EntityHandle | str, pos: Sequence[float],
        width: float, depth: float, material: Ref | EntityHandle | str, *,
        top: Ref | EntityHandle | str | None = None, height: float | None = None,
        coping_overhang: float | None = None, flue_count: int | None = None,
        flashing: bool | None = None, coping_material: Ref | EntityHandle | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Chimney", {
            "level": _to_ref(level), "top": _to_ref(top) if top is not None else None,
            "height": height, "x": pos[0], "y": pos[1], "width": width, "depth": depth,
            "coping_overhang": coping_overhang, "flue_count": flue_count, "flashing": flashing,
            "material": _to_ref(material),
            "coping_material": _to_ref(coping_material) if coping_material is not None else None,
        })

    def foundation(
        self, entity_id: str, kind: FoundationKind | str, host: Ref | EntityHandle | str,
        width: float, depth: float, thickness: float, *, stepped: bool | None = None,
        material: Ref | EntityHandle | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Foundation", {
            "kind": kind, "host": _to_ref(host), "width": width, "depth": depth,
            "thickness": thickness, "stepped": stepped,
            "material": _to_ref(material) if material is not None else None,
        })

    def column(
        self, entity_id: str, pos: Sequence[float], base: Ref | EntityHandle | str,
        top: Ref | EntityHandle | str, section_b: float, section_h: float,
        material: Ref | EntityHandle | str,
    ) -> EntityHandle:
        return self._add(entity_id, "Column", {
            "x": pos[0], "y": pos[1], "base": _to_ref(base), "top": _to_ref(top),
            "section_b": section_b, "section_h": section_h, "material": _to_ref(material),
        })

    def beam(
        self, entity_id: str, level: Ref | EntityHandle | str, start: Sequence[float],
        end: Sequence[float], section_b: float, section_h: float,
        material: Ref | EntityHandle | str, *, z_offset: float | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Beam", {
            "level": _to_ref(level), "x1": start[0], "y1": start[1], "x2": end[0], "y2": end[1],
            "section_b": section_b, "section_h": section_h, "material": _to_ref(material),
            "z_offset": z_offset,
        })

    def support(
        self, entity_id: str, pos: Sequence[float], trans: Sequence[bool], rot: Sequence[bool],
    ) -> EntityHandle:
        return self._add(entity_id, "Support", {
            "x": pos[0], "y": pos[1], "z": pos[2],
            "ux": trans[0], "uy": trans[1], "uz": trans[2],
            "rx": rot[0], "ry": rot[1], "rz": rot[2],
        })

    def point_load(
        self, entity_id: str, force: Sequence[float], moment: Sequence[float], case: str, *,
        at: Sequence[float] | None = None, snap_to: Ref | EntityHandle | str | None = None,
        t: float | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "PointLoad", {
            "x": at[0] if at is not None else None,
            "y": at[1] if at is not None else None,
            "z": at[2] if at is not None else None,
            "snap_to": _to_ref(snap_to) if snap_to is not None else None, "t": t,
            "fx": force[0], "fy": force[1], "fz": force[2],
            "mx": moment[0], "my": moment[1], "mz": moment[2], "case": case,
        })

    def line_load(
        self, entity_id: str, force: Sequence[float], case: str, *,
        host: Ref | EntityHandle | str | None = None,
        start: Sequence[float] | None = None, end: Sequence[float] | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "LineLoad", {
            "host": _to_ref(host) if host is not None else None,
            "x1": start[0] if start is not None else None,
            "y1": start[1] if start is not None else None,
            "z1": start[2] if start is not None else None,
            "x2": end[0] if end is not None else None,
            "y2": end[1] if end is not None else None,
            "z2": end[2] if end is not None else None,
            "fx": force[0], "fy": force[1], "fz": force[2], "case": case,
        })

    def area_load(self, entity_id: str, host: Ref | EntityHandle | str, pressure: float, case: str) -> EntityHandle:
        return self._add(entity_id, "AreaLoad", {"host": _to_ref(host), "pressure": pressure, "case": case})

    def load_combination(self, entity_id: str, name: str, cases: Sequence[str], factors: Sequence[float]) -> EntityHandle:
        return self._add(entity_id, "LoadCombination", {
            "name": name, "cases": list(cases), "factors": list(factors),
        })

    def space(
        self, entity_id: str, level: Ref | EntityHandle | str, pos: Sequence[float], name: str, *,
        use: str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Space", {
            "level": _to_ref(level), "x": pos[0], "y": pos[1], "name": name, "use": use,
        })

    def furniture(
        self, entity_id: str, level: Ref | EntityHandle | str, pos: Sequence[float], angle: float,
        product: Ref | EntityHandle | str, *, z_offset: float | None = None,
        size: Sequence[float] | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Furniture", {
            "level": _to_ref(level), "x": pos[0], "y": pos[1], "angle": angle,
            "product": _to_ref(product), "z_offset": z_offset,
            "size": list(size) if size is not None else None,
        })

    def product(
        self, entity_id: str, catalog: str, catalog_version: str, sku: str,
        category: str, name: str, manufacturer: str, *,
        material: Ref | EntityHandle | str | None = None,
        geometry_template: str | None = None, geometry_params: str | None = None,
        geometry_parts: str | None = None, plan_symbol: str | None = None,
        extra: Mapping[str, Any] | None = None,
    ) -> EntityHandle:
        props: dict[str, Any] = {
            "catalog": catalog, "catalog_version": catalog_version, "sku": sku,
            "category": category, "name": name, "manufacturer": manufacturer,
            "material": _to_ref(material) if material is not None else None,
            "geometry_template": geometry_template, "geometry_params": geometry_params,
            "geometry_parts": geometry_parts, "plan_symbol": plan_symbol,
        }
        if extra:
            props.update(extra)
        return self._add(entity_id, "Product", props)

    def grid(
        self, entity_id: str, label: str, start: Sequence[float], end: Sequence[float], *,
        bubbles: GridBubbles | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Grid", {
            "label": label, "x1": start[0], "y1": start[1], "x2": end[0], "y2": end[1], "bubbles": bubbles,
        })

    def point(self, entity_id: str, x: float, y: float, *, z: float | None = None) -> EntityHandle:
        return self._add(entity_id, "Point", {"x": x, "y": y, "z": z})

    def constraint(
        self, entity_id: str, kind: ConstraintKind | str, a: Ref | EntityHandle | str, *,
        b: Ref | EntityHandle | str | None = None, value: float | None = None, expr: str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Constraint", {
            "kind": kind, "a": _to_ref(a), "b": _to_ref(b) if b is not None else None,
            "value": value, "expr": expr,
        })

    def dimension(
        self, entity_id: str, view: str, *, a: Ref | EntityHandle | str | None = None,
        b: Ref | EntityHandle | str | None = None, offset: float | None = None,
        chain: Sequence[Ref | EntityHandle | str] | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Dimension", {
            "view": view, "a": _to_ref(a) if a is not None else None,
            "b": _to_ref(b) if b is not None else None, "offset": offset,
            "chain": [_to_ref(p) for p in chain] if chain is not None else None,
        })

    def section_marker(
        self, entity_id: str, label: str, start: Sequence[float], end: Sequence[float], *,
        direction: SectionDir | str | None = None, sheet_ref: str | None = None, view: str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "SectionMarker", {
            "label": label, "x1": start[0], "y1": start[1], "x2": end[0], "y2": end[1],
            "direction": direction, "sheet_ref": sheet_ref, "view": view,
        })

    def detail_marker(
        self, entity_id: str, label: str, view: str, origin: Sequence[float], w: float, h: float, *,
        scale: float | None = None, sheet_ref: str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "DetailMarker", {
            "label": label, "view": view, "x": origin[0], "y": origin[1],
            "w": w, "h": h, "scale": scale, "sheet_ref": sheet_ref,
        })

    def mep_system(
        self, entity_id: str, name: str, service: MepService | str, medium: MepMedium | str, *,
        density: float | None = None, viscosity: float | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "MepSystem", {
            "name": name, "service": service, "medium": medium,
            "density": density, "viscosity": viscosity,
        })

    def port(
        self, entity_id: str, system: Ref | EntityHandle | str, kind: PortKind | str, *,
        at: Sequence[float] | None = None, flow: float | None = None, pressure: float | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Port", {
            "system": _to_ref(system), "kind": kind,
            "x": at[0] if at is not None else None,
            "y": at[1] if at is not None else None,
            "z": at[2] if at is not None else None,
            "flow": flow, "pressure": pressure,
        })

    def segment(
        self, entity_id: str, from_port: Ref | EntityHandle | str, to_port: Ref | EntityHandle | str,
        shape: SegmentShape | str, roughness: float, *,
        diameter: float | None = None, width: float | None = None, height: float | None = None,
        waypoints: Sequence[Sequence[float]] | None = None, slope: float | None = None,
        invert_start: float | None = None, invert_end: float | None = None,
        fittings: Sequence[str] | None = None, minor_k: float | None = None,
        service: MepService | str | None = None, material: Ref | EntityHandle | str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Segment", {
            "from": _to_ref(from_port), "to": _to_ref(to_port), "shape": shape,
            "roughness": roughness, "diameter": diameter, "width": width, "height": height,
            "waypoints": _flatten_triples(waypoints) if waypoints is not None else None,
            "slope": slope, "invert_start": invert_start, "invert_end": invert_end,
            "fittings": list(fittings) if fittings is not None else None,
            "minor_k": minor_k, "service": service,
            "material": _to_ref(material) if material is not None else None,
        })

    def panelboard(
        self, entity_id: str, system: Ref | EntityHandle | str, level: Ref | EntityHandle | str,
        pos: Sequence[float], voltage: float, max_amps: float, *,
        demand_factor: float | None = None, phases: int | None = None,
        circuit_breaker_amps: float | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Panelboard", {
            "system": _to_ref(system), "level": _to_ref(level),
            "x": pos[0], "y": pos[1], "z": pos[2],
            "voltage": voltage, "max_amps": max_amps, "demand_factor": demand_factor,
            "phases": phases, "circuit_breaker_amps": circuit_breaker_amps,
        })

    def circuit(
        self, entity_id: str, panel: Ref | EntityHandle | str, voltage: float,
        loads: Sequence[Ref | EntityHandle | str], load_watts: Sequence[float],
        conductor_area: float, resistivity: float, length: float,
    ) -> EntityHandle:
        return self._add(entity_id, "Circuit", {
            "panel": _to_ref(panel), "voltage": voltage,
            "loads": [_to_ref(ld) for ld in loads], "load_watts": list(load_watts),
            "conductor_area": conductor_area, "resistivity": resistivity, "length": length,
        })

    def phase(self, entity_id: str, name: str, order: float) -> EntityHandle:
        return self._add(entity_id, "Phase", {"name": name, "order": order})

    def design_option(
        self, entity_id: str, name: str, option_set: str, *, is_primary: bool | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "DesignOption", {
            "name": name, "set": option_set, "is_primary": is_primary,
        })

    def schedule_task(
        self, entity_id: str, wbs: str, name: str, start_day: float, duration_days: float, *,
        predecessors: Sequence[Ref | EntityHandle | str] | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "ScheduleTask", {
            "wbs": wbs, "name": name, "start_day": start_day, "duration_days": duration_days,
            "predecessors": [_to_ref(p) for p in predecessors] if predecessors is not None else None,
        })

    def model_link(
        self, entity_id: str, path: str, discipline: str, *,
        transform: Sequence[float] | None = None, active: bool | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "ModelLink", {
            "path": path, "discipline": discipline,
            "transform": list(transform) if transform is not None else None, "active": active,
        })

    def assembly_definition(
        self, entity_id: str, name: str, members: Sequence[Ref | EntityHandle | str],
    ) -> EntityHandle:
        return self._add(entity_id, "AssemblyDefinition", {
            "name": name, "members": [_to_ref(m) for m in members],
        })

    def assembly_instance(
        self, entity_id: str, definition: Ref | EntityHandle | str, transform: Sequence[float], *,
        level: Ref | EntityHandle | str | None = None, overrides: Sequence[str] | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "AssemblyInstance", {
            "definition": _to_ref(definition), "transform": list(transform),
            "level": _to_ref(level) if level is not None else None,
            "overrides": list(overrides) if overrides is not None else None,
        })

    def issue(
        self, entity_id: str, title: str, status: str, entities: Sequence[Ref | EntityHandle | str], *,
        bcf_type: str | None = None, bcf_date: str | None = None, bcf_author: str | None = None,
        bcf_description: str | None = None, bcf_labels: Sequence[str] | None = None,
        bcf_comments: Sequence[Any] | None = None, bcf_viewpoints: Sequence[Any] | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Issue", {
            "title": title, "status": status, "entities": [_to_ref(e) for e in entities],
            "bcf_type": bcf_type, "bcf_date": bcf_date, "bcf_author": bcf_author,
            "bcf_description": bcf_description,
            "bcf_labels": list(bcf_labels) if bcf_labels is not None else None,
            "bcf_comments": list(bcf_comments) if bcf_comments is not None else None,
            "bcf_viewpoints": list(bcf_viewpoints) if bcf_viewpoints is not None else None,
        })

    def shape(
        self, entity_id: str, vertices: Sequence[Sequence[float]], faces: Sequence[Any],
        face_ids: Sequence[int], edges: Sequence[Sequence[int]], *,
        transform: Sequence[float] | None = None, level: Ref | EntityHandle | str | None = None,
        face_materials: Sequence[Ref | EntityHandle | str] | None = None,
        classification: str | None = None,
    ) -> EntityHandle:
        return self._add(entity_id, "Shape", {
            "vertices": _flatten_triples(vertices), "faces": list(faces),
            "face_ids": list(face_ids),
            "edges": [int(i) for e in edges for i in e],
            "transform": list(transform) if transform is not None else None,
            "level": _to_ref(level) if level is not None else None,
            "face_materials": [_to_ref(m) for m in face_materials] if face_materials is not None else None,
            "classification": classification,
        })

    def extension(self, entity_id: str, kind: str, props: Mapping[str, Any] | None = None) -> EntityHandle:
        if ":" not in kind:
            raise BimSdkError(f"Extension kind `{kind}` must be `<package>:<Kind>`")
        return self._add(entity_id, kind, props or {})

    def validate(self) -> None:
        """Runs strict client-side schema validation mirroring ``bim-schema``."""
        for ent in self._entities:
            if ":" in ent.kind:
                for k, v in ent._props.items():
                    if k.startswith("_"):
                        raise BimSdkError(f"{ent.id}: key `{k}` is reserved")
                    _check_finite_nested(ent.kind, k, v)
                continue
            spec = _KIND_SPECS.get(ent.kind)
            if spec is None:
                raise BimSdkError(f"{ent.id}: unknown core kind `{ent.kind}`")
            closed, physical, prop_specs = spec
            for k, v in ent._props.items():
                if k.startswith("_"):
                    raise BimSdkError(f"{ent.id}: key `{k}` is reserved")
                if k in prop_specs:
                    _, ftype, extra = prop_specs[k]
                    _validate_prop(ent.kind, k, ftype, extra, v)
                    if ftype == "ref" and extra:
                        target = self._by_id.get(v.id)
                        if target is not None and target.kind not in extra:
                            raise BimSdkError(
                                f"{ent.id}.{k}: must reference {' or '.join(extra)}, got `{target.kind}`"
                            )
                    elif ftype == "list_ref" and extra:
                        for r in v:
                            target = self._by_id.get(r.id)
                            if target is not None and target.kind not in extra:
                                raise BimSdkError(
                                    f"{ent.id}.{k}: must reference {' or '.join(extra)}, got `{target.kind}`"
                                )
                elif physical and k in _LIFECYCLE_SPECS:
                    ftype, extra = _LIFECYCLE_SPECS[k]
                    _validate_prop(ent.kind, k, ftype, extra, v)
                    target = self._by_id.get(v.id)
                    if target is not None and target.kind not in extra:
                        raise BimSdkError(f"{ent.id}.{k}: must reference {extra[0]}, got `{target.kind}`")
                elif not closed and ent.kind == "Product":
                    if k in MATERIAL_ONLY_PROPS:
                        raise BimSdkError(f"{ent.id}.{k}: material-only prop belongs on `Material`")
                    if _is_num(v):
                        _check_num("Product", k, v, None)
                    elif isinstance(v, (str, bool)):
                        pass
                    elif isinstance(v, list) and all(_is_num(x) and math.isfinite(float(x)) for x in v):
                        pass
                    else:
                        raise BimSdkError(f"{ent.id}.{k}: Product extension bag allows only num, str, bool, or list[num]")
                else:
                    raise BimSdkError(f"{ent.id}: kind `{ent.kind}` declares no prop `{k}`")

            for pname, (required, _, _) in prop_specs.items():
                if required and pname not in ent._props:
                    raise BimSdkError(f"{ent.id}: kind `{ent.kind}` missing required prop `{pname}`")

            if ent.kind == "WallType":
                lt = len(ent._props["layer_thickness"])
                lm = len(ent._props["layer_material"])
                lr = len(ent._props["layer_role"])
                if lm != lt or lr != lt:
                    raise BimSdkError(f"{ent.id}: WallType layer_thickness ({lt}), layer_material ({lm}), and layer_role ({lr}) lengths must match")
            elif ent.kind == "RoofPlane":
                if "eave_elevation" in ent._props and "ridge_elevation" in ent._props:
                    raise BimSdkError(f"{ent.id}: RoofPlane eave_elevation and ridge_elevation are mutually exclusive")

    def to_ops_dict(self) -> dict[str, Any]:
        """Validates and returns the ``{\"schema\": 4, \"ops\": [...]}`` dictionary."""
        self.validate()
        ops = [
            {
                "op": "create",
                "id": ent.id,
                "kind": ent.kind,
                "props": {k: _serialize_val(v) for k, v in ent._props.items()},
            }
            for ent in self._entities
        ]
        return {"schema": 4, "ops": ops}

    def to_ops_json(self, *, indent: int | None = None) -> str:
        """Validates and serializes exact ``\"schema\": 4`` JSON ops."""
        return json.dumps(self.to_ops_dict(), indent=indent)

    def build_into(self, project_dir: str | Path, bim_bin: str | Path = "bim", *, init: bool = True) -> None:
        """Validates, initializes (if requested), and applies ops atomically into ``project_dir``."""
        target = Path(project_dir)
        payload = self.to_ops_json(indent=2)
        if init and not (target / "doc.oplog").exists():
            res = subprocess.run([str(bim_bin), "init", str(target)], capture_output=True, text=True)
            if res.returncode != 0:
                raise BimSdkError(f"bim init failed ({res.returncode}): {res.stderr.strip()}")
        with tempfile.NamedTemporaryFile("w", suffix=".json", delete=False, encoding="utf-8") as tmp:
            tmp.write(payload)
            tmp_path = Path(tmp.name)
        try:
            res = subprocess.run([str(bim_bin), "apply", str(target), str(tmp_path)], capture_output=True, text=True)
            if res.returncode != 0:
                raise BimSdkError(f"bim apply failed ({res.returncode}): {res.stderr.strip()}")
        finally:
            tmp_path.unlink(missing_ok=True)


__all__ = [
    "BimSdkError",
    "ConstraintKind",
    "DisplayUnits",
    "EntityHandle",
    "FoundationKind",
    "GridBubbles",
    "HatchPattern",
    "LandingSupport",
    "LayerRole",
    "MepMedium",
    "MepService",
    "OpeningKind",
    "PanelStyle",
    "PortKind",
    "ProjectBuilder",
    "RailingSide",
    "Ref",
    "RoofFraming",
    "SectionDir",
    "SegmentShape",
    "StairStructure",
    "Swing",
    "Texture",
    "identity_mat4",
    "rect_boundary",
    "translation_mat4",
]
