//! Repository language breakdown for `GET /projects/:id/languages`: bytes per language over the
//! files of a commit, like GitLab's Linguist stats. Only programming and markup languages count
//! (data and prose such as JSON, YAML or Markdown do not), and vendored or minified files are
//! skipped.
//! shortcut: detection is by file name and extension only (no content heuristics, no
//! .gitattributes overrides); good enough for the bar, upgrade if exact Linguist parity matters.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use gix::ObjectId;

use crate::error::{ApiError, ApiResult};

/// Languages with their share in percent, largest first.
pub type Breakdown = Vec<(&'static str, f64)>;

/// Results per (project, commit): a commit's breakdown never changes.
static CACHE: LazyLock<Mutex<HashMap<(i64, ObjectId), Breakdown>>> =
    LazyLock::new(Default::default);

pub fn language_of(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let by_name = match name {
        "Dockerfile" | "Containerfile" => Some("Dockerfile"),
        "Makefile" | "GNUmakefile" | "makefile" => Some("Makefile"),
        "CMakeLists.txt" => Some("CMake"),
        "Rakefile" | "Gemfile" => Some("Ruby"),
        "Jenkinsfile" => Some("Groovy"),
        _ => None,
    };
    if by_name.is_some() {
        return by_name;
    }
    let ext = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match ext.as_str() {
        "rs" => "Rust",
        "vue" => "Vue",
        "js" | "mjs" | "cjs" | "jsx" => "JavaScript",
        "ts" | "mts" | "cts" => "TypeScript",
        "tsx" => "TSX",
        "py" | "pyw" => "Python",
        "go" => "Go",
        "c" | "h" => "C",
        "cpp" | "cc" | "cxx" | "hpp" | "hh" | "hxx" | "ipp" => "C++",
        "cs" => "C#",
        "java" => "Java",
        "kt" | "kts" => "Kotlin",
        "swift" => "Swift",
        "rb" => "Ruby",
        "php" => "PHP",
        "sh" | "bash" | "zsh" => "Shell",
        "ps1" | "psm1" => "PowerShell",
        "bat" | "cmd" => "Batchfile",
        "html" | "htm" => "HTML",
        "css" => "CSS",
        "scss" => "SCSS",
        "sass" => "Sass",
        "less" => "Less",
        "lua" => "Lua",
        "pl" | "pm" => "Perl",
        "hs" => "Haskell",
        "scala" | "sc" => "Scala",
        "dart" => "Dart",
        "ex" | "exs" => "Elixir",
        "erl" | "hrl" => "Erlang",
        "clj" | "cljs" | "cljc" => "Clojure",
        "zig" => "Zig",
        "nim" => "Nim",
        "ml" | "mli" => "OCaml",
        "fs" | "fsx" | "fsi" => "F#",
        "vb" => "Visual Basic .NET",
        "m" => "Objective-C",
        "mm" => "Objective-C++",
        "r" => "R",
        "jl" => "Julia",
        "groovy" | "gradle" => "Groovy",
        "svelte" => "Svelte",
        "astro" => "Astro",
        "mk" => "Makefile",
        "cmake" => "CMake",
        "nix" => "Nix",
        "qml" => "QML",
        "asm" | "s" => "Assembly",
        "vim" => "Vim Script",
        "el" => "Emacs Lisp",
        "f90" | "f95" | "f03" => "Fortran",
        "pas" => "Pascal",
        "sol" => "Solidity",
        "tf" | "hcl" => "HCL",
        "glsl" | "vert" | "frag" => "GLSL",
        "tex" => "TeX",
        "ipynb" => "Jupyter Notebook",
        "elm" => "Elm",
        "cr" => "Crystal",
        "v" | "sv" => "Verilog",
        "vhd" | "vhdl" => "VHDL",
        "cu" => "Cuda",
        _ => return None,
    })
}

/// Vendored, generated or minified paths Linguist leaves out of the stats.
fn excluded(path: &str) -> bool {
    path.split('/').any(|c| {
        matches!(
            c,
            "node_modules"
                | "vendor"
                | "vendors"
                | "third_party"
                | "thirdparty"
                | "3rdparty"
                | "dist"
                | "bower_components"
        )
    }) || path.ends_with(".min.js")
        || path.ends_with(".min.css")
        || path.ends_with("-min.js")
}

/// Languages of `commit` with their share in percent (2 decimals), largest first.
pub fn breakdown(
    repo: &gix::Repository,
    project_id: i64,
    commit: ObjectId,
) -> ApiResult<Breakdown> {
    if let Some(v) = CACHE.lock().expect("cache lock").get(&(project_id, commit)) {
        return Ok(v.clone());
    }
    let err = |e: &dyn std::fmt::Display| ApiError::internal(e.to_string());
    let entries = super::repo::tree(repo, commit, "", true)?.unwrap_or_default();
    let mut bytes: HashMap<&'static str, u64> = HashMap::new();
    for e in entries
        .iter()
        .filter(|e| e.kind == "blob" && e.mode != "120000")
    {
        let Some(lang) = language_of(&e.path).filter(|_| !excluded(&e.path)) else {
            continue;
        };
        let id = ObjectId::from_hex(e.id.as_bytes()).map_err(|e| err(&e))?;
        if let Some(size) = super::repo::blob_size(repo, id)? {
            *bytes.entry(lang).or_default() += size;
        }
    }
    let total: u64 = bytes.values().sum();
    let mut out: Breakdown = bytes
        .into_iter()
        .filter(|(_, b)| *b > 0)
        .map(|(l, b)| (l, (b as f64 * 10_000.0 / total as f64).round() / 100.0))
        .collect();
    out.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(b.0)));
    let mut cache = CACHE.lock().expect("cache lock");
    if cache.len() >= 256 {
        cache.clear();
    }
    cache.insert((project_id, commit), out.clone());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detection() {
        assert_eq!(language_of("src/main.rs"), Some("Rust"));
        assert_eq!(language_of("web/src/App.vue"), Some("Vue"));
        assert_eq!(language_of("Dockerfile"), Some("Dockerfile"));
        assert_eq!(language_of("a/Makefile"), Some("Makefile"));
        assert_eq!(language_of("README.md"), None);
        assert_eq!(language_of("Cargo.toml"), None);
        assert_eq!(language_of("LICENSE"), None);
        assert!(excluded("web/node_modules/x/index.js"));
        assert!(excluded("static/app.min.js"));
        assert!(!excluded("src/lib.rs"));
    }
}
