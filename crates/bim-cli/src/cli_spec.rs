//! Single-source declarative CLI command catalog powering global `--help`, per-subcommand
//! `--help`, `bim help --json`, and concise targeted usage errors.

use std::ffi::OsString;
use std::io::Write;

use serde_json::{json, Value};

use crate::commands::emit;
use crate::CliError;

/// Declarative metadata for one CLI subcommand.
#[derive(Debug, Clone, Copy)]
pub struct CommandSpec {
    pub name: &'static str,
    pub summary: &'static str,
    pub synopsis: &'static str,
    pub flags: &'static [&'static str],
    pub exit_codes: &'static str,
    pub example: &'static str,
}

/// Canonical manifest of all `bim` CLI commands.
pub const COMMANDS: &[CommandSpec] = &[
    CommandSpec {
        name: "init",
        summary: "Initialize an empty OpenBIM project directory.",
        synopsis: "bim init <dir> [--json]",
        flags: &["--json"],
        exit_codes: "0 ok, 2 error",
        example: "bim init ./my-house",
    },
    CommandSpec {
        name: "apply",
        summary: "Validate and atomically apply JSON or line ops (file or stdin `-`), or dry-run with preflight lint/clash checks.",
        synopsis: "bim apply <dir> <ops-file|-> [--dry-run] [--with-trades] [--json]",
        flags: &["--dry-run", "--with-trades", "--json"],
        exit_codes: "0 applied/valid, 2 validation/io error (nothing mutated)",
        example: "bim apply ./my-house ops.json --dry-run --json",
    },
    CommandSpec {
        name: "schema",
        summary: "Inspect schema v4 kinds, typed props, Datalog relations, and conventions.",
        synopsis: "bim schema [<dir>] [--kind <K>] [--conventions] [--relations] [--json]",
        flags: &["--kind <K>", "--conventions", "--relations", "--json"],
        exit_codes: "0 ok, 2 unknown kind or bad project",
        example: "bim schema --kind RoofPlane --json",
    },
    CommandSpec {
        name: "inspect",
        summary: "One-shot project snapshot (hash, counts, levels, rooms, bounds, diagnostics, clashes, branch).",
        synopsis: "bim inspect <dir> [--link-root <dir>] [--json]",
        flags: &["--link-root <dir>", "--json"],
        exit_codes: "0 ok, 2 error",
        example: "bim inspect ./my-house --json",
    },
    CommandSpec {
        name: "hash",
        summary: "Print the 16-hex content hash of the live document.",
        synopsis: "bim hash <dir>",
        flags: &[],
        exit_codes: "0 ok, 2 error",
        example: "bim hash ./my-house",
    },
    CommandSpec {
        name: "list",
        summary: "List live entities, optionally filtered by kind and including full props.",
        synopsis: "bim list <dir> [--kind <K>] [--props] [--json]",
        flags: &["--kind <K>", "--props", "--json"],
        exit_codes: "0 ok, 2 error",
        example: "bim list ./my-house --kind Wall --props --json",
    },
    CommandSpec {
        name: "show",
        summary: "Print a live entity as JSON (`{id, kind, props}`).",
        synopsis: "bim show <dir> <id> --json",
        flags: &["--json"],
        exit_codes: "0 ok, 2 missing entity",
        example: "bim show ./my-house W1 --json",
    },
    CommandSpec {
        name: "diagnostics",
        summary: "Report materialized GeometryDiagnostic records.",
        synopsis: "bim diagnostics <dir> [--link-root <dir>] [--json]",
        flags: &["--link-root <dir>", "--json"],
        exit_codes: "0 ok (empty or reported), 2 error",
        example: "bim diagnostics ./my-house --json",
    },
    CommandSpec {
        name: "validate",
        summary: "Validate dangling refs, conflicts, diagnostics, and optional standards pack.",
        synopsis: "bim validate <dir> [--standard <pack>] [--phase <p>] [--option <o>] [--link-root <dir>] [--json]",
        flags: &["--standard <pack>", "--phase <p>", "--option <o>", "--link-root <dir>", "--json"],
        exit_codes: "0 clean, 1 violations/issues found, 2 error",
        example: "bim validate ./my-house --standard ibc --json",
    },
    CommandSpec {
        name: "commit",
        summary: "Record a named revision snapshot in bim.sqlite.",
        synopsis: "bim commit <dir> -m <msg>",
        flags: &["-m <msg>"],
        exit_codes: "0 ok, 2 error",
        example: "bim commit ./my-house -m \"initial shell\"",
    },
    CommandSpec {
        name: "log",
        summary: "List recorded revisions oldest-first as JSON.",
        synopsis: "bim log <dir> --json",
        flags: &["--json"],
        exit_codes: "0 ok, 2 error",
        example: "bim log ./my-house --json",
    },
    CommandSpec {
        name: "branch",
        summary: "List branches, or create a new branch (optionally checking it out).",
        synopsis: "bim branch <dir> [name] [-c|--checkout] [--json]",
        flags: &["-c", "--checkout", "--json"],
        exit_codes: "0 ok, 2 error",
        example: "bim branch ./my-house alt-roof -c --json",
    },
    CommandSpec {
        name: "checkout",
        summary: "Switch the working project directory to another branch.",
        synopsis: "bim checkout <dir> <branch>",
        flags: &[],
        exit_codes: "0 ok, 2 error",
        example: "bim checkout ./my-house main",
    },
    CommandSpec {
        name: "merge",
        summary: "Semantically merge a branch into the active branch (optional review).",
        synopsis: "bim merge <dir> <branch> [--review] [--clearance <m>] [--json]",
        flags: &["--review", "--clearance <m>", "--json"],
        exit_codes: "0 ok, 1 conflicts/review issues, 2 error",
        example: "bim merge ./my-house alt-roof --review --json",
    },
    CommandSpec {
        name: "diff",
        summary: "Compare two project directories or two revision ids.",
        synopsis: "bim diff <dirA> <dirB> | bim diff <dir> <revA> <revB> --json",
        flags: &["--json (revision diff only)"],
        exit_codes: "0 same, 1 differ, 2 error",
        example: "bim diff ./my-house <revA> <revB> --json",
    },
    CommandSpec {
        name: "plugin",
        summary: "List installed trade extension packages and core kinds.",
        synopsis: "bim plugin list <dir> --json",
        flags: &["--json"],
        exit_codes: "0 ok, 2 error",
        example: "bim plugin list ./my-house --json",
    },
    CommandSpec {
        name: "undo",
        summary: "Undo the last N transactions using compensating forward ops.",
        synopsis: "bim undo <dir> [--steps <n>]",
        flags: &["--steps <n>"],
        exit_codes: "0 ok, 2 error",
        example: "bim undo ./my-house --steps 1",
    },
    CommandSpec {
        name: "redo",
        summary: "Redo the last N undone transactions.",
        synopsis: "bim redo <dir> [--steps <n>]",
        flags: &["--steps <n>"],
        exit_codes: "0 ok, 2 error",
        example: "bim redo ./my-house --steps 1",
    },
    CommandSpec {
        name: "compact",
        summary: "Create a checkpoint snapshot and compact superseded oplog entries.",
        synopsis: "bim compact <dir> [--json]",
        flags: &["--json"],
        exit_codes: "0 ok, 2 error",
        example: "bim compact ./my-house --json",
    },
    CommandSpec {
        name: "sync",
        summary: "Serve or synchronize a project over BIMS WebSocket (ws:// or wss://).",
        synopsis: "bim sync serve <dir> --port <p> [--tls-cert <pem> --tls-key <pem>] [--auth-config <json>] | bim sync <dir> <ws-url> [--token <tok>] [--branch <name>] [--tls-ca <pem>]",
        flags: &["--port <p>", "--tls-cert <pem>", "--tls-key <pem>", "--auth-config <json>", "--token <tok>", "--branch <name>", "--tls-ca <pem>"],
        exit_codes: "0 ok, 2 error",
        example: "bim sync serve ./my-house --port 8080",
    },
    CommandSpec {
        name: "solve",
        summary: "Run a built-in (arch, struct, mep, energy, carbon, cost_schedule) or plugin trade engine.",
        synopsis: "bim solve <dir> --trade <trade> [--method newton|hardy-cross] [--json]",
        flags: &["--trade <trade>", "--method newton|hardy-cross", "--json"],
        exit_codes: "0 ok, 2 error",
        example: "bim solve ./my-house --trade arch --json",
    },
    CommandSpec {
        name: "route",
        summary: "Auto-synthesize and route MEP systems without collisions.",
        synopsis: "bim route <dir> (--system <id> | --all) [--chase x,y] [--riser x,y] [--dry-run] [--json]",
        flags: &["--system <id>", "--all", "--chase x,y", "--riser x,y", "--dry-run", "--json"],
        exit_codes: "0 ok, 2 error",
        example: "bim route ./my-house --all --dry-run --json",
    },
    CommandSpec {
        name: "clash",
        summary: "Compute exact hard/soft clashes and kind-pair matrix.",
        synopsis: "bim clash <dir> [--clearance <m>] [--phase <p>] [--option <o>] [--link-root <dir>] [--detail] [--json]",
        flags: &["--clearance <m>", "--phase <p>", "--option <o>", "--link-root <dir>", "--detail", "--json"],
        exit_codes: "0 no hard clashes, 1 hard clashes found, 2 error",
        example: "bim clash ./my-house --detail --json",
    },
    CommandSpec {
        name: "export",
        summary: "Export 3D models (gltf, glb, ifc, ifcjson, gbxml) or 2D drawings (svg, dxf, pdf).",
        synopsis: "bim export <dir> --format <fmt> [--view <view>] [--depth <m>] [--hidden on|off] [--auto-dims on|off] [--discipline <list>] [--phase <p>] [--option <o>] [--link-root <dir>] [--scale <n>] [--font <path.ttf>] --out <file>",
        flags: &["--format gltf|glb|ifc|ifcjson|gbxml|svg|dxf|pdf", "--view <view>", "--depth <m>", "--hidden on|off", "--auto-dims on|off", "--discipline <list>", "--phase <p>", "--option <o>", "--link-root <dir>", "--scale <n>", "--font <path.ttf>", "--out <file>"],
        exit_codes: "0 ok, 2 error",
        example: "bim export ./my-house --format gbxml --out model.xml",
    },
    CommandSpec {
        name: "sheet",
        summary: "Compose multi-viewport ISO 19650 sheets as SVG, PDF, or DXF, or preflight layout with `--dry-run`.",
        synopsis: "bim sheet <dir> <sheet.json> (--dry-run [--json] | --format svg|pdf|dxf [--font <path.ttf>] --out <file>)",
        flags: &["--dry-run", "--json", "--format svg|pdf|dxf", "--font <path.ttf>", "--out <file>"],
        exit_codes: "0 ok/valid, 1 overlap, 2 error",
        example: "bim sheet ./my-house a101.json --dry-run --json",
    },
    CommandSpec {
        name: "bcf",
        summary: "Create, export, or import BCF 3.0 issues mirrored as Issue entities.",
        synopsis: "bim bcf <dir> create --title <t> --entity <id>... | export <file.bcfzip> | import <file.bcfzip>",
        flags: &["--title <t>", "--entity <id>"],
        exit_codes: "0 ok, 2 error",
        example: "bim bcf ./my-house create --title \"Check flashing\" --entity RP_1",
    },
    CommandSpec {
        name: "sketch",
        summary: "Apply direct-modelling bim-sketch commands atomically.",
        synopsis: "bim sketch <dir> <file.json> [--json]",
        flags: &["--json"],
        exit_codes: "0 ok, 2 error",
        example: "bim sketch ./my-house bench.json --json",
    },
    CommandSpec {
        name: "catalog",
        summary: "List or install product catalog SKUs and linked Material entities.",
        synopsis: "bim catalog list <dir> --json | bim catalog use <dir> <catalog>:<sku>",
        flags: &["--json"],
        exit_codes: "0 ok, 2 error",
        example: "bim catalog list ./my-house --json",
    },
    CommandSpec {
        name: "import",
        summary: "Import IFC4/IFC2X3 or ifcJSON files atomically.",
        synopsis: "bim import <dir> <file.ifc|file.json>",
        flags: &[],
        exit_codes: "0 ok, 2 error",
        example: "bim import ./my-house model.ifc",
    },
    CommandSpec {
        name: "query",
        summary: "Evaluate a stratified Datalog query over the semantic graph (file, stdin `-`, or inline `--atom`).",
        synopsis: "bim query <dir> (<program-file|-> <atom> | --atom <atom>) [--json] [--naive]",
        flags: &["--atom <atom>", "--json", "--naive"],
        exit_codes: "0 ok, 2 parse/io error",
        example: "bim query ./my-house --atom 'entity(E, \"Wall\")' --json",
    },
    CommandSpec {
        name: "render",
        summary: "Render a 3D PBR PNG via wgpu using a camera preset or explicit eye/target.",
        synopsis: "bim render <dir> (--preset <sw|se|ne|nw|aerial|front|rear|left|right|fit> | --eye x,y,z --target x,y,z) --size WxH [--out f.png] [--ids ids.png] [--pick px,py] [--section-box x0,y0,z0,x1,y1,z1] [--fov <deg>] [--ortho <m>] [--sun <az,el>] [--datetime <ISO8601>] [--style realistic|clay|technical] [--quality interactive|presentation] [--phase <p>] [--option <o>] [--link-root <dir>] [--discipline <list>] [--hide-kinds <list>] [--no-ssao]",
        flags: &["--preset <sw|se|ne|nw|aerial|front|rear|left|right|fit>", "--eye x,y,z", "--target x,y,z", "--size WxH", "--out <f.png>", "--ids <f.png>", "--pick px,py", "--section-box x0,y0,z0,x1,y1,z1", "--fov <deg>", "--ortho <m>", "--sun <az,el>", "--datetime <ISO8601>", "--style realistic|clay|technical", "--quality interactive|presentation", "--phase <p>", "--option <o>", "--link-root <dir>", "--discipline <list>", "--hide-kinds <list>", "--no-ssao"],
        exit_codes: "0 ok, 2 error",
        example: "bim render ./my-house --preset sw --size 1200x800 --quality presentation --out view.png",
    },
    CommandSpec {
        name: "bench",
        summary: "Run synthetic compile/query performance benchmark.",
        synopsis: "bim bench --elements <n> [--json]",
        flags: &["--elements <n>", "--json"],
        exit_codes: "0 ok, 2 error",
        example: "bim bench --elements 1000 --json",
    },
    CommandSpec {
        name: "help",
        summary: "Show global or per-command help (or machine-readable manifest with `--json`).",
        synopsis: "bim help [<command>] [--json]",
        flags: &["--json"],
        exit_codes: "0 ok, 2 unknown command",
        example: "bim help --json",
    },
];

