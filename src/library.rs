//! Printers from another slicer installed on this computer. OrcaSlicer and Bambu Studio ship
//! profiles for well over a thousand printers, one folder per maker. This finds those folders,
//! lists the makers, models and nozzles in them, and reads one printer with the filaments and
//! print settings made for it, through `import::convert` like any imported preset.
//!
//! Nothing is copied into HybridSliceCraft: the profiles are read where they are installed.

use crate::import::{convert, Imported};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

type Map = serde_json::Map<String, Value>;

/// One folder of maker profiles, and the program it belongs to.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub label: String,
    pub dir: PathBuf,
}

/// One printer preset of a maker: the model, its nozzle and the preset's own name.
#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    pub model: String,
    pub nozzle: String,
    pub preset: String,
}

/// Where the two programs keep their profiles, on this kind of computer: first the folders
/// they are installed in, then the copies they keep among their own settings.
fn candidates() -> Vec<(&'static str, PathBuf)> {
    let mut out: Vec<(&'static str, PathBuf)> = Vec::new();
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    if let Some(d) = env("HYBRIDSLICECRAFT_SLICER_PROFILES") {
        out.push(("Slicer profiles", d));
    }
    #[cfg(target_os = "windows")]
    {
        for pf in [env("ProgramFiles"), env("ProgramW6432"), env("LOCALAPPDATA").map(|d| d.join("Programs"))].into_iter().flatten() {
            out.push(("OrcaSlicer", pf.join("OrcaSlicer").join("resources").join("profiles")));
            out.push(("Bambu Studio", pf.join("Bambu Studio").join("resources").join("profiles")));
        }
        if let Some(a) = env("APPDATA") {
            out.push(("OrcaSlicer", a.join("OrcaSlicer").join("system")));
            out.push(("Bambu Studio", a.join("BambuStudio").join("system")));
        }
    }
    #[cfg(target_os = "macos")]
    {
        let home = env("HOME").unwrap_or_default();
        for apps in [PathBuf::from("/Applications"), home.join("Applications")] {
            out.push(("OrcaSlicer", apps.join("OrcaSlicer.app/Contents/Resources/profiles")));
            out.push(("Bambu Studio", apps.join("BambuStudio.app/Contents/Resources/profiles")));
        }
        out.push(("OrcaSlicer", home.join("Library/Application Support/OrcaSlicer/system")));
        out.push(("Bambu Studio", home.join("Library/Application Support/BambuStudio/system")));
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let home = env("HOME").unwrap_or_default();
        let data = env("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
        let config = env("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        for flatpaks in [PathBuf::from("/var/lib/flatpak/app"), data.join("flatpak/app")] {
            for id in ["io.github.orcaslicer.OrcaSlicer", "io.github.softfever.OrcaSlicer"] {
                out.push(("OrcaSlicer", flatpaks.join(id).join("current/active/files/share/OrcaSlicer/resources/profiles")));
            }
            out.push(("Bambu Studio", flatpaks.join("com.bambulab.BambuStudio/current/active/files/share/BambuStudio/resources/profiles")));
        }
        for root in ["/usr/share", "/usr/local/share", "/opt"] {
            out.push(("OrcaSlicer", Path::new(root).join("OrcaSlicer/resources/profiles")));
            out.push(("Bambu Studio", Path::new(root).join("BambuStudio/resources/profiles")));
            out.push(("Bambu Studio", Path::new(root).join("bambu-studio/resources/profiles")));
        }
        out.push(("OrcaSlicer", config.join("OrcaSlicer/system")));
        out.push(("OrcaSlicer", home.join(".var/app/io.github.orcaslicer.OrcaSlicer/config/OrcaSlicer/system")));
        out.push(("OrcaSlicer", home.join(".var/app/io.github.softfever.OrcaSlicer/config/OrcaSlicer/system")));
        out.push(("Bambu Studio", config.join("BambuStudio/system")));
        out.push(("Bambu Studio", home.join(".var/app/com.bambulab.BambuStudio/config/BambuStudio/system")));
    }
    out
}

/// The installed profile folders, one per program: the first place that holds any makers.
pub fn find_sources() -> Vec<Source> {
    let mut out: Vec<Source> = Vec::new();
    for (label, dir) in candidates() {
        if out.iter().any(|s| s.label == label) {
            continue;
        }
        if !vendors_in(&dir).is_empty() {
            out.push(Source { label: label.into(), dir });
        }
    }
    out
}

/// A folder the person pointed at: the profiles folder itself, or the program's folder,
/// its `resources` folder or its settings folder around it.
pub fn source_at(dir: &Path) -> Option<Source> {
    let tries = [dir.to_path_buf(), dir.join("profiles"), dir.join("resources/profiles"), dir.join("Contents/Resources/profiles"), dir.join("system")];
    let found = tries.into_iter().find(|d| !vendors_in(d).is_empty())?;
    let label = dir.file_name().map(|n| n.to_string_lossy().trim_end_matches(".app").to_string()).unwrap_or_else(|| "Slicer profiles".into());
    Some(Source { label, dir: found })
}

fn read_json(path: &Path) -> Option<Map> {
    // Profiles are small; a big file here is not one.
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > 16 << 20 {
        return None;
    }
    match serde_json::from_slice::<Value>(&std::fs::read(path).ok()?).ok()? {
        Value::Object(m) => Some(m),
        _ => None,
    }
}

/// The makers' index files in a folder: `<Maker>.json` that lists printer models.
fn vendors_in(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<String> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json") && dir.join(p.file_stem().unwrap_or_default()).is_dir())
        .filter(|p| read_json(p).and_then(|m| m.get("machine_model_list").and_then(Value::as_array).map(|l| !l.is_empty())).unwrap_or(false))
        .filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().into_owned()))
        .collect();
    out.sort_by_key(|v| v.to_lowercase());
    out
}

