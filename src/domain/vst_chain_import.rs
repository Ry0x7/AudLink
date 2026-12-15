//! Pure plugin-chain importer for Cantabile, Elgato Wave Link, Light Host and generic
//! JSON/XML plugin lists, plus fuzzy matching of imported entries onto the scanned catalog.

use std::collections::HashSet;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use crate::domain::models::{
    PluginDescriptor, PluginSlotState, MAX_CHANNEL_PLUGINS, MAX_IDENT_LEN,
};
use crate::domain::voicemeeter_import::{parse_bool_value, walk_xml_tags, XmlTag};
use crate::error::{AudioristError, Result};

/// Guard against accidentally loading huge non-chain files.
pub const MAX_VST_CHAIN_BYTES: usize = 2 * 1024 * 1024;
/// Upper bound on entries kept from one file (far above any real FX chain).
const MAX_IMPORTED_SPECS: usize = 64;
const MAX_SPEC_NAME_CHARS: usize = 128;
const MAX_JSON_DEPTH: usize = 32;

/// JSON keys whose arrays hold plugin entries.
const PLUGIN_LIST_KEYS: [&str; 5] = ["plugins", "vstplugins", "effects", "audioeffects", "plugin"];
/// JSON keys whose arrays may hold plugins mixed with other objects (entries need a path).
const MIXED_LIST_KEYS: [&str; 2] = ["rackslots", "objects"];
const NAME_KEYS: [&str; 5] = [
    "name",
    "title",
    "pluginname",
    "displayname",
    "descriptivename",
];
const PATH_KEYS: [&str; 9] = [
    "filename",
    "modulepath",
    "pluginpath",
    "path",
    "file",
    "dll",
    "vst3",
    "module",
    "identifier",
];

