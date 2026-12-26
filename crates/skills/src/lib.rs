//! SKILL.md parsing and progressive disclosure.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Skill parsing error.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum SkillError {
    /// Missing or malformed frontmatter.
    #[error("invalid skill frontmatter: {0}")]
    Frontmatter(String),
    /// Required metadata is missing.
    #[error("missing skill metadata: {0}")]
    Missing(String),
    /// A skill with the same name is already registered.
    #[error("duplicate skill: {0}")]
    Duplicate(String),
    /// The skill directory could not be read.
    #[error("skill io error: {0}")]
    Io(String),
}

/// Metadata exposed in the system prompt catalog.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct SkillMetadata {
    /// Stable skill name.
    pub name: String,
    /// Short description used for progressive disclosure.
    pub description: String,
    /// Optional version.
    #[serde(default)]
    pub version: String,
    /// Source directory.
    #[serde(default)]
    pub path: String,
    /// Available scripts under `scripts/`.
    #[serde(default)]
    pub scripts: Vec<String>,
    /// Available assets under `assets/`.
    #[serde(default)]
    pub assets: Vec<String>,
    /// Optional NSH extension package path.
    #[serde(default)]
    pub ui_package: Option<String>,
}

/// A loaded skill including its full instruction body.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Skill {
    /// Catalog metadata.
    pub metadata: SkillMetadata,
    /// Markdown body after the frontmatter.
    pub body: String,
}

/// Registry of available skills.
#[derive(Clone, Debug, Default)]
pub struct SkillRegistry {
    skills: HashMap<String, Skill>,
}

impl SkillRegistry {
    /// Creates an empty registry.
    pub fn new() -> Self {
        Self::default()
    }

    /// Parses and registers one `SKILL.md`.
    pub fn register_markdown(&mut self, markdown: &str) -> Result<&SkillMetadata, SkillError> {
        let skill = parse_skill_md(markdown)?;
        self.register_skill(skill)
    }

    /// Registers an already parsed skill.
    pub fn register_skill(&mut self, skill: Skill) -> Result<&SkillMetadata, SkillError> {
        let name = skill.metadata.name.clone();
        if self.skills.contains_key(&name) {
            return Err(SkillError::Duplicate(name));
        }
        self.skills.insert(name.clone(), skill);
        Ok(&self.skills[&name].metadata)
    }

    /// Imports every `SKILL.md` below `root`.
    pub fn import_repository(&mut self, root: impl AsRef<Path>) -> Result<usize, SkillError> {
        let skills = parse_repository(root)?;
        let imported = skills.len();
        for skill in skills {
            self.register_skill(skill)?;
        }
        Ok(imported)
    }

    /// Returns only `name` and `description` for the system prompt catalog.
    pub fn catalog(&self) -> Vec<SkillMetadata> {
        let mut catalog: Vec<_> = self
            .skills
            .values()
            .map(|skill| SkillMetadata {
                name: skill.metadata.name.clone(),
                description: skill.metadata.description.clone(),
                version: skill.metadata.version.clone(),
                path: String::new(),
                scripts: Vec::new(),
                assets: Vec::new(),
                ui_package: None,
            })
            .collect();
        catalog.sort_by(|a, b| a.name.cmp(&b.name));
        catalog
    }

    /// Loads the full skill body and resources.
    pub fn load(&self, name: &str) -> Option<&Skill> {
        self.skills.get(name)
    }

    /// Number of registered skills.
    pub fn len(&self) -> usize {
        self.skills.len()
    }

    /// Whether no skills are registered.
    pub fn is_empty(&self) -> bool {
        self.skills.is_empty()
    }
}

/// Parses every `SKILL.md` below `root` without retaining absolute host paths.
///
/// This is the import primitive used by the gateway: it can persist the
/// metadata while the temporary clone directory is discarded.
pub fn parse_repository(root: impl AsRef<Path>) -> Result<Vec<Skill>, SkillError> {
    let root = root.as_ref();
    let mut files = Vec::new();
    collect_skill_files(root, &mut files).map_err(|err| SkillError::Io(err.to_string()))?;
    files.sort();
    let mut skills = Vec::with_capacity(files.len());
    for file in files {
        let markdown =
            std::fs::read_to_string(&file).map_err(|err| SkillError::Io(err.to_string()))?;
        let mut skill = parse_skill_md(&markdown)?;
        let directory = file.parent().unwrap_or(root);
        skill.metadata.path = directory
            .strip_prefix(root)
            .unwrap_or(directory)
            .to_string_lossy()
            .into_owned();
        skill.metadata.scripts = list_files(directory.join("scripts"));
        skill.metadata.assets = list_files(directory.join("assets"));
        if directory.join("ui.nshpkg").is_file() {
            skill.metadata.ui_package = Some(
                directory
                    .strip_prefix(root)
                    .unwrap_or(directory)
                    .join("ui.nshpkg")
                    .to_string_lossy()
                    .into_owned(),
            );
        }
        skills.push(skill);
    }
    Ok(skills)
}

