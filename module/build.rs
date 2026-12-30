// Before changing what this script generates, read docs/module-build.md.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

#[allow(dead_code)]
#[path = "build_support/source.rs"]
pub(crate) mod source;

use source::{collect_rs_files, file_gate, strip_source, DEBUG_REDUCERS_FILE_CFG};

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct HookEvent {
    event: String,
    payload_type: String,
    actor: String,
    target: String,
    fields: Vec<HookField>,
}

#[derive(serde::Deserialize)]
struct HookField {
    name: String,
    #[serde(rename = "type")]
    field_type: HookFieldType,
    source: String,
}

#[derive(serde::Deserialize)]
enum HookFieldType {
    #[serde(rename = "PlayerEntity")]
    PlayerEntity,
    #[serde(rename = "number")]
    Number,
    #[serde(rename = "boolean")]
    Boolean,
    #[serde(rename = "string")]
    Text,
}

struct Source {
    raw: String,
    code: String,
}

static SOURCES: LazyLock<Mutex<HashMap<PathBuf, Arc<Source>>>> = LazyLock::new(Mutex::default);

fn read_source(file: &Path) -> Source {
    let raw = fs::read_to_string(file)
        .unwrap_or_else(|e| panic!("build.rs: cannot read {}: {e}", file.display()));
    let code = strip_comments_and_strings(&raw);
    Source { raw, code }
}

/// A file's text and its stripped code. Every pass shares one read, because this script runs
/// before each Module build and stripping the whole tree is its main cost.
fn source(file: &Path) -> Arc<Source> {
    if let Some(source) = SOURCES.lock().unwrap().get(file) {
        return source.clone();
    }
    let source = Arc::new(read_source(file));
    SOURCES
        .lock()
        .unwrap()
        .insert(file.to_path_buf(), source.clone());
    source
}