/// Looks up a command specification by name.
pub fn find_command(name: &str) -> Option<&'static CommandSpec> {
    COMMANDS.iter().find(|c| c.name == name)
}

/// Formats global help text from [`COMMANDS`].
pub fn format_global_help() -> String {
    let mut s = String::from("usage:\n");
    for c in COMMANDS {
        s.push_str("  ");
        s.push_str(c.synopsis);
        s.push('\n');
    }
    s.push_str("\nRun `bim <command> --help` for flags, exit codes, and examples, or `bim help --json` for the machine-readable manifest.");
    s
}

/// Formats detailed help text for one subcommand.
pub fn format_command_help(spec: &CommandSpec) -> String {
    let mut s = format!("{}\n\nusage:\n  {}\n", spec.summary, spec.synopsis);
    if !spec.flags.is_empty() {
        s.push_str("\nflags:\n");
        for f in spec.flags {
            s.push_str("  ");
            s.push_str(f);
            s.push('\n');
        }
    }
    s.push_str(&format!("\nexit codes:\n  {}\n\nexample:\n  {}", spec.exit_codes, spec.example));
    s
}

/// Machine-readable JSON manifest (`bim help --json`).
pub fn manifest_json() -> Value {
    let cmds: Vec<Value> = COMMANDS
        .iter()
        .map(|c| {
            json!({
                "name": c.name,
                "summary": c.summary,
                "synopsis": c.synopsis,
                "flags": c.flags,
                "exit_codes": c.exit_codes,
                "example": c.example,
            })
        })
        .collect();
    json!({
        "name": "bim",
        "schema_version": bim_doc::Document::SCHEMA_VERSION,
        "commands": cmds,
    })
}