/// Parses `SKILL.md` frontmatter and body.
pub fn parse_skill_md(markdown: &str) -> Result<Skill, SkillError> {
    let normalized = markdown.replace("\r\n", "\n");
    let rest = normalized
        .strip_prefix("---\n")
        .ok_or_else(|| SkillError::Frontmatter("missing opening ---".to_owned()))?;
    let (frontmatter, body) = rest
        .split_once("\n---\n")
        .ok_or_else(|| SkillError::Frontmatter("missing closing ---".to_owned()))?;

    let mut name = None;
    let mut description = None;
    let mut version = String::new();
    for line in frontmatter.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim().trim_matches('"').trim_matches('\'').to_owned();
        match key.trim() {
            "name" => name = Some(value),
            "description" => description = Some(value),
            "version" => version = value,
            _ => {}
        }
    }
    let name = name
        .filter(|value| !value.is_empty())
        .ok_or_else(|| SkillError::Missing("name".to_owned()))?;
    let description = description
        .filter(|value| !value.is_empty())
        .ok_or_else(|| SkillError::Missing("description".to_owned()))?;
    let body = body.trim().to_owned();
    if body.is_empty() {
        return Err(SkillError::Missing("body".to_owned()));
    }
    Ok(Skill {
        metadata: SkillMetadata {
            name,
            description,
            version,
            path: String::new(),
            scripts: Vec::new(),
            assets: Vec::new(),
            ui_package: None,
        },
        body,
    })
}

fn collect_skill_files(path: &Path, output: &mut Vec<PathBuf>) -> std::io::Result<()> {
    if path.is_file() {
        if path.file_name().and_then(|name| name.to_str()) == Some("SKILL.md") {
            output.push(path.to_owned());
        }
        return Ok(());
    }
    for entry in std::fs::read_dir(path)? {
        let entry = entry?;
        let child = entry.path();
        if child.is_dir() || child.file_name().and_then(|name| name.to_str()) == Some("SKILL.md") {
            collect_skill_files(&child, output)?;
        }
    }
    Ok(())
}

fn list_files(path: PathBuf) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(path) else {
        return Vec::new();
    };
    let mut files: Vec<String> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    files.sort();
    files
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frontmatter_and_body_are_parsed() {
        let skill = parse_skill_md(
            "---\nname: pdf-tools\ndescription: Work with PDF files\nversion: 1.0.0\n---\n\nUse the script.\n",
        )
        .unwrap();
        assert_eq!(skill.metadata.name, "pdf-tools");
        assert_eq!(skill.metadata.description, "Work with PDF files");
        assert_eq!(skill.metadata.version, "1.0.0");
        assert_eq!(skill.body, "Use the script.");
    }

    #[test]
    fn catalog_uses_progressive_disclosure() {
        let mut registry = SkillRegistry::new();
        registry
            .register_markdown("---\nname: demo\ndescription: Demo skill\n---\nSecret full body")
            .unwrap();
        let catalog = registry.catalog();
        assert_eq!(catalog.len(), 1);
        assert_eq!(catalog[0].description, "Demo skill");
        assert!(catalog[0].path.is_empty());
        assert_eq!(registry.load("demo").unwrap().body, "Secret full body");
    }

    #[test]
    fn repository_import_discovers_scripts_assets_and_ui_package() {
        let dir = tempfile::tempdir().unwrap();
        let skill_dir = dir.path().join("demo");
        std::fs::create_dir_all(skill_dir.join("scripts")).unwrap();
        std::fs::create_dir_all(skill_dir.join("assets")).unwrap();
        std::fs::write(
            skill_dir.join("SKILL.md"),
            "---\nname: repo-demo\ndescription: Repo demo\n---\nBody",
        )
        .unwrap();
        std::fs::write(skill_dir.join("scripts/run.sh"), "echo ok").unwrap();
        std::fs::write(skill_dir.join("assets/data.txt"), "data").unwrap();
        std::fs::write(skill_dir.join("ui.nshpkg"), "placeholder").unwrap();

        let mut registry = SkillRegistry::new();
        assert_eq!(registry.import_repository(dir.path()).unwrap(), 1);
        let skill = registry.load("repo-demo").unwrap();
        assert_eq!(skill.metadata.scripts, vec!["run.sh"]);
        assert_eq!(skill.metadata.assets, vec!["data.txt"]);
        assert!(skill.metadata.ui_package.is_some());
    }
}