fn preload_sources(files: &[PathBuf]) {
    let workers = std::thread::available_parallelism().map_or(1, usize::from);
    let loaded: Vec<(PathBuf, Arc<Source>)> = std::thread::scope(|scope| {
        let handles: Vec<_> = files
            .chunks(files.len().div_ceil(workers).max(1))
            .map(|chunk| {
                scope.spawn(move || {
                    chunk
                        .iter()
                        .map(|file| (file.clone(), Arc::new(read_source(file))))
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|handle| match handle.join() {
                Ok(loaded) => loaded,
                Err(panic) => std::panic::resume_unwind(panic),
            })
            .collect()
    });
    SOURCES.lock().unwrap().extend(loaded);
}

// The hooks outside the Runtime Script catalogue. A Shard Start has no actor for a script to run on.
// Fixture observers receive the inserted event, including its generated id.
fn compiled_hooks() -> impl Iterator<Item = (&'static str, &'static str)> {
    let fixtures = [
        (
            "on_fixture_spell_cast",
            "crate::spell::tables::SpellCastEvent",
        ),
        (
            "on_fixture_spell_impact",
            "crate::spell::tables::SpellImpactEvent",
        ),
    ];
    HOOK_EVENTS
        .iter()
        .map(|h| (h.event.as_str(), h.payload_type.as_str()))
        .chain([("on_shard_start", "crate::hooks::ShardStartPayload")])
        .chain(
            fixtures
                .into_iter()
                .filter(|_| std::env::var_os("CARGO_FEATURE_DEBUG_REDUCERS").is_some()),
        )
}

static HOOK_EVENTS: LazyLock<Vec<HookEvent>> = LazyLock::new(|| {
    serde_json::from_str(include_str!("../datascripts/runtime-scripts/events.json"))
        .expect("the checked-in Runtime Script event catalogue must have valid rows")
});

/// The Module's Rust files in the order the generated registries list them.
pub(crate) fn core_sources(src_dir: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    collect_rs_files(src_dir, &mut files);
    files.sort();
    preload_sources(&files);
    files
}

/// The generated half of `crate::tables`. The Package API lint reads it too, without a Module build.
pub(crate) fn core_table_catalog(src_dir: &Path, files: &[PathBuf]) -> String {
    let catalog: Vec<CatalogRow> = files
        .iter()
        .flat_map(|file| catalog_rows(src_dir, file))
        .collect();
    table_catalog_source(&catalog)
}

#[allow(clippy::too_many_lines)]
fn main() {
    let manifest_dir =
        std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR is set by cargo");
    let src_dir = Path::new(&manifest_dir).join("src");
    println!("cargo:rerun-if-changed={}", src_dir.display());
    println!("cargo:rerun-if-changed=../datascripts/runtime-scripts/events.json");

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
        println!("cargo:rustc-cdylib-link-arg=-undefined");
        println!("cargo:rustc-cdylib-link-arg=dynamic_lookup");
    }

    let packages_dir = Path::new(&manifest_dir)
        .parent()
        .expect("module/ has a parent (the repo root)")
        .join("packages");
    println!("cargo:rerun-if-changed={}", packages_dir.display());

    let mut registries = Registries::default();

    let files = core_sources(&src_dir);
    for file in &files {
        let prefix = core_module_path(&src_dir, file);
        scan_file(file, &src_dir, false, &prefix, &mut registries);
    }

    let mut pkg_mods: Vec<(String, PathBuf)> = Vec::new();
    if packages_dir.is_dir() {
        let mut pkg_dirs: Vec<PathBuf> = fs::read_dir(&packages_dir)
            .unwrap_or_else(|e| panic!("build.rs: cannot read {}: {e}", packages_dir.display()))
            .map(|e| e.expect("readable dir entry").path())
            .filter(|p| p.is_dir())
            .collect();
        pkg_dirs.sort();
        for pkg in pkg_dirs {
            let name = pkg.file_name().unwrap().to_string_lossy().into_owned();
            let pkg_src = pkg.join("src");
            if !pkg_src.is_dir() {
                if !["client", "data", "scripts", "datascripts"]
                    .iter()
                    .any(|part| pkg.join(part).is_dir())
                {
                    println!("cargo:warning=packages/{name}: none of src/, client/, data/, scripts/ or datascripts/; nothing registered");
                }
                continue;
            }
            let mod_rs = pkg_src.join("mod.rs");
            if !mod_rs.is_file() {
                panic!(
                    "build.rs: packages/{name}/src/ exists but has no mod.rs — a package's Rust root \
                     must be src/mod.rs. It must never be silently skipped."
                );
            }
            let ident = package_ident(&name);
            let prefix = format!("crate::pkg_{ident}");
            let mut pkg_files = Vec::new();
            collect_rs_files(&pkg_src, &mut pkg_files);
            pkg_files.sort();
            preload_sources(&pkg_files);
            for file in &pkg_files {
                scan_file(file, &pkg_src, true, &prefix, &mut registries);
            }
            pkg_mods.push((ident, mod_rs));
        }
    }

    println!("cargo::rustc-check-cfg=cfg(has_packages)");
    if !pkg_mods.is_empty() {
        println!("cargo::rustc-cfg=has_packages");
    }

    if std::env::var_os("CARGO_FEATURE_PACKAGE_TEST_FIXTURE").is_some() {
        let fixtures = Path::new(&manifest_dir).join("tests/fixtures");
        let file = fixtures.join("test_fixture.rs");
        println!("cargo:rerun-if-changed={}", file.display());
        let prefix = "crate::pkg_test_fixture";
        scan_file(&file, &fixtures, true, prefix, &mut registries);
        pkg_mods.push(("test_fixture".to_string(), file));
    }

    let out_dir = std::env::var("OUT_DIR").expect("OUT_DIR is set by cargo");

    write_out(
        &out_dir,
        "table_catalog.rs",
        &core_table_catalog(&src_dir, &files),
    );
    let world_tables: Vec<&str> = lyracore_package_delta::Table::ALL
        .iter()
        .map(|table| table.as_str())
        .collect();
    let tables: Vec<CatalogRow> = files
        .iter()
        .flat_map(|file| all_table_rows(&src_dir, file))
        .collect();
    write_out(
        &out_dir,
        "world_rows.rs",
        &world_rows_source(&tables, &world_tables),
    );

    registries.delete.sort();
    let mut out = String::new();
    out.push_str(
        "// GENERATED by module/build.rs from `character_owned!` markers under src/ and packages/*/src/. DO NOT EDIT.\n",
    );
    out.push_str(
        "pub const CHARACTER_OWNED_DELETE_SWEEPS: &[fn(&spacetimedb::ReducerContext, u64)] = &[\n",
    );
    for path in &registries.delete {
        out.push_str(&format!("    {path},\n"));
    }
    out.push_str("];\n");
    out.push_str("pub const CHARACTER_OWNED_TABLES: &[&str] = &[\n");
    for path in &registries.delete {
        let fn_name = path
            .rsplit("::")
            .next()
            .expect("rsplit yields at least one segment");
        let table = fn_name.strip_prefix("sweep_delete_").unwrap_or_else(|| {
            panic!(
                "build.rs: `character_owned!(delete, fn {fn_name}(..))` must be named \
                 `sweep_delete_<table_accessor>` — the transfer manifest (CHARACTER_OWNED_TABLES) \
                 derives the table name by stripping that prefix, so any other spelling would put a \
                 non-existent table in the export blob."
            )
        });
        out.push_str(&format!("    \"{table}\",\n"));
    }
    out.push_str("];\n");
    registries.transfer.sort();
    let mut claimed: Vec<(&str, &String)> = Vec::new();
    for path in &registries.transfer {
        let table = transfer_table_name(path);
        if let Some((_, first)) = claimed.iter().find(|(claimed, _)| *claimed == table) {
            panic!(
                "build.rs: two `character_owned!` transport arms name the table `{table}` \
                 (`{first}` and `{path}`). A table has exactly one arm — a second one either \
                 carries its rows twice or overrides the first arm's decision to carry them at all."
            );
        }
        claimed.push((table, path));
    }
    out.push_str(
        "#[allow(clippy::type_complexity)]\n\
         pub const CHARACTER_OWNED_TRANSFERS: &[(&str, fn(&spacetimedb::ReducerContext, u64, &mut crate::transfer::RowIo<'_>))] = &[\n",
    );
    for path in &registries.transfer {
        out.push_str(&format!(
            "    (\"{}\", {path}),\n",
            transfer_table_name(path)
        ));
    }
    out.push_str("];\n");
    // Names remain native-linkable; function pointers would pull in wasm-only SpacetimeDB imports.
    out.push_str("pub const CHARACTER_OWNED_TRANSFER_NAMES: &[&str] = &[\n");
    for path in &registries.transfer {
        out.push_str(&format!("    \"{}\",\n", transfer_table_name(path)));
    }
    out.push_str("];\n");
    registries.not_transported.sort();
    let mut declines: Vec<String> = registries
        .not_transported
        .iter()
        .map(|p| transfer_table_name(p).to_string())
        .collect();
    declines.sort();
    out.push_str("pub const CHARACTER_OWNED_NOT_TRANSPORTED: &[&str] = &[\n");
    for table in &declines {
        out.push_str(&format!("    \"{table}\",\n"));
    }
    out.push_str("];\n");
    write_out(&out_dir, "character_sweeps.rs", &out);

    write_out(&out_dir, "package_mods.rs", &package_mods_source(&pkg_mods));

    registries.tick_passes.sort();
    registries
        .encounter_packages
        .sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    if registries.client_commands.len() > 1 {
        panic!("build.rs: more than one installed package registered `game_client_command!`");
    }
    for duplicate in registries.encounter_packages.windows(2) {
        if duplicate[0].0 == duplicate[1].0 {
            panic!(
                "build.rs: encounter binding {} has more than one installed package authority: {} and {}",
                duplicate[0].0, duplicate[0].1, duplicate[1].1
            );
        }
    }
    let mut out = String::new();
    out.push_str(
        "// GENERATED by module/build.rs from package markers under src/ and packages/*/src/. DO NOT EDIT.\n",
    );
    out.push_str(
        "#[allow(clippy::type_complexity)]\n\
         pub const GAME_TICK_PASSES: &[(&str, fn(&spacetimedb::ReducerContext))] = &[\n",
    );
    for path in &registries.tick_passes {
        let pass = gated(path, "ctx: &spacetimedb::ReducerContext", "ctx", "");
        out.push_str(&format!("    (\"{path}\", {pass}),\n"));
    }
    out.push_str("];\n");
    for (event, payload_ty) in compiled_hooks() {
        let mut hooks: Vec<String> = registries
            .hooks
            .iter()
            .filter(|(e, _)| e == event)
            .map(|(_, p)| p.clone())
            .collect();
        hooks.sort();
        out.push_str(&format!(
            "pub const GAME_HOOKS_{}: &[fn(&spacetimedb::ReducerContext, &{payload_ty})] = &[\n",
            event.to_uppercase()
        ));
        for path in &hooks {
            let params = format!("ctx: &spacetimedb::ReducerContext, payload: &{payload_ty}");
            out.push_str(&format!(
                "    {},\n",
                gated(path, &params, "ctx, payload", "")
            ));
        }
        out.push_str("];\n");
    }
    out.push_str(
        "pub const GAME_ENCOUNTER_PACKAGES: &[(crate::encounter::EncounterBinding, crate::encounter::EncounterPackageHandler)] = &[\n",
    );
    for (binding, path) in &registries.encounter_packages {
        let handler = gated(
            path,
            "ctx: &spacetimedb::ReducerContext, instance_id: u64, signal: crate::encounter::EncounterSignal",
            "ctx, instance_id, signal",
            "Ok(())",
        );
        out.push_str(&format!(
            "    (crate::encounter::EncounterBinding::{binding}, {handler}),\n"
        ));
    }
    out.push_str("];\n");
    out.push_str("pub const GAME_ENCOUNTER_PACKAGE_BINDING_NAMES: &[&str] = &[\n");
    for (binding, _) in &registries.encounter_packages {
        out.push_str(&format!("    \"{binding}\",\n"));
    }
    out.push_str("];\n");
    match registries.client_commands.first() {
        Some((parse, apply, reply)) => {
            let apply = gated(
                apply,
                "ctx: &spacetimedb::ReducerContext, command: &crate::bridge::AdmittedClientCommand",
                "ctx, command",
                "crate::bridge::CommandOutcome::Suppressed",
            );
            out.push_str(&format!(
                "pub const GAME_CLIENT_COMMAND: Option<crate::bridge::ClientCommandHandler> = Some(crate::bridge::ClientCommandHandler {{ parse: {parse}, apply: {apply}, reply: {reply} }});\n"
            ))
        }
        None => out.push_str(
            "pub const GAME_CLIENT_COMMAND: Option<crate::bridge::ClientCommandHandler> = None;\n",
        ),
    }
    out.push_str("pub const GAME_HOOK_EVENT_NAMES: &[&str] = &[\n");
    for HookEvent { event, .. } in &*HOOK_EVENTS {
        out.push_str(&format!("    \"{event}\",\n"));
    }
    out.push_str("];\n");
    registries.package_characters.sort();
    for duplicate in registries.package_characters.windows(2) {
        if duplicate[0].0 == duplicate[1].0 {
            panic!(
                "build.rs: Package {} registers `game_package_characters!` twice: {} and {}",
                duplicate[0].0, duplicate[0].1, duplicate[1].1
            );
        }
    }
    out.push_str("pub const GAME_PACKAGES: &[crate::package_teardown::InstalledPackage] = &[\n");
    for (ident, _) in &pkg_mods {
        let mut tables: Vec<&str> = registries
            .package_tables
            .iter()
            .filter(|(package, _)| package == ident)
            .map(|(_, table)| table.as_str())
            .collect();
        tables.sort_unstable();
        tables.dedup();
        let characters = registries
            .package_characters
            .iter()
            .find(|(package, _)| package == ident)
            .map_or("None".to_string(), |(_, path)| format!("Some({path})"));
        out.push_str(&format!(
            "    crate::package_teardown::InstalledPackage {{ name: \"{ident}\", tables: &[{}], characters: {characters} }},\n",
            tables
                .iter()
                .map(|table| format!("\"{table}\""))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    out.push_str("];\n");
    write_out(&out_dir, "package_registries.rs", &out);

    registries
        .schedules
        .retain(|(_, table)| !registries.virtual_clock_exempt.contains(&table.accessor));
    registries
        .schedules
        .sort_by_key(|(_, table)| firing_rank(&table.accessor));
    for (_, table) in &mut registries.schedules {
        let mut modules: Vec<&String> = registries
            .reducers
            .iter()
            .filter(|(name, _)| *name == table.reducer)
            .map(|(_, module)| module)
            .collect();
        modules.sort();
        modules.dedup();
        let [module] = modules[..] else {
            panic!(
                "build.rs: scheduled table `{}` names reducer `{}`, which needs exactly one \
                 `#[reducer] fn {}` under src/; found it in {modules:?}",
                table.accessor, table.reducer, table.reducer
            );
        };
        table.reducer = format!("{module}::{}", table.reducer);
    }
    write_out(
        &out_dir,
        "virtual_schedules.rs",
        &virtual_schedules_source(&registries.schedules),
    );

    let mut out = String::new();
    out.push_str("// GENERATED by module/build.rs from events.json. DO NOT EDIT.\n");
    out.push_str("#[allow(non_camel_case_types)]\npub mod payload_for {\n");
    for (event, payload_ty) in compiled_hooks() {
        out.push_str(&format!("    pub type {event} = {payload_ty};\n"));
    }
    out.push_str("}\n");
    for HookEvent {
        event,
        payload_type: payload_ty,
        actor,
        target,
        fields,
    } in &*HOOK_EVENTS
    {
        // Run Runtime Scripts after compiled hooks so Package data cannot displace engine code.
        // `pub`, so a function Development reload builds outside this crate can fire the hook.
        let payload = script_payload(fields);
        out.push_str(&format!(
            "pub fn fire_{event}(ctx: &spacetimedb::ReducerContext, payload: &{payload_ty}) {{\n    \
                 for f in crate::GAME_HOOKS_{} {{\n        f(ctx, payload);\n    }}\n    \
                 crate::script_binding::fire_hook(ctx, \"{event}\", {actor}, {target}, || {payload});\n}}\n",
            event.to_uppercase()
        ));
    }
    write_out(&out_dir, "hook_dispatch.rs", &out);
}

fn script_payload(fields: &[HookField]) -> String {
    let mut scalar_fields = Vec::new();
    let mut character = false;
    for field in fields {
        let source = &field.source;
        let value = match field.field_type {
            HookFieldType::PlayerEntity => {
                assert!(field.name == "player" && source == "actor");
                character = true;
                continue;
            }
            HookFieldType::Number => format!("Number(({source}) as f64)"),
            HookFieldType::Boolean => format!("Boolean({source})"),
            HookFieldType::Text => format!("Text(({source}).to_string())"),
        };
        scalar_fields.push(format!(
            "({:?}, crate::runtime_script::ScriptScalar::{value})",
            field.name
        ));
    }
    format!(
        "crate::runtime_script::ScriptPayload {{ character: {character}, fields: vec![{}] }}",
        scalar_fields.join(", ")
    )
}

#[derive(Default)]
struct Registries {
    delete: Vec<String>,
    transfer: Vec<String>,
    not_transported: Vec<String>,
    tick_passes: Vec<String>,
    hooks: Vec<(String, String)>,
    encounter_packages: Vec<(String, String)>,
    client_commands: Vec<(String, String, String)>,
    package_tables: Vec<(String, String)>,
    package_characters: Vec<(String, String)>,
    schedules: Vec<(String, ScheduledTable)>,
    virtual_clock_exempt: Vec<String>,
    reducers: Vec<(String, String)>,
}

fn gated(path: &str, params: &str, args: &str, otherwise: &str) -> String {
    match path
        .strip_prefix("crate::pkg_")
        .and_then(|rest| rest.split("::").next())
    {
        Some(package) => format!(
            "|{params}| if crate::package_teardown::runs(ctx, \"{package}\") {{ {path}({args}) }} else {{ {otherwise} }}"
        ),
        None => path.to_string(),
    }
}

/// Each `#[table(..)]` attribute as its top-level items and the byte offset just past it.
fn table_attributes(content: &str) -> Vec<(Vec<&str>, usize)> {
    let mut attributes = Vec::new();
    for (start, _) in content.match_indices("#[") {
        let attribute = content[start + 2..].trim_start();
        let Some(args) = attribute
            .strip_prefix("table")
            .or_else(|| attribute.strip_prefix("spacetimedb::table"))
            .and_then(|rest| rest.trim_start().strip_prefix('('))
        else {
            continue;
        };
        let args_start = content.len() - args.len();
        let mut items = Vec::new();
        let mut depth = 0usize;
        let mut item_start = 0usize;
        for (index, c) in args.char_indices() {
            match c {
                '(' | '[' => depth += 1,
                ')' | ']' if depth == 0 => {
                    items.push(&args[item_start..index]);
                    attributes.push((items, args_start + index + 1));
                    break;
                }
                ')' | ']' => depth -= 1,
                ',' if depth == 0 => {
                    items.push(&args[item_start..index]);
                    item_start = index + 1;
                }
                _ => {}
            }
        }
    }
    attributes
}

/// The tables that Package Teardown empties. Only the Host may delete a row of an outbox table, and
/// it does so with the answer to the message.
fn teardown_tables(content: &str) -> Vec<String> {
    table_attributes(content)
        .into_iter()
        .filter(|(items, _)| !items.iter().any(|item| item.trim().starts_with("outbox")))
        .flat_map(|(items, _)| items.into_iter().filter_map(accessor_item))
        .collect()
}

/// Schedules due at the same virtual instant fire in this order, then unlisted tables by accessor.
/// Conformance traces observe that order, so keep each listed table where it stands.
const SAME_INSTANT_FIRING_ORDER: &[&str] = &[
    "game_melee_schedule",
    "game_taxi_flight_schedule",
    "game_creature_move_schedule",
    "game_weather_schedule",
    "game_aura_schedule",
    "game_ground_area_schedule",
    "game_pending_cast",
    "game_pending_spell_impact",
    "game_breath_schedule",
    "game_transfer_reaper_schedule",
    "game_instance_reaper_schedule",
    "game_instance_removal",
    "game_gateway_lease_reaper_schedule",
    "game_transport_carry_schedule",
    "game_transport_crossing",
    "game_event_reaper_schedule",
    "game_duel_schedule",
    "game_mail_timer",
    "game_auction_expiry",
    "game_session_reaper_schedule",
    "game_meeting_stone_reminder_schedule",
    "game_native_admission_tick",
    "game_native_logon_reaper",
    "game_native_member_stats",
    "game_pet_care_schedule",
    "game_ranged_impact_schedule",
    "game_creature_ai_relay_continuation",
    "game_creature_ai_relay_arrival",
    "game_creature_ai_summon_expiry",
    "game_creature_ai_forced_despawn",
    "game_temporary_enchantment",
    "game_item_aura_expiry",
    "game_combat_check_schedule",
];

fn firing_rank(accessor: &str) -> (usize, String) {
    let listed = SAME_INSTANT_FIRING_ORDER
        .iter()
        .position(|listed| *listed == accessor);
    (listed.unwrap_or(usize::MAX), accessor.to_string())
}

#[derive(Debug, PartialEq)]
struct ScheduledTable {
    accessor: String,
    reducer: String,
    primary_key: String,
    /// The struct's `#[cfg(..)]` gates, after `scan_file` prepends its module path's.
    cfgs: Vec<String>,
}

/// `code` is `raw` without comments and strings.
fn scheduled_tables(raw: &str, code: &str) -> Vec<ScheduledTable> {
    let mut tables = Vec::new();
    for (items, end) in table_attributes(code) {
        let Some(reducer) = items.iter().find_map(|item| scheduled_item(item)) else {
            continue;
        };
        let accessor = items
            .iter()
            .find_map(|item| {
                let value = item
                    .trim()
                    .strip_prefix("accessor")?
                    .trim_start()
                    .strip_prefix('=')?;
                Some(leading_ident(value.trim_start())?.to_string())
            })
            .unwrap_or_else(|| {
                panic!("build.rs: scheduled table for `{reducer}` has no `accessor`")
            });
        let primary_key = primary_key_field(&code[end..]).unwrap_or_else(|| {
            panic!(
                "build.rs: scheduled table `{accessor}` has no `#[primary_key]` field the virtual \
                 clock can address its rows by"
            )
        });
        let struct_at = code[end..]
            .find("struct ")
            .map(|at| end + at)
            .unwrap_or_else(|| panic!("build.rs: table `{accessor}` declares no struct"));
        let (attributes_end, _) = split_visibility(&code[..struct_at]);
        tables.push(ScheduledTable {
            accessor,
            reducer,
            primary_key,
            cfgs: cfg_attributes(raw, code, attributes_end.len()),
        });
    }
    tables
}

fn scheduled_item(item: &str) -> Option<String> {
    let inner = item
        .trim()
        .strip_prefix("scheduled")?
        .trim_start()
        .strip_prefix('(')?
        .trim_end()
        .strip_suffix(')')?;
    let reducer = leading_ident(inner.trim()).filter(|name| *name == inner.trim());
    // The virtual clock reads and rewrites each row's default `scheduled_at` column.
    Some(
        reducer
            .unwrap_or_else(|| {
                panic!(
                    "build.rs: `scheduled({inner})` must name only its reducer; the virtual clock \
                     supports no `at = ..` column"
                )
            })
            .to_string(),
    )
}

fn primary_key_field(after_attribute: &str) -> Option<String> {
    primary_key(after_attribute).map(|(field, _)| field)
}

/// The `#[primary_key]` field's name and type, from the first struct body after the attribute.
fn primary_key(after_attribute: &str) -> Option<(String, String)> {
    let body_start = after_attribute.find('{')?;
    let body_end = after_attribute[body_start..].find('}')? + body_start;
    let body = &after_attribute[body_start..body_end];
    let mut rest = body[body.find("#[primary_key]")? + "#[primary_key]".len()..].trim_start();
    while let Some(attribute) = rest.strip_prefix("#[") {
        rest = attribute[attribute.find(']')? + 1..].trim_start();
    }
    if let Some(after_pub) = rest.strip_prefix("pub") {
        rest = after_pub.trim_start();
        if let Some(scope) = rest.strip_prefix('(') {
            rest = scope[scope.find(')')? + 1..].trim_start();
        }
    }
    let field = leading_ident(rest)?;
    let key_type = rest[field.len()..].trim_start().strip_prefix(':')?;
    let key_type = key_type[..key_type.find(',').unwrap_or(key_type.len())].trim();
    Some((field.to_string(), key_type.to_string()))
}

fn reducer_names(content: &str) -> Vec<String> {
    let mut names = Vec::new();
    for (start, _) in content.match_indices("#[") {
        let attribute = content[start + 2..].trim_start();
        let Some(rest) = attribute
            .strip_prefix("reducer")
            .or_else(|| attribute.strip_prefix("spacetimedb::reducer"))
        else {
            continue;
        };
        if !rest.trim_start().starts_with([']', '(']) {
            continue;
        }
        let Some(fn_at) = rest.find("fn ") else {
            continue;
        };
        if let Some(name) = leading_ident(rest[fn_at + 3..].trim_start()) {
            names.push(name.to_string());
        }
    }
    names
}

fn leading_ident(text: &str) -> Option<&str> {
    let end = text
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(text.len());
    (end > 0).then(|| &text[..end])
}

/// Generates the conformance virtual clock's registry, which `module/src/time.rs` includes: one
/// `virtual_schedules!` arm per `(table module, table)`, numbered by position and under the
/// table's `cfg` gates. Each table's `reducer` is already the path to its reducer.
fn virtual_schedules_source(schedules: &[(String, ScheduledTable)]) -> String {
    assert!(
        schedules.len() <= usize::from(u8::MAX) + 1,
        "build.rs: the virtual clock numbers scheduled tables with a u8"
    );
    let mut out = String::new();
    out.push_str(
        "// GENERATED by module/build.rs from `#[table(.., scheduled(..))]` declarations under src/. DO NOT EDIT.\n",
    );
    out.push_str("macro_rules! virtual_schedules {\n");
    out.push_str("    ($macro:ident, $ctx:ident $(, $extra:ident)*) => {\n");
    for (kind, (module, table)) in schedules.iter().enumerate() {
        for cfg in &table.cfgs {
            out.push_str(&format!("        {cfg}\n"));
        }
        out.push_str(&format!(
            "        {{\n            use {module}::{};\n            $macro!($ctx, {kind}, {}, {}, {} $(, $extra)*);\n        }}\n",
            table.accessor, table.accessor, table.primary_key, table.reducer
        ));
    }
    out.push_str("    };\n}\n");
    out
}

struct CatalogRow {
    module: String,
    cfgs: Vec<String>,
    accessors: Vec<String>,
    row: String,
    key_type: Option<String>,
}

struct DeclaredRow {
    accessors: Vec<String>,
    row: String,
    public: bool,
    cfgs: Vec<String>,
    key_type: Option<String>,
}

/// One row per struct, merging stacked `#[table]`s; `code` is `raw` without comments and strings.
fn declared_rows(raw: &str, code: &str) -> Vec<DeclaredRow> {
    let mut rows: Vec<(usize, DeclaredRow)> = Vec::new();
    for (items, end) in table_attributes(code) {
        let accessor = items
            .iter()
            .find_map(|item| {
                let value = item
                    .trim()
                    .strip_prefix("accessor")?
                    .trim_start()
                    .strip_prefix('=')?;
                Some(leading_ident(value.trim_start())?.to_string())
            })
            .unwrap_or_else(|| panic!("build.rs: a `#[table]` declaration has no `accessor`"));
        let struct_at = code[end..]
            .find("struct ")
            .map(|at| end + at)
            .unwrap_or_else(|| panic!("build.rs: table `{accessor}` declares no struct"));
        if let Some((_, row)) = rows.iter_mut().find(|(at, _)| *at == struct_at) {
            row.accessors.push(accessor);
            continue;
        }
        let row = leading_ident(code[struct_at + "struct ".len()..].trim_start())
            .unwrap_or_else(|| panic!("build.rs: table `{accessor}` declares an unnamed struct"))
            .to_string();
        let (attributes_end, visibility) = split_visibility(&code[..struct_at]);
        let public = visibility == "pub";
        let cfgs = cfg_attributes(raw, code, attributes_end.len());
        let key_type = primary_key(&code[struct_at..]).map(|(_, key_type)| key_type);
        rows.push((
            struct_at,
            DeclaredRow {
                accessors: vec![accessor],
                row,
                public,
                cfgs,
                key_type,
            },
        ));
    }
    rows.into_iter().map(|(_, row)| row).collect()
}

/// Splits the visibility (`pub`, `pub(..)` or nothing) that ends `code` from the code before it.
fn split_visibility(code: &str) -> (&str, &str) {
    let code = code.trim_end();
    let before_pub = |end: usize| {
        code[..end]
            .strip_suffix("pub")
            .filter(|rest| !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_'))
    };
    let pub_end = if code.ends_with(')') {
        code.rfind('(').map(|open| code[..open].trim_end().len())
    } else {
        Some(code.len())
    };
    match pub_end.and_then(|end| Some((before_pub(end)?, end))) {
        Some((rest, end)) => (rest, code[end - 3..].trim_start()),
        None => (code, ""),
    }
}

/// The `#[cfg(..)]` attributes that end `code[..end]`, as written in `raw`.
fn cfg_attributes(raw: &str, code: &str, end: usize) -> Vec<String> {
    let mut cfgs: Vec<String> = preceding_attributes(&code[..end])
        .into_iter()
        .filter(|range| code[range.clone()].starts_with("#[cfg("))
        .map(|range| {
            let start = code[..range.start].chars().count();
            let len = code[range].chars().count();
            let text: String = raw.chars().skip(start).take(len).collect();
            text.split_whitespace().collect::<Vec<_>>().join(" ")
        })
        .collect();
    cfgs.reverse();
    cfgs
}

/// The byte ranges of the outer attributes that end `code`, last first.
fn preceding_attributes(code: &str) -> Vec<std::ops::Range<usize>> {
    let mut attributes = Vec::new();
    let mut rest = code.trim_end();
    while rest.ends_with(']') {
        let mut depth = 0usize;
        let Some(open) = rest.char_indices().rev().find_map(|(index, c)| {
            match c {
                ']' => depth += 1,
                '[' => {
                    depth -= 1;
                    if depth == 0 {
                        return Some(index);
                    }
                }
                _ => {}
            }
            None
        }) else {
            break;
        };
        let Some(start) = rest[..open].strip_suffix('#').map(str::len) else {
            break;
        };
        attributes.push(start..rest.len());
        rest = rest[..start].trim_end();
    }
    attributes
}

/// The `#[cfg(..)]` gates a file inherits from its own `#![cfg(..)]` and each `mod` declaration
/// on its path from the crate root.
fn module_cfgs(src_root: &Path, file: &Path, raw: &str) -> Vec<String> {
    let mut cfgs = Vec::new();
    let rel = file
        .strip_prefix(src_root)
        .expect("scanned files sit under their scan root")
        .with_extension("");
    let mut segments: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if segments.last().is_some_and(|last| last == "mod") {
        segments.pop();
    }
    for depth in 0..segments.len() {
        let parent = if depth == 0 {
            src_root.join("lib.rs")
        } else {
            let dir = src_root.join(segments[..depth].join("/"));
            if dir.join("mod.rs").is_file() {
                dir.join("mod.rs")
            } else {
                dir.with_extension("rs")
            }
        };
        let parent_source = source(&parent);
        let (source, parent_code) = (&parent_source.raw, &parent_source.code);
        let name = &segments[depth];
        let declaration = parent_code
            .match_indices("mod ")
            .map(|(at, _)| at)
            .find(|&at| {
                let after = parent_code[at + 4..].trim_start();
                leading_ident(after) == Some(name.as_str())
                    && after[name.len()..].trim_start().starts_with(';')
                    && !parent_code[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_')
            })
            .unwrap_or_else(|| {
                panic!(
                    "build.rs: {} declares no `mod {name};` for {}",
                    parent.display(),
                    file.display()
                )
            });
        let (head, _) = split_visibility(&parent_code[..declaration]);
        cfgs.extend(cfg_attributes(source, parent_code, head.len()));
    }
    if let Some(gate) = file_gate(raw)
        .and_then(|line| line.strip_prefix("#![cfg("))
        .and_then(|rest| rest.strip_suffix(")]"))
    {
        cfgs.push(format!("#[cfg({gate})]"));
    }
    cfgs
}

/// Accessors a file keeps out of `crate::tables` with `outside_table_catalog!`; each must name one
/// of the file's `declared` tables.
fn uncatalogued_accessors(code: &str, declared: &[DeclaredRow], file: &Path) -> Vec<String> {
    let mut names = Vec::new();
    scan_marker(code, file, "outside_table_catalog!", |head, line| {
        let list = head
            .strip_prefix('(')
            .and_then(|rest| rest.split_once(')'))
            .map(|(list, _)| list)
            .unwrap_or_else(|| {
                panic!(
                    "build.rs: malformed `outside_table_catalog!` marker in {}:{line} — expected \
                     `outside_table_catalog!(table_accessor, ..);`",
                    file.display()
                )
            });
        names.extend(
            list.split(',')
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_string),
        );
    });
    for name in &names {
        if !declared.iter().any(|row| row.accessors.contains(name)) {
            panic!(
                "build.rs: `outside_table_catalog!` in {} names `{name}`, which no table in that \
                 file declares",
                file.display()
            );
        }
    }
    names
}

fn catalog_rows(src_root: &Path, file: &Path) -> Vec<CatalogRow> {
    let source = source(file);
    let (raw, code) = (&source.raw, &source.code);
    let declared = declared_rows(raw, code);
    let uncatalogued = uncatalogued_accessors(code, &declared, file);
    declared_tables(src_root, file, raw, declared)
        .into_iter()
        .filter_map(|(mut row, public)| {
            row.accessors
                .retain(|accessor| !uncatalogued.contains(accessor));
            if row.accessors.is_empty() {
                return None;
            }
            if !public {
                panic!(
                    "build.rs: table `{}` in {} has a row type that is not `pub`; make `{}` pub \
                     or name the table in `crate::outside_table_catalog!`",
                    row.accessors[0],
                    file.display(),
                    row.row
                );
            }
            Some(row)
        })
        .collect()
}

/// Every `#[table]` row in `file`, catalogued or not, as the Row Loader's dispatch names them.
fn all_table_rows(src_root: &Path, file: &Path) -> Vec<CatalogRow> {
    let source = source(file);
    let (raw, code) = (&source.raw, &source.code);
    let declared = declared_rows(raw, code);
    declared_tables(src_root, file, raw, declared)
        .into_iter()
        .map(|(row, _)| row)
        .collect()
}

fn declared_tables(
    src_root: &Path,
    file: &Path,
    raw: &str,
    declared: Vec<DeclaredRow>,
) -> Vec<(CatalogRow, bool)> {
    if declared.is_empty() {
        return Vec::new();
    }
    let module = module_path(src_root, file);
    let module_cfgs = module_cfgs(src_root, file, raw);
    declared
        .into_iter()
        .map(|row| {
            let mut cfgs = module_cfgs.clone();
            cfgs.extend(row.cfgs);
            (
                CatalogRow {
                    module: module.clone(),
                    cfgs,
                    accessors: row.accessors,
                    row: row.row,
                    key_type: row.key_type,
                },
                row.public,
            )
        })
        .collect()
}

/// Generates the table catalog `module/src/tables.rs` includes: one re-export per row type.
fn table_catalog_source(rows: &[CatalogRow]) -> String {
    let mut out = String::new();
    out.push_str(
        "// GENERATED by module/build.rs from `#[table]` declarations under src/. DO NOT EDIT.\n",
    );
    for row in rows {
        for cfg in &row.cfgs {
            out.push_str(cfg);
            out.push('\n');
        }
        out.push_str(&format!(
            "pub use {}::{{{}, {}}};\n",
            row.module,
            row.accessors.join(", "),
            row.row
        ));
    }
    out
}

/// Generates the Row Loader's dispatch, which `module/src/world_rows.rs` includes: a `WorldRow`
/// impl per claimable world-data table, and the table name to row type match its tests read.
fn world_rows_source(tables: &[CatalogRow], world_tables: &[&str]) -> String {
    let mut impls = String::new();
    let mut arms = String::new();
    for &table in world_tables {
        let row = tables
            .iter()
            .find(|row| row.accessors.iter().any(|accessor| accessor == table))
            .unwrap_or_else(|| {
                panic!("build.rs: no `#[table]` under src/ declares the world-data table `{table}`")
            });
        let key_type = row.key_type.as_deref().unwrap_or_else(|| {
            panic!("build.rs: world-data table `{table}` has no `#[primary_key]` to key its rows")
        });
        let cfgs: String = row.cfgs.iter().map(|cfg| format!("{cfg}\n")).collect();
        impls.push_str(&format!(
            "{cfgs}impl crate::world_rows::WorldRow for {module}::{row_type} {{\n    \
             type Table = {module}::{table}__TableHandle;\n    type Key = {key_type};\n}}\n",
            module = row.module,
            row_type = row.row,
        ));
        arms.push_str(&format!(
            "{cfgs}        \"{table}\" => Some(crate::world_rows::shape::<{}::{}>()),\n",
            row.module, row.row
        ));
    }
    format!(
        "// GENERATED by module/build.rs from the `#[table]` declarations of the claimable world-data \
         tables. DO NOT EDIT.\n{impls}#[cfg(test)]\npub(crate) fn shape_of(table: &str) -> \
         Option<std::rc::Rc<crate::world_rows::RowShape>> {{\n    match table {{\n{arms}        \
         _ => None,\n    }}\n}}\n"
    )
}

fn accessor_item(item: &str) -> Option<String> {
    let item = item.trim();
    // Teardown addresses table names, so an accessor cannot use a different stored name.
    if item
        .strip_prefix("name")
        .is_some_and(|rest| rest.trim_start().starts_with('='))
    {
        panic!(
            "build.rs: a Package table sets `name`; keep the accessor as its table name so \
             Package Teardown can empty it"
        );
    }
    let value = item
        .strip_prefix("accessor")?
        .trim_start()
        .strip_prefix('=')?
        .trim();
    (!value.is_empty() && value.chars().all(|c| c.is_alphanumeric() || c == '_'))
        .then(|| value.to_string())
}

fn transfer_table_name(path: &str) -> &str {
    let fn_name = path
        .rsplit("::")
        .next()
        .expect("rsplit yields at least one segment");
    fn_name.strip_prefix("sweep_transfer_").unwrap_or_else(|| {
        panic!(
            "build.rs: `character_owned!(transfer, fn {fn_name}(..))` must be named \
             `sweep_transfer_<table_accessor>` — the transfer payload pairs each mover with its \
             manifest entry by stripping that prefix, so any other spelling would ship rows \
             under a table name that does not exist."
        )
    })
}

fn write_out(out_dir: &str, name: &str, content: &str) {
    let dest = Path::new(out_dir).join(name);
    fs::write(&dest, content)
        .unwrap_or_else(|e| panic!("build.rs: cannot write {}: {e}", dest.display()));
}

fn package_mods_source(pkg_mods: &[(String, PathBuf)]) -> String {
    let mut out = String::new();
    out.push_str(
        "// GENERATED by module/build.rs from packages/*/src/mod.rs discovery. DO NOT EDIT.\n",
    );
    for (ident, mod_rs) in pkg_mods {
        let path = mod_rs
            .to_str()
            .unwrap_or_else(|| panic!("build.rs: {} is not a UTF-8 path", mod_rs.display()));
        out.push_str(&format!("#[path = {path:?}]\n"));
        out.push_str(&format!("pub mod pkg_{ident};\n"));
    }
    out
}

fn package_ident(name: &str) -> String {
    let ident: String = name
        .chars()
        .map(|c| if c == '-' { '_' } else { c })
        .collect();
    let valid = !ident.is_empty()
        && ident.chars().next().unwrap().is_ascii_alphabetic()
        && ident.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    if !valid {
        panic!(
            "build.rs: package folder name {name:?} does not map to a valid Rust identifier \
             (want [a-zA-Z][a-zA-Z0-9_-]*)"
        );
    }
    ident
}

fn core_module_path(src_root: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(src_root).unwrap_or_else(|_| {
        panic!(
            "build.rs: {} is not under {}",
            file.display(),
            src_root.display()
        )
    });
    let no_ext = rel.with_extension("");
    let segs: Vec<String> = no_ext
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let top = segs
        .first()
        .unwrap_or_else(|| panic!("build.rs: empty path under src/"))
        .clone();
    format!("crate::{top}")
}

fn module_path(src_root: &Path, file: &Path) -> String {
    let rel = file
        .strip_prefix(src_root)
        .expect("scanned files sit under their scan root")
        .with_extension("");
    let mut segments: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if segments.last().is_some_and(|last| last == "mod") {
        segments.pop();
    }
    format!("crate::{}", segments.join("::"))
}

fn strip_comments_and_strings(src: &str) -> String {
    strip_source(src).code
}

fn check_facade_reexport(file: &Path, scan_root: &Path, in_package: bool, name: &str) {
    let rel = match file.strip_prefix(scan_root) {
        Ok(r) => r,
        Err(_) => return,
    };
    let segs: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if rel.file_stem().map(|s| s == "mod").unwrap_or(false) {
        return;
    }
    let (facade, sub, collapsed) = if in_package && segs.len() == 1 {
        let sub = rel.file_stem().unwrap().to_string_lossy().into_owned();
        (
            scan_root.join("mod.rs"),
            sub,
            "the package root".to_string(),
        )
    } else if segs.len() == 2 {
        let dir = segs[0].clone();
        let sub = rel.file_stem().unwrap().to_string_lossy().into_owned();
        let facade_mod = scan_root.join(&dir).join("mod.rs");
        let facade_file = scan_root.join(format!("{dir}.rs"));
        let facade = if facade_mod.is_file() {
            facade_mod
        } else if facade_file.is_file() {
            facade_file
        } else {
            panic!(
                "build.rs: marker `{name}` in {} needs a facade module for `{dir}/`, but neither \
                 {dir}/mod.rs nor {dir}.rs exists under {}",
                file.display(),
                scan_root.display()
            );
        };
        (facade, sub, format!("`{dir}`"))
    } else {
        return;
    };
    let norm: String = source(&facade)
        .code
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    for vis in ["pub use ", "pub(crate) use "] {
        for path_head in [format!("{vis}{sub}::"), format!("{vis}self::{sub}::")] {
            let mut from = 0usize;
            while let Some(idx) = norm[from..].find(&path_head) {
                let stmt_start = from + idx + path_head.len();
                let stmt_end = norm[stmt_start..]
                    .find(';')
                    .map(|e| stmt_start + e)
                    .unwrap_or(norm.len());
                let tail = &norm[stmt_start..stmt_end];
                let toks: Vec<&str> = tail
                    .split(|c: char| !(c.is_alphanumeric() || c == '_'))
                    .filter(|t| !t.is_empty())
                    .collect();
                let names_it = tail.contains('*')
                    || toks.iter().enumerate().any(|(i, t)| {
                        *t == name && toks.get(i + 1).map(|n| *n != "as").unwrap_or(true)
                    });
                if names_it {
                    return;
                }
                from = stmt_end;
            }
        }
    }
    panic!(
        "build.rs: marker fn `{name}` in {} is NOT re-exported by its facade {} — the generated \
         registry path (collapsed to {collapsed}) would not resolve. Add `pub(crate) use \
         {sub}::*;` (or re-export `{name}` explicitly) to the facade.",
        file.display(),
        facade.display()
    );
}

fn try_match_character_owned(head: &str) -> Option<(&'static str, String)> {
    for kind in ["delete", "transfer", "not_transported"] {
        let prefix = format!("({kind},");
        let Some(rest) = head.strip_prefix(prefix.as_str()) else {
            continue;
        };
        let Some(name) = match_fn_name(rest) else {
            continue;
        };
        return Some((kind, name));
    }
    None
}

fn try_match_tick_pass(head: &str) -> Option<String> {
    let rest = head.strip_prefix('(')?;
    match_fn_name(rest)
}

fn try_match_hook(head: &str) -> Option<(String, String)> {
    let rest = head.strip_prefix('(')?.trim_start();
    let ev_end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    if ev_end == 0 {
        return None;
    }
    let event = rest[..ev_end].to_string();
    let rest = rest[ev_end..].trim_start().strip_prefix(',')?;
    let name = match_fn_name(rest)?;
    Some((event, name))
}

fn try_match_client_command(head: &str) -> Option<(String, String, String)> {
    let mut rest = head.strip_prefix('(')?;
    let mut ident_before = |separator: char| {
        let trimmed = rest.trim_start();
        let end = trimmed.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
        if end == 0 {
            return None;
        }
        rest = trimmed[end..].trim_start().strip_prefix(separator)?;
        Some(trimmed[..end].to_string())
    };
    Some((ident_before(',')?, ident_before(',')?, ident_before(')')?))
}

fn try_match_encounter_package(head: &str) -> Option<(String, String)> {
    let rest = head.strip_prefix('(')?.trim_start();
    let binding_end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    if binding_end == 0 {
        return None;
    }
    let binding = rest[..binding_end].to_string();
    let rest = rest[binding_end..].trim_start().strip_prefix(',')?;
    let name = match_fn_name(rest)?;
    Some((binding, name))
}

fn match_fn_name(rest: &str) -> Option<String> {
    let rest = rest.trim_start();
    let rest = rest.strip_prefix("fn ")?;
    let rest = rest.trim_start();
    let name_end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_'))?;
    if name_end == 0 {
        return None;
    }
    let name = &rest[..name_end];
    if rest[name_end..].trim_start().starts_with('(') {
        Some(name.to_string())
    } else {
        None
    }
}

fn scan_file(file: &Path, scan_root: &Path, in_package: bool, prefix: &str, reg: &mut Registries) {
    let source = source(file);
    let (raw, content) = (&source.raw, &source.code);
    if !registry_file_enabled(
        raw,
        std::env::var_os("CARGO_FEATURE_DEBUG_REDUCERS").is_some(),
    ) {
        return;
    }

    scan_marker(content, file, "character_owned!", |head, line| {
        match try_match_character_owned(head) {
            Some((kind, name)) => {
                check_facade_reexport(file, scan_root, in_package, &name);
                let path = format!("{prefix}::{name}");
                match kind {
                    "delete" => reg.delete.push(path),
                    "transfer" => reg.transfer.push(path),
                    "not_transported" => {
                        reg.transfer.push(path.clone());
                        if !in_package {
                            reg.not_transported.push(path);
                        }
                    }
                    _ => unreachable!(),
                }
            }
            None => panic!(
                "build.rs: malformed `character_owned!` marker in {}:{line} — expected exactly \
                 `character_owned!(delete, fn NAME(ctx, character_guid) {{ .. }})`, the declarative \
                 `transfer` form, or \
                 `character_owned!(not_transported, fn NAME())` (see the macro doc in src/lib.rs). \
                 A marker must never be silently skipped.",
                file.display()
            ),
        }
    });

    scan_marker(
        content,
        file,
        "game_tick_pass!",
        |head, line| match try_match_tick_pass(head) {
            Some(name) => {
                check_facade_reexport(file, scan_root, in_package, &name);
                reg.tick_passes.push(format!("{prefix}::{name}"));
            }
            None => panic!(
                "build.rs: malformed `game_tick_pass!` marker in {}:{line} — expected exactly \
                 `game_tick_pass!(fn NAME(ctx) {{ .. }})` (see the macro doc in src/lib.rs). A \
                 marker must never be silently skipped.",
                file.display()
            ),
        },
    );

    scan_marker(
        content,
        file,
        "game_hook!",
        |head, line| match try_match_hook(head) {
            Some((event, name)) => {
                if !compiled_hooks().any(|(name, _)| name == event) {
                    panic!(
                        "build.rs: `game_hook!` in {}:{line} names unknown event {event:?} — known \
                         events: {:?}. Extending the catalog means adding the payload struct + \
                         dispatch site in src/hooks.rs and the row in datascripts/runtime-scripts/events.json \
                         (payload_for aliases and fire_* fns are generated from that row).",
                        file.display(),
                        compiled_hooks().map(|(name, _)| name).collect::<Vec<_>>()
                    );
                }
                check_facade_reexport(file, scan_root, in_package, &name);
                reg.hooks.push((event, format!("{prefix}::{name}")));
            }
            None => panic!(
                "build.rs: malformed `game_hook!` marker in {}:{line} — expected exactly \
                 `game_hook!(EVENT, fn NAME(ctx, payload) {{ .. }})` (see the macro doc in \
                 src/lib.rs). A marker must never be silently skipped.",
                file.display()
            ),
        },
    );

    scan_marker(content, file, "game_client_command!", |head, line| {
        match try_match_client_command(head) {
            Some((parse, apply, reply)) => {
                if !in_package {
                    panic!(
                        "build.rs: `game_client_command!` in {}:{line} is core code; command meaning belongs to a Package",
                        file.display()
                    );
                }
                check_facade_reexport(file, scan_root, in_package, &parse);
                check_facade_reexport(file, scan_root, in_package, &apply);
                check_facade_reexport(file, scan_root, in_package, &reply);
                reg.client_commands.push((
                    format!("{prefix}::{parse}"),
                    format!("{prefix}::{apply}"),
                    format!("{prefix}::{reply}"),
                ));
            }
            None => panic!(
                "build.rs: malformed `game_client_command!` marker in {}:{line} — expected `game_client_command!(PARSE, APPLY, REPLY)`",
                file.display()
            ),
        }
    });

    if let Some(package) = prefix.strip_prefix("crate::pkg_") {
        for table in teardown_tables(content) {
            reg.package_tables.push((package.to_string(), table));
        }
    }

    // Package rows cannot reach the crate-private Realm Clock, so they stay on the host clock.
    let mut schedules = if in_package {
        Vec::new()
    } else {
        scheduled_tables(raw, content)
    };
    if !schedules.is_empty() {
        let module_cfgs = module_cfgs(scan_root, file, raw);
        for table in &mut schedules {
            table.cfgs.splice(0..0, module_cfgs.iter().cloned());
        }
    }
    scan_marker(content, file, "virtual_clock_exempt!", |head, line| {
        let accessor = head
            .strip_prefix('(')
            .and_then(|rest| leading_ident(rest.trim_start()))
            .unwrap_or_else(|| {
                panic!(
                    "build.rs: malformed `virtual_clock_exempt!` marker in {}:{line} — expected \
                     `virtual_clock_exempt!(table_accessor);`",
                    file.display()
                )
            });
        if !schedules.iter().any(|table| table.accessor == accessor) {
            panic!(
                "build.rs: `virtual_clock_exempt!({accessor})` in {}:{line} names no scheduled \
                 table declared in that file",
                file.display()
            );
        }
        reg.virtual_clock_exempt.push(accessor.to_string());
    });
    let module = module_path(scan_root, file);
    if !in_package {
        reg.reducers.extend(
            reducer_names(content)
                .into_iter()
                .map(|name| (name, module.clone())),
        );
    }
    reg.schedules
        .extend(schedules.into_iter().map(|table| (module.clone(), table)));

    scan_marker(content, file, "game_package_characters!", |head, line| {
        match (try_match_tick_pass(head), prefix.strip_prefix("crate::pkg_")) {
            (Some(name), Some(package)) => {
                check_facade_reexport(file, scan_root, in_package, &name);
                reg.package_characters
                    .push((package.to_string(), format!("{prefix}::{name}")));
            }
            (Some(_), None) => panic!(
                "build.rs: `game_package_characters!` in {}:{line} is core code; only a Package names its Characters",
                file.display()
            ),
            (None, _) => panic!(
                "build.rs: malformed `game_package_characters!` marker in {}:{line} — expected exactly \
                 `game_package_characters!(fn NAME(ctx) {{ .. }})`. A marker must never be silently \
                 skipped.",
                file.display()
            ),
        }
    });

    scan_marker(
        content,
        file,
        "encounter_package!",
        |head, line| match try_match_encounter_package(head) {
            Some((binding, name)) => {
                if !in_package {
                    panic!(
                        "build.rs: `encounter_package!` in {}:{line} is core code; encounter authority must live under packages/*/src/",
                        file.display()
                    );
                }
                check_facade_reexport(file, scan_root, in_package, &name);
                reg.encounter_packages
                    .push((binding, format!("{prefix}::{name}")));
            }
            None => panic!(
                "build.rs: malformed `encounter_package!` marker in {}:{line} — expected exactly \
                 `encounter_package!(BINDING, fn NAME(ctx, instance_id, signal) {{ .. }})`. A \
                 marker must never be silently skipped.",
                file.display()
            ),
        },
    );
}

// Discovery recognizes exact leading whole-file gates rather than general cfg expressions.
fn registry_file_enabled(source: &str, debug_reducers: bool) -> bool {
    debug_reducers || !debug_only_file(source)
}

fn debug_only_file(source: &str) -> bool {
    file_gate(source) == Some(DEBUG_REDUCERS_FILE_CFG)
}

fn scan_marker(content: &str, _file: &Path, marker: &str, mut on_hit: impl FnMut(&str, usize)) {
    let mut search_from = 0usize;
    while let Some(rel_idx) = content[search_from..].find(marker) {
        let idx = search_from + rel_idx;
        let head_start = idx + marker.len();
        let head = content[head_start..].trim_start();
        let line = content[..idx].matches('\n').count() + 1;
        on_hit(head, line);
        search_from = head_start;
    }
}

#[cfg(test)]
mod build_script_tests {
    use super::*;

    #[test]
    fn package_mod_paths_are_rust_string_literals() {
        let source = package_mods_source(&[(
            "example".to_string(),
            PathBuf::from(r#"C:\Users\Åsa "A" Lund\LyraCore\packages\example\src\mod.rs"#),
        )]);
        assert!(source.contains(
            r#"#[path = "C:\\Users\\Åsa \"A\" Lund\\LyraCore\\packages\\example\\src\\mod.rs"]"#
        ));
    }

    #[test]
    fn debug_only_registry_file_follows_the_feature() {
        let source =
            "#![cfg(feature = \"debug_reducers\")]\ncrate::game_tick_pass!(fn pass(ctx) {});\n";
        assert!(!registry_file_enabled(source, false));
        assert!(registry_file_enabled(source, true));
    }

    #[test]
    fn ordinary_registry_file_is_always_enabled() {
        let source = "crate::game_tick_pass!(fn pass(ctx) {});\n";
        assert!(registry_file_enabled(source, false));
        assert!(registry_file_enabled(source, true));
    }

    #[test]
    fn debug_cfg_lookalikes_do_not_disable_registry_discovery() {
        let comment = "// #![cfg(feature = \"debug_reducers\")]\nfn ordinary() {}\n";
        let string = "const NOTE: &str = \"#![cfg(feature = \\\"debug_reducers\\\")]\";\n";
        assert!(registry_file_enabled(comment, false));
        assert!(registry_file_enabled(string, false));
    }

    #[test]
    fn client_command_marker_names_one_parser_apply_operation_and_reply() {
        assert_eq!(
            try_match_client_command("(parse_order, apply_order, ORDER_RESULT);"),
            Some((
                "parse_order".to_string(),
                "apply_order".to_string(),
                "ORDER_RESULT".to_string()
            ))
        );
        assert_eq!(
            try_match_client_command("(parse_order, apply_order);"),
            None
        );
        assert_eq!(
            try_match_client_command("(, apply_order, ORDER_RESULT);"),
            None
        );
        assert_eq!(
            try_match_client_command("(parse_order, apply_order, );"),
            None
        );
        assert_eq!(
            try_match_client_command("(parse_order, apply_order, ORDER_RESULT, extra);"),
            None
        );
    }

    #[test]
    fn teardown_finds_each_table_by_its_own_accessor() {
        let source = "#[table(accessor = pkg_demo_one, public)]\nstruct One;\n\
                      #[spacetimedb::table(\n    index(accessor = by_due, btree(columns = [due, id])),\n    accessor = pkg_demo_two,\n)]\nstruct Two;\n\
                      #[derive(Clone)]\n#[tables(accessor = not_a_table)]\nstruct Three;\n";
        assert_eq!(teardown_tables(source), ["pkg_demo_one", "pkg_demo_two"]);
    }

    #[test]
    fn teardown_leaves_an_outbox_table_to_the_host() {
        let source = "#[table(\n    accessor = pkg_demo_message,\n    outbox(remote::idc_demo, on_result = answered)\n)]\nstruct Message;\n\
                      #[table(accessor = pkg_demo_outbox_log)]\nstruct Log;\n";
        assert_eq!(teardown_tables(source), ["pkg_demo_outbox_log"]);
    }

    #[test]
    #[should_panic(expected = "sets `name`")]
    fn a_package_table_with_its_own_name_fails_the_build() {
        teardown_tables("#[table(accessor = pkg_demo_one, name = other)]\nstruct One;\n");
    }

    #[test]
    fn the_virtual_clock_registers_every_scheduled_table_declaration() {
        let source = "#[table(accessor = game_one, scheduled(fire_one))]\n\
                      pub struct One {\n    #[primary_key]\n    #[auto_inc]\n    pub scheduled_id: u64,\n    pub scheduled_at: ScheduleAt,\n}\n\
                      #[cfg(feature = \"debug_reducers\")]\n\
                      #[table(\n    accessor = game_two,\n    scheduled(fire_two),\n    index(accessor = by_map, btree(columns = [map_id]))\n)]\n\
                      pub struct Two {\n    pub map_id: u32,\n    #[primary_key]\n    pub(crate) aura_id: u64,\n}\n\
                      #[table(accessor = game_plain)]\npub struct Plain {\n    #[primary_key]\n    pub id: u64,\n}\n";
        let table =
            |accessor: &str, reducer: &str, primary_key: &str, cfgs: &[&str]| ScheduledTable {
                accessor: accessor.to_string(),
                reducer: reducer.to_string(),
                primary_key: primary_key.to_string(),
                cfgs: cfgs.iter().map(|cfg| cfg.to_string()).collect(),
            };
        let debug = "#[cfg(feature = \"debug_reducers\")]";
        let tables = scheduled_tables(source, &strip_comments_and_strings(source));
        assert_eq!(
            tables,
            [
                table("game_one", "fire_one", "scheduled_id", &[]),
                table("game_two", "fire_two", "aura_id", &[debug]),
            ]
        );
        let generated = virtual_schedules_source(
            &tables
                .into_iter()
                .map(|table| ("crate::demo".to_string(), table))
                .collect::<Vec<_>>(),
        );
        assert!(generated.contains(&format!(
            "        {debug}\n        {{\n            use crate::demo::game_two;\n            $macro!($ctx, 1, game_two, aura_id, fire_two $(, $extra)*);"
        )));
    }

    #[test]
    fn unlisted_scheduled_tables_fire_after_the_listed_ones_by_accessor() {
        let mut accessors = [
            "game_package_party_refresh",
            "game_combat_check_schedule",
            "game_a_new_schedule",
            "game_melee_schedule",
        ];
        accessors.sort_by_key(|accessor| firing_rank(accessor));
        assert_eq!(
            accessors,
            [
                "game_melee_schedule",
                "game_combat_check_schedule",
                "game_a_new_schedule",
                "game_package_party_refresh",
            ]
        );
    }

    #[test]
    #[should_panic(expected = "no `#[primary_key]`")]
    fn a_scheduled_table_the_virtual_clock_cannot_address_fails_the_build() {
        let source =
            "#[table(accessor = game_one, scheduled(fire_one))]\nstruct One {\n    id: u64,\n}\n";
        scheduled_tables(source, source);
    }

    #[test]
    #[should_panic(expected = "supports no `at = ..` column")]
    fn a_renamed_schedule_column_fails_the_build() {
        let source = "#[table(accessor = game_one, scheduled(fire_one, at = due))]\nstruct One {\n    #[primary_key]\n    id: u64,\n}\n";
        scheduled_tables(source, source);
    }

    #[test]
    fn the_table_catalog_names_each_row_once_with_its_accessors_and_gates() {
        let raw = "#[table(accessor = game_chat, public)]\n\
                   #[table(accessor = game_chat_live, public, event)]\n\
                   pub struct Chat {\n    pub id: u64,\n}\n\
                   #[cfg(feature = \"debug_reducers\")]\n\
                   #[spacetimedb::table(\n    accessor = game_probe,\n    index(accessor = by_id, btree(columns = [id]))\n)]\n\
                   #[derive(Clone)]\npub struct Probe {\n    pub id: u64,\n}\n\
                   #[table(accessor = game_internal)]\npub(crate) struct Internal {\n    pub id: u64,\n}\n\
                   crate::outside_table_catalog!(game_internal);\n";
        let code = strip_comments_and_strings(raw);
        let rows = declared_rows(raw, &code);
        assert_eq!(
            rows.iter()
                .map(|row| (
                    row.row.as_str(),
                    row.accessors.clone(),
                    row.public,
                    row.cfgs.clone()
                ))
                .collect::<Vec<_>>(),
            [
                (
                    "Chat",
                    vec!["game_chat".to_string(), "game_chat_live".to_string()],
                    true,
                    vec![]
                ),
                (
                    "Probe",
                    vec!["game_probe".to_string()],
                    true,
                    vec!["#[cfg(feature = \"debug_reducers\")]".to_string()]
                ),
                ("Internal", vec!["game_internal".to_string()], false, vec![]),
            ]
        );
        assert_eq!(
            uncatalogued_accessors(&code, &rows, Path::new("demo.rs")),
            ["game_internal"]
        );
        assert_eq!(
            table_catalog_source(&[CatalogRow {
                module: "crate::demo".to_string(),
                cfgs: vec!["#[cfg(feature = \"debug_reducers\")]".to_string()],
                accessors: vec!["game_probe".to_string()],
                row: "Probe".to_string(),
                key_type: None,
            }])
            .lines()
            .skip(1)
            .collect::<Vec<_>>(),
            [
                "#[cfg(feature = \"debug_reducers\")]",
                "pub use crate::demo::{game_probe, Probe};"
            ]
        );
    }

    #[test]
    fn the_table_catalog_covers_every_table_declaration() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../module/src");
        let mut files = Vec::new();
        collect_rs_files(&src, &mut files);
        let mut uncovered = Vec::new();
        for file in &files {
            let raw = fs::read_to_string(file).unwrap();
            let code = strip_comments_and_strings(&raw);
            let written =
                code.matches("#[table(").count() + code.matches("#[spacetimedb::table(").count();
            let catalogued: usize = catalog_rows(&src, file)
                .iter()
                .map(|row| row.accessors.len())
                .sum();
            let kept_out = uncatalogued_accessors(&code, &declared_rows(&raw, &code), file).len();
            if catalogued + kept_out != written {
                uncovered.push(format!(
                    "{}: {written} declared, {catalogued} catalogued, {kept_out} kept out",
                    file.display()
                ));
            }
        }
        assert!(uncovered.is_empty(), "{uncovered:#?}");
    }

    #[test]
    fn the_row_loader_dispatch_names_each_world_table_by_its_handle_and_key_type() {
        let raw = "#[table(accessor = game_demo)]\npub struct Demo {\n    #[primary_key]\n    \
                   pub entry: u32,\n    pub name: String,\n}\n";
        let code = strip_comments_and_strings(raw);
        let rows: Vec<CatalogRow> = declared_rows(raw, &code)
            .into_iter()
            .map(|row| CatalogRow {
                module: "crate::demo".to_string(),
                cfgs: row.cfgs,
                accessors: row.accessors,
                row: row.row,
                key_type: row.key_type,
            })
            .collect();

        let source = world_rows_source(&rows, &["game_demo"]);

        assert!(
            source.contains(
                "impl crate::world_rows::WorldRow for crate::demo::Demo {\n    \
                 type Table = crate::demo::game_demo__TableHandle;\n    type Key = u32;\n}"
            ),
            "{source}"
        );
        assert!(
            source.contains(
                "\"game_demo\" => Some(crate::world_rows::shape::<crate::demo::Demo>()),"
            ),
            "{source}"
        );
    }

    #[test]
    #[should_panic(expected = "declares the world-data table `game_missing`")]
    fn a_world_data_table_no_struct_declares_fails_the_build() {
        world_rows_source(&[], &["game_missing"]);
    }

    #[test]
    #[should_panic(expected = "which no table in that file declares")]
    fn keeping_out_an_undeclared_table_fails_the_build() {
        let code = "crate::outside_table_catalog!(game_missing);\n";
        uncatalogued_accessors(code, &declared_rows(code, code), Path::new("demo.rs"));
    }

    #[test]
    fn a_package_registration_stops_after_teardown_and_core_code_never_does() {
        assert_eq!(
            gated("crate::pkg_demo::pass", "ctx: &C", "ctx", ""),
            "|ctx: &C| if crate::package_teardown::runs(ctx, \"demo\") { crate::pkg_demo::pass(ctx) } else {  }"
        );
        assert_eq!(
            gated("crate::hooks::pass", "ctx: &C", "ctx", ""),
            "crate::hooks::pass"
        );
    }
}