/// One plugin entry read from a foreign host's chain/rack file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedPluginSpec {
    pub name: String,
    pub path_hint: Option<String>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VstChainImportResult {
    pub source_host: String,
    pub specs: Vec<ImportedPluginSpec>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct VstChainImportSummary {
    pub source_host: String,
    pub channel_name: String,
    pub matched_plugins: Vec<String>,
    pub unmatched_plugins: Vec<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ListCtx {
    None,
    Plugins,
    Mixed,
}

/// Parses a plugin chain, auto-detecting Cantabile / Wave Link / generic JSON or
/// Light Host-style XML. Rejects empty, oversized, malformed or plugin-less files.
pub fn parse_vst_chain(
    content: &str,
    file_name_hint: Option<&str>,
) -> Result<VstChainImportResult> {
    if content.len() > MAX_VST_CHAIN_BYTES {
        return Err(AudioristError::validation(
            "vst_chain",
            format!(
                "file exceeds {} MiB limit",
                MAX_VST_CHAIN_BYTES / (1024 * 1024)
            ),
        ));
    }
    let body = content.trim_start_matches('\u{feff}').trim();
    if body.is_empty() {
        return Err(AudioristError::validation("vst_chain", "file is empty"));
    }
    let ext = file_name_hint
        .and_then(|n| Path::new(n).extension())
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();

    let mut out = Vec::new();
    let source_host = if body.starts_with('<') {
        walk_xml_tags(body, |tag| {
            if let XmlTag::Open(name, attrs) = tag {
                if matches!(name.as_str(), "plugin" | "vstplugin" | "filter") {
                    let get = |keys: &[&str]| keys.iter().find_map(|k| attrs.get(*k).cloned());
                    let enabled = match get(&["enabled"]).as_deref().and_then(parse_bool_value) {
                        Some(on) => on,
                        None => !get(&["bypass", "bypassed"])
                            .as_deref()
                            .and_then(parse_bool_value)
                            .unwrap_or(false),
                    };
                    push_spec(
                        &mut out,
                        get(&NAME_KEYS),
                        get(&["file", "path", "dll", "vst3", "module", "filename"]),
                        enabled,
                    );
                }
            }
        })?;
        "Light Host".to_owned()
    } else if body.starts_with('{') || body.starts_with('[') {
        let value: Value = serde_json::from_str(body)
            .map_err(|e| AudioristError::validation("vst_chain", format!("malformed JSON: {e}")))?;
        let has_key = |keys: &[&str]| {
            value.as_object().is_some_and(|o| {
                o.keys()
                    .any(|k| keys.contains(&k.to_ascii_lowercase().as_str()))
            })
        };
        let host = if ext.starts_with("cantabile") || has_key(&["rackslots", "objects"]) {
            "Cantabile"
        } else if has_key(&["effects", "vstplugins", "audioeffects", "inputs"]) {
            "Elgato Wave Link"
        } else {
            "Generic JSON"
        };
        let top_ctx = if value.is_array() {
            ListCtx::Plugins
        } else {
            ListCtx::None
        };
        collect_json(&value, top_ctx, 0, &mut out);
        host.to_owned()
    } else {
        return Err(AudioristError::validation(
            "vst_chain",
            "unrecognized format: expected a JSON or XML plugin chain",
        ));
    };

    if out.is_empty() {
        return Err(AudioristError::validation(
            "vst_chain",
            "no plugins found in file",
        ));
    }
    Ok(VstChainImportResult {
        source_host,
        specs: out,
    })
}

fn collect_json(value: &Value, ctx: ListCtx, depth: usize, out: &mut Vec<ImportedPluginSpec>) {
    if depth > MAX_JSON_DEPTH || out.len() >= MAX_IMPORTED_SPECS {
        return;
    }
    match value {
        Value::Array(items) => {
            for item in items {
                collect_json(item, ctx, depth + 1, out);
            }
        }
        Value::String(s) if ctx == ListCtx::Plugins => {
            let looks_like_path = s.contains(['\\', '/']) || s.contains('.');
            let path = looks_like_path.then(|| s.clone());
            push_spec(out, (!looks_like_path).then(|| s.clone()), path, true);
        }
        Value::Object(obj) => {
            if ctx != ListCtx::None && try_push_object(obj, ctx == ListCtx::Mixed, out) {
                return;
            }
            for (key, child) in obj {
                let key = key.to_ascii_lowercase();
                let child_ctx = if PLUGIN_LIST_KEYS.contains(&key.as_str()) {
                    ListCtx::Plugins
                } else if MIXED_LIST_KEYS.contains(&key.as_str()) {
                    ListCtx::Mixed
                } else {
                    ListCtx::None
                };
                collect_json(child, child_ctx, depth + 1, out);
            }
        }
        _ => {}
    }
}

/// Reads one JSON plugin entry; returns `false` when it isn't a plugin (so callers recurse).
fn try_push_object(
    obj: &Map<String, Value>,
    require_path: bool,
    out: &mut Vec<ImportedPluginSpec>,
) -> bool {
    let field = |keys: &[&str]| {
        keys.iter().find_map(|want| {
            obj.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(want))
                .map(|(_, v)| v)
        })
    };
    let text = |keys: &[&str]| {
        field(keys)
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let flag = |keys: &[&str]| {
        field(keys).and_then(|v| match v {
            Value::Bool(b) => Some(*b),
            Value::Number(n) => n.as_f64().map(|n| n != 0.0),
            Value::String(s) => parse_bool_value(s),
            _ => None,
        })
    };
    let name = text(&NAME_KEYS);
    let path = text(&PATH_KEYS);
    if (require_path && path.is_none()) || (name.is_none() && path.is_none()) {
        return false;
    }
    let enabled = flag(&["enabled", "isenabled"])
        .or_else(|| flag(&["bypassed", "isbypassed", "bypass"]).map(|b| !b))
        .or_else(|| flag(&["running"]))
        .unwrap_or(true);
    push_spec(out, name, path, enabled);
    true
}

/// Sanitizes and appends a spec, skipping nameless, duplicate or over-cap entries.
fn push_spec(
    out: &mut Vec<ImportedPluginSpec>,
    name: Option<String>,
    path: Option<String>,
    enabled: bool,
) {
    if out.len() >= MAX_IMPORTED_SPECS {
        return;
    }
    let path_hint = path
        .map(|p| p.trim().to_owned())
        .filter(|p| !p.is_empty() && p.len() <= MAX_IDENT_LEN && !p.chars().any(char::is_control));
    let name: String = name
        .or_else(|| path_hint.as_deref().map(|p| file_stem(p).to_owned()))
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_SPEC_NAME_CHARS)
        .collect();
    let name = name.trim().to_owned();
    if name.is_empty() {
        return;
    }
    let key = (
        normalize_name(&name),
        path_hint.as_deref().map(normalize_path),
    );
    if out.iter().any(|s| {
        (
            normalize_name(&s.name),
            s.path_hint.as_deref().map(normalize_path),
        ) == key
    }) {
        return;
    }
    out.push(ImportedPluginSpec {
        name,
        path_hint,
        enabled,
    });
}

/// Maps imported specs onto scanned plugins (path → file stem → exact name → closest name
/// substring), skipping plugins already in `existing_slots` and capping at
/// [`MAX_CHANNEL_PLUGINS`]. Returns the new slots and the names left unmatched.
pub fn match_imported_plugins_to_catalog(
    specs: &[ImportedPluginSpec],
    catalog: &[PluginDescriptor],
    existing_slots: &[PluginSlotState],
) -> (Vec<PluginSlotState>, Vec<String>) {
    let mut used: HashSet<String> = existing_slots
        .iter()
        .flat_map(|s| [s.plugin_id.to_ascii_lowercase(), normalize_path(&s.path)])
        .collect();
    let mut room = MAX_CHANNEL_PLUGINS.saturating_sub(existing_slots.len());
    let mut slots = Vec::new();
    let mut unmatched = Vec::new();
    for spec in specs {
        let Some(desc) = find_catalog_match(spec, catalog) else {
            unmatched.push(spec.name.clone());
            continue;
        };
        let (id_key, path_key) = (desc.id.to_ascii_lowercase(), normalize_path(&desc.path));
        if used.contains(&id_key) || used.contains(&path_key) {
            continue;
        }
        if room == 0 {
            unmatched.push(format!("{} (rack full)", spec.name));
            continue;
        }
        room -= 1;
        used.insert(id_key);
        used.insert(path_key);
        let mut slot = PluginSlotState::from(desc.clone());
        slot.enabled = spec.enabled;
        slots.push(slot);
    }
    (slots, unmatched)
}

fn find_catalog_match<'a>(
    spec: &ImportedPluginSpec,
    catalog: &'a [PluginDescriptor],
) -> Option<&'a PluginDescriptor> {
    if let Some(hint) = spec.path_hint.as_deref() {
        let hint_path = normalize_path(hint);
        if let Some(d) = catalog
            .iter()
            .find(|d| normalize_path(&d.path) == hint_path)
        {
            return Some(d);
        }
        let hint_stem = file_stem(hint).to_ascii_lowercase();
        if let Some(d) = catalog
            .iter()
            .find(|d| !hint_stem.is_empty() && file_stem(&d.path).to_ascii_lowercase() == hint_stem)
        {
            return Some(d);
        }
    }
    let wanted = normalize_name(&spec.name);
    if wanted.is_empty() {
        return None;
    }
    if let Some(d) = catalog.iter().find(|d| normalize_name(&d.name) == wanted) {
        return Some(d);
    }
    if wanted.len() < 4 {
        return None;
    }
    catalog
        .iter()
        .filter_map(|d| {
            let have = normalize_name(&d.name);
            (have.len() >= 4 && (have.contains(&wanted) || wanted.contains(&have)))
                .then(|| (have.len().abs_diff(wanted.len()), d))
        })
        .min_by_key(|(diff, _)| *diff)
        .map(|(_, d)| d)
}