/// The makers in a profile folder that have printers.
pub fn vendors(src: &Source) -> Vec<String> {
    vendors_in(&src.dir)
}

/// The `name` and file of every entry of one list of a maker's index.
fn index_list(index: &Map, list: &str) -> Vec<(String, String)> {
    index
        .get(list)
        .and_then(Value::as_array)
        .map(|l| {
            l.iter()
                .filter_map(|e| Some((e.get("name")?.as_str()?.to_string(), e.get("sub_path")?.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default()
}

fn text<'a>(m: &'a Map, key: &str) -> Option<&'a str> {
    match m.get(key)? {
        Value::String(s) => Some(s.as_str()),
        Value::Array(a) => a.first()?.as_str(),
        _ => None,
    }
}

/// Every printer preset of one maker that a person can choose, by model and nozzle.
pub fn machines(src: &Source, vendor: &str) -> Vec<Machine> {
    let Some(index) = read_json(&src.dir.join(format!("{vendor}.json"))) else { return Vec::new() };
    let mut out: Vec<Machine> = index_list(&index, "machine_list")
        .into_iter()
        .filter_map(|(name, sub)| {
            let m = read_json(&src.dir.join(vendor).join(sub))?;
            if text(&m, "instantiation") != Some("true") {
                return None;
            }
            let nozzle = text(&m, "printer_variant").or_else(|| text(&m, "nozzle_diameter")).unwrap_or("").to_string();
            let model = text(&m, "printer_model").map(str::to_string).unwrap_or_else(|| name.trim_end_matches(&format!(" {nozzle} nozzle")).to_string());
            Some(Machine { model, nozzle, preset: name })
        })
        .collect();
    out.sort_by(|a, b| a.model.to_lowercase().cmp(&b.model.to_lowercase()).then(a.nozzle.cmp(&b.nozzle)));
    out
}

/// Presets of a folder by name, read when first asked for. A name is looked up in the chosen
/// maker's index first, then in the others (shared filament libraries live in their own).
struct Profiles {
    files: HashMap<String, PathBuf>,
    read: HashMap<String, Option<Map>>,
}

impl Profiles {
    fn new(src: &Source, vendor: &str) -> Profiles {
        let mut files = HashMap::new();
        let mut makers: Vec<String> = std::fs::read_dir(&src.dir)
            .map(|d| d.flatten().filter_map(|e| e.path().file_stem().map(|s| s.to_string_lossy().into_owned())).filter(|s| src.dir.join(format!("{s}.json")).is_file()).collect())
            .unwrap_or_default();
        makers.sort();
        makers.dedup();
        // The chosen maker last, so its own presets win where two share a name.
        makers.retain(|m| m != vendor);
        makers.push(vendor.to_string());
        for maker in makers {
            let Some(index) = read_json(&src.dir.join(format!("{maker}.json"))) else { continue };
            for list in ["machine_list", "process_list", "filament_list"] {
                for (name, sub) in index_list(&index, list) {
                    files.insert(name, src.dir.join(&maker).join(sub));
                }
            }
        }
        Profiles { files, read: HashMap::new() }
    }

    fn get(&mut self, name: &str) -> Option<&Map> {
        if !self.read.contains_key(name) {
            let m = self.files.get(name).and_then(|p| read_json(p));
            self.read.insert(name.to_string(), m);
        }
        self.read.get(name)?.as_ref()
    }

    /// A preset and the presets it inherits from, as far as they can be found.
    fn with_parents(&mut self, name: &str, into: &mut Vec<String>) {
        let mut next = Some(name.to_string());
        while let Some(n) = next.take() {
            if into.contains(&n) || into.len() > 2000 {
                break;
            }
            let Some(m) = self.get(&n) else { break };
            next = text(m, "inherits").filter(|s| !s.is_empty()).map(str::to_string);
            into.push(n);
        }
    }

    /// The printers a preset says it is made for, its own list or the nearest parent's.
    fn compatible(&mut self, name: &str) -> Vec<String> {
        let mut chain = Vec::new();
        self.with_parents(name, &mut chain);
        for n in chain {
            if let Some(list) = self.get(&n).and_then(|m| m.get("compatible_printers")).and_then(Value::as_array) {
                if !list.is_empty() {
                    return list.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
                }
            }
        }
        Vec::new()
    }
}

/// One printer preset of a maker, with the filaments and print settings made for it.
pub fn import(src: &Source, vendor: &str, preset: &str) -> Imported {
    let mut lib = Profiles::new(src, vendor);
    let mut names = Vec::new();
    if lib.get(preset).is_none() {
        let mut out = Imported::default();
        out.notes.push(format!("{preset}: not found in {}", src.dir.display()));
        return out;
    }
    lib.with_parents(preset, &mut names);
    let index = read_json(&src.dir.join(format!("{vendor}.json"))).unwrap_or_default();
    let mut matched = HashSet::new();
    for list in ["process_list", "filament_list"] {
        for (name, _) in index_list(&index, list) {
            let own = lib.get(&name).is_some_and(|m| text(m, "instantiation") == Some("true"));
            if own && lib.compatible(&name).iter().any(|p| p == preset) {
                matched.insert(name.clone());
                lib.with_parents(&name, &mut names);
            }
        }
    }
    let docs: Vec<(String, Map)> = names.iter().filter_map(|n| Some((format!("{n}.json"), lib.get(n)?.clone()))).collect();
    let mut out = convert(docs);
    // Parents only fill in settings; `convert` keeps a preset that was asked for.
    out.filaments.retain(|f| matched.contains(&f.name));
    out.processes.retain(|p| matched.contains(&p.name));
    out.printers.retain(|p| p.name == preset);
    if out.processes.is_empty() {
        out.notes.push(format!("{preset}: the maker's profiles have no print settings made for this printer, so ours are used."));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Source {
        Source { label: "Test".into(), dir: Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/slicer-profiles") }
    }

    #[test]
    fn the_makers_and_their_printers_are_listed() {
        let src = fixture();
        // The shared filament library lists no printers, so it is not a maker.
        assert_eq!(vendors(&src), vec!["Acme".to_string()]);
        let m = machines(&src, "Acme");
        let names: Vec<_> = m.iter().map(|m| (m.model.as_str(), m.nozzle.as_str())).collect();
        assert_eq!(names, vec![("Acme One", "0.4"), ("Acme One", "0.6"), ("Acme Two", "0.4")]);
        assert_eq!(m[0].preset, "Acme One 0.4 nozzle");
    }

    #[test]
    fn a_printer_comes_with_the_filaments_and_settings_made_for_it() {
        let imp = import(&fixture(), "Acme", "Acme One 0.4 nozzle");
        assert_eq!(imp.printers.len(), 1);
        let p = &imp.printers[0];
        assert_eq!(p.name, "Acme One 0.4 nozzle");
        // The bed and height come from the printer's own file, the firmware from its parent.
        assert!((p.bed_x - 235.0).abs() < 1e-3 && (p.bed_y - 230.0).abs() < 1e-3 && (p.height - 260.0).abs() < 1e-3, "{p:?}");
        assert_eq!(p.firmware, crate::profiles::Firmware::Klipper);
        let mut procs: Vec<_> = imp.processes.iter().map(|p| p.name.as_str()).collect();
        procs.sort();
        assert_eq!(procs, vec!["0.12mm Fine @Acme One", "0.20mm Standard @Acme One"]);
        let fine = imp.processes.iter().find(|p| p.name.starts_with("0.12")).unwrap();
        assert!((fine.layer_height - 0.12).abs() < 1e-4);
        // Its walls come from the shared parent preset.
        assert_eq!(fine.walls, 3);
        let fil: Vec<_> = imp.filaments.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(fil, vec!["Acme PLA @Acme One"]);
        // Temperatures from the filament, density from the shared library it inherits from.
        let pla = &imp.filaments[0];
        assert!((pla.nozzle - 215.0).abs() < 1e-3 && (pla.density - 1.26).abs() < 1e-3, "{pla:?}");
    }

    #[test]
    fn another_nozzle_brings_only_its_own_settings() {
        let imp = import(&fixture(), "Acme", "Acme One 0.6 nozzle");
        assert_eq!(imp.processes.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), vec!["0.30mm Draft @Acme One 0.6"]);
        assert_eq!(imp.filaments.len(), 1);
        let none = import(&fixture(), "Acme", "Acme Two 0.4 nozzle");
        assert!(none.processes.is_empty() && none.filaments.is_empty());
        assert!(none.notes.iter().any(|n| n.contains("no print settings")));
    }

    /// Reads a real profiles folder: `HYBRIDSLICECRAFT_SLICER_PROFILES=<folder> cargo test
    /// installed_profiles -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn installed_profiles_come_in_whole() {
        let Some(dir) = std::env::var_os("HYBRIDSLICECRAFT_SLICER_PROFILES") else { return };
        let src = source_at(Path::new(&dir)).expect("a profiles folder");
        for vendor in vendors(&src) {
            let t = std::time::Instant::now();
            let list = machines(&src, &vendor);
            println!("{vendor}: {} printers listed in {:?}", list.len(), t.elapsed());
            assert!(!list.is_empty());
            for m in list.iter().step_by((list.len() / 6).max(1)) {
                let t = std::time::Instant::now();
                let imp = import(&src, &vendor, &m.preset);
                let p = &imp.printers[0];
                println!("  {} ({} mm): bed {}x{}x{}, {} filaments, {} print settings, {:?}", m.model, m.nozzle, p.bed_x, p.bed_y, p.height, imp.filaments.len(), imp.processes.len(), t.elapsed());
                assert!(p.bed_x > 50.0 && p.bed_y > 50.0 && p.height > 50.0, "{}", m.preset);
                assert!(!imp.processes.is_empty() && !imp.filaments.is_empty(), "{}", m.preset);
            }
        }
    }

    #[test]
    fn a_folder_without_profiles_is_no_source() {
        let dir = std::env::temp_dir().join(format!("hsc-no-profiles-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(source_at(&dir).is_none());
        // The folder above the profiles is accepted too.
        let src = source_at(&fixture().dir.parent().unwrap().join("slicer-install")).expect("found through resources/profiles");
        assert!(src.dir.ends_with("resources/profiles"));
        assert_eq!(vendors(&src), vec!["Tiny".to_string()]);
        let imp = import(&src, "Tiny", "missing");
        assert_eq!(imp.count(), 0);
        assert!(!imp.notes.is_empty());
    }
}