/// Handles `bim help [<cmd>] [--json]` and `bim <cmd> --help/-h`.
pub(crate) fn help_command(args: &[OsString], out: &mut dyn Write) -> Result<u8, CliError> {
    let mut as_json = false;
    let mut cmd: Option<&str> = None;
    for arg in args {
        match arg.to_str() {
            Some("--json") => as_json = true,
            Some("-h") | Some("--help") => {}
            Some(s) if s.starts_with('-') => {
                return Err(CliError::Usage(format!("`bim help [<command>] [--json]`: unknown option `{s}`")));
            }
            Some(name) => {
                if cmd.replace(name).is_some() {
                    return Err(CliError::Usage("`bim help [<command>] [--json]`: takes at most one command name".into()));
                }
            }
            None => return Err(CliError::Usage("`bim help`: command name must be valid UTF-8".into())),
        }
    }
    if let Some(name) = cmd {
        let Some(spec) = find_command(name) else {
            return Err(CliError::Usage(format!("unknown command `{name}`")));
        };
        if as_json {
            let v = json!({
                "name": spec.name,
                "summary": spec.summary,
                "synopsis": spec.synopsis,
                "flags": spec.flags,
                "exit_codes": spec.exit_codes,
                "example": spec.example,
            });
            emit(out, &serde_json::to_string(&v).map_err(|e| CliError::Internal(e.to_string()))?)?;
        } else {
            emit(out, &format_command_help(spec))?;
        }
        return Ok(0);
    }
    if as_json {
        emit(
            out,
            &serde_json::to_string(&manifest_json()).map_err(|e| CliError::Internal(e.to_string()))?,
        )?;
    } else {
        emit(out, &format_global_help())?;
    }
    Ok(0)
}