fn normalize_name(name: &str) -> String {
    name.chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

fn normalize_path(path: &str) -> String {
    path.trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// File name without directories or the final extension, for `\` and `/` separators alike.
fn file_stem(path: &str) -> &str {
    let file = path
        .trim_end_matches(['\\', '/'])
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or_default();
    match file.rfind('.') {
        Some(dot) if dot > 0 => &file[..dot],
        _ => file,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::models::PluginFormat;

    fn desc(name: &str, path: &str) -> PluginDescriptor {
        PluginDescriptor {
            id: format!("id:{}", path.to_ascii_lowercase()),
            name: name.to_owned(),
            vendor: "Test".to_owned(),
            format: PluginFormat::Vst3,
            path: path.to_owned(),
        }
    }

    fn catalog() -> Vec<PluginDescriptor> {
        vec![
            desc(
                "Pro-Q 3",
                r"C:\Program Files\Common Files\VST3\FabFilter Pro-Q 3.vst3",
            ),
            desc("ReaEQ", r"C:\Program Files\VSTPlugins\reaeq-standalone.dll"),
            desc("Nectar 4 Elements", r"C:\VST3\Nectar 4 Elements.vst3"),
            desc("ValhallaSupermassive", r"C:\VST3\ValhallaSupermassive.vst3"),
        ]
    }

    fn spec(name: &str, path: Option<&str>, enabled: bool) -> ImportedPluginSpec {
        ImportedPluginSpec {
            name: name.to_owned(),
            path_hint: path.map(str::to_owned),
            enabled,
        }
    }

    #[test]
    fn parses_cantabile_rack_json() {
        let json = r#"{
            "type": "rack",
            "rackSlots": [
                {"name": "Media Player"},
                {"plugin": {"name": "Pro-Q 3", "fileName": "C:\\VST3\\FabFilter Pro-Q 3.vst3", "bypassed": true}},
                {"title": "ReaEQ", "modulePath": "C:\\VSTPlugins\\reaeq-standalone.dll", "running": true}
            ]
        }"#;
        let r = parse_vst_chain(json, Some("Vocal.cantabileRack")).unwrap();
        assert_eq!(r.source_host, "Cantabile");
        assert_eq!(
            r.specs,
            vec![
                spec("Pro-Q 3", Some(r"C:\VST3\FabFilter Pro-Q 3.vst3"), false),
                spec("ReaEQ", Some(r"C:\VSTPlugins\reaeq-standalone.dll"), true),
            ]
        );
    }

    #[test]
    fn parses_wave_link_inputs_effects() {
        let json = r#"{
            "inputs": [{
                "name": "Microphone",
                "effects": [
                    {"name": "Nectar 4 Elements", "pluginPath": "C:\\VST3\\Nectar 4 Elements.vst3", "isEnabled": true},
                    {"name": "ValhallaSupermassive", "identifier": "valhalla.supermassive", "isBypassed": "1"}
                ]
            }]
        }"#;
        let r = parse_vst_chain(json, Some("wavelink.json")).unwrap();
        assert_eq!(r.source_host, "Elgato Wave Link");
        assert_eq!(r.specs.len(), 2);
        assert!(r.specs[0].enabled);
        assert!(!r.specs[1].enabled, "isBypassed must disable the slot");
        assert_eq!(
            r.specs[1].path_hint.as_deref(),
            Some("valhalla.supermassive")
        );
    }

    #[test]
    fn parses_light_host_xml() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
            <KNOWNPLUGINS>
              <PLUGIN name="Pro-Q 3" file="C:\VST3\FabFilter Pro-Q 3.vst3" bypass="0"/>
              <PLUGIN name="ReaEQ &amp; Co" file="C:\VSTPlugins\reaeq-standalone.dll" bypassed="true"/>
            </KNOWNPLUGINS>"#;
        let r = parse_vst_chain(xml, Some("Light Host.settings")).unwrap();
        assert_eq!(r.source_host, "Light Host");
        assert_eq!(r.specs.len(), 2);
        assert!(r.specs[0].enabled);
        assert_eq!(r.specs[1].name, "ReaEQ & Co");
        assert!(!r.specs[1].enabled);
    }

    #[test]
    fn parses_generic_json_array_and_dedupes() {
        let json = r#"[
            {"name": "ReaEQ"},
            "C:\\VST3\\ValhallaSupermassive.vst3",
            {"name": "reaeq"},
            {"name": "Pro-Q 3", "enabled": false}
        ]"#;
        let r = parse_vst_chain(json, None).unwrap();
        assert_eq!(r.source_host, "Generic JSON");
        let names: Vec<_> = r.specs.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["ReaEQ", "ValhallaSupermassive", "Pro-Q 3"]);
        assert!(!r.specs[2].enabled);
    }

    #[test]
    fn rejects_oversized_empty_malformed_and_pluginless_files() {
        let big = format!("[{}]", " ".repeat(MAX_VST_CHAIN_BYTES));
        for (content, why) in [
            (big.as_str(), "limit"),
            ("\u{feff}  \n ", "empty"),
            ("{\"plugins\": [", "malformed JSON"),
            ("<PLUGIN name=\"x\">", "unclosed"),
            ("plain text", "unrecognized"),
            ("{\"song\": {\"tempo\": 120}}", "no plugins"),
        ] {
            let err = parse_vst_chain(content, None).unwrap_err().to_string();
            assert!(err.contains(why), "{why}: {err}");
        }
    }

    #[test]
    fn matches_catalog_by_path_stem_and_name() {
        let specs = vec![
            spec(
                "Whatever",
                Some(r"c:/program files/common files/vst3/fabfilter pro-q 3.vst3"),
                true,
            ),
            spec("Renamed", Some(r"D:\Elsewhere\reaeq-standalone.dll"), true),
            spec("nectar 4 elements", None, false),
            spec("Supermassive", None, true),
            spec("Unknown Comp", None, true),
        ];
        let (slots, unmatched) = match_imported_plugins_to_catalog(&specs, &catalog(), &[]);
        let names: Vec<_> = slots.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "Pro-Q 3",
                "ReaEQ",
                "Nectar 4 Elements",
                "ValhallaSupermassive"
            ]
        );
        assert!(!slots[2].enabled, "bypass state must carry over");
        assert_eq!(unmatched, ["Unknown Comp"]);
    }

    #[test]
    fn skips_loaded_plugins_and_respects_rack_cap() {
        let cat = catalog();
        let existing: Vec<PluginSlotState> =
            vec![PluginSlotState::from(cat[1].clone()); MAX_CHANNEL_PLUGINS - 1];
        let specs = vec![
            spec("ReaEQ", None, true),
            spec("Pro-Q 3", None, true),
            spec("Nectar 4 Elements", None, true),
        ];
        let (slots, unmatched) = match_imported_plugins_to_catalog(&specs, &cat, &existing);
        assert_eq!(slots.len(), 1);
        assert_eq!(slots[0].name, "Pro-Q 3");
        assert_eq!(unmatched, ["Nectar 4 Elements (rack full)"]);
    }
}
