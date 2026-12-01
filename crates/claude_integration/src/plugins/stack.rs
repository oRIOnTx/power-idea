//! What a project is built with, from the marker files in its root folder.

use std::path::Path;

/// `(stack, marker)`: an exact file name, or `*.ext` for any file with that extension.
const MARKERS: &[(&str, &str)] = &[
    ("rust", "Cargo.toml"),
    ("ruby", "Gemfile"),
    ("ruby", "*.gemspec"),
    ("ruby", "Rakefile"),
    ("js", "package.json"),
    ("js", "tsconfig.json"),
    ("js", "deno.json"),
    ("python", "pyproject.toml"),
    ("python", "requirements.txt"),
    ("python", "setup.py"),
    ("python", "Pipfile"),
    ("go", "go.mod"),
    ("php", "composer.json"),
    ("java", "pom.xml"),
    ("java", "build.gradle"),
    ("kotlin", "build.gradle.kts"),
    ("kotlin", "settings.gradle.kts"),
    ("csharp", "*.csproj"),
    ("csharp", "*.sln"),
    ("swift", "Package.swift"),
    ("swift", "*.xcodeproj"),
    ("c", "CMakeLists.txt"),
    ("c", "meson.build"),
    ("c", "compile_commands.json"),
    ("lua", "*.rockspec"),
    ("lua", ".luarc.json"),
];

/// Stacks found among `names` (file names in the project root), in `MARKERS` order, unique.
pub fn detect<'a>(names: impl IntoIterator<Item = &'a str>) -> Vec<&'static str> {
    let names: Vec<&str> = names.into_iter().collect();
    let mut stacks: Vec<&'static str> = Vec::new();
    for (stack, marker) in MARKERS {
        let hit = match marker.strip_prefix('*') {
            Some(ext) => names.iter().any(|n| n.ends_with(ext)),
            None => names.contains(marker),
        };
        if hit && !stacks.contains(stack) {
            stacks.push(stack);
        }
    }
    stacks
}

/// Reads the root folder only; an unreadable folder has no stack.
pub fn detect_dir(root: &Path) -> Vec<&'static str> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let names: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    detect(names.iter().map(String::as_str))
}

pub fn label(stack: &str) -> &str {
    match stack {
        "rust" => "Rust",
        "ruby" => "Ruby",
        "js" => "JavaScript / TypeScript",
        "python" => "Python",
        "go" => "Go",
        "php" => "PHP",
        "java" => "Java",
        "kotlin" => "Kotlin",
        "csharp" => "C#",
        "swift" => "Swift",
        "c" => "C / C++",
        "lua" => "Lua",
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_stacks_from_markers() {
        assert_eq!(detect(["Cargo.toml", "README.md"]), ["rust"]);
        assert_eq!(detect(["Gemfile", "package.json", "app.gemspec"]), ["ruby", "js"]);
        assert_eq!(detect(["App.csproj", "build.gradle.kts"]), ["kotlin", "csharp"]);
        assert!(detect(["README.md", "Makefile"]).is_empty());
    }

    #[test]
    fn reads_a_folder() {
        let dir = std::env::temp_dir().join(format!("pi-stack-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("go.mod"), "module x").unwrap();
        assert_eq!(detect_dir(&dir), ["go"]);
        assert!(detect_dir(&dir.join("missing")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
