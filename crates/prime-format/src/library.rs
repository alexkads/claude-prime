//! The flows found in a list of folders, searched in order.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::load::{MACHINE_FILE, load_machine_dir};

/// A folder with one folder per flow, and what to call it (`project`, `user`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Level {
    pub source: String,
    pub dir: PathBuf,
}

/// A flow that can run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LibraryMachine {
    pub name: String,
    pub description: String,
    /// The level it was found in.
    pub source: String,
    pub path: PathBuf,
}

/// A name belongs to the first folder with it, in the order of the levels. A broken folder keeps its
/// name: running it shows its errors instead of falling through to another flow.
#[derive(Debug, Default)]
pub struct Library {
    claims: BTreeMap<String, Result<LibraryMachine, String>>,
    /// Every broken folder, `<path>: <errors>`, in the order they were read.
    pub warnings: Vec<String>,
}

impl Library {
    /// The flows that can run, by name.
    pub fn machines(&self) -> impl Iterator<Item = &LibraryMachine> {
        self.claims.values().filter_map(|claim| claim.as_ref().ok())
    }

    /// The flow that owns `name`.
    ///
    /// # Errors
    /// The errors of a broken flow, or that no flow has the name.
    pub fn resolve(&self, name: &str) -> Result<&LibraryMachine, String> {
        match self.claims.get(name) {
            Some(Ok(machine)) => Ok(machine),
            Some(Err(error)) => Err(format!(
                "the library machine {name:?} exists but is broken ({error})"
            )),
            None => {
                let names: Vec<&str> = self
                    .machines()
                    .map(|machine| machine.name.as_str())
                    .collect();
                Err(format!(
                    "no library machine named {name:?} (machines: {})",
                    if names.is_empty() {
                        "none".to_string()
                    } else {
                        names.join(", ")
                    }
                ))
            }
        }
    }
}

/// Reads every level once.
#[must_use]
pub fn scan_library(levels: &[Level]) -> Library {
    let mut library = Library::default();
    for level in levels {
        let Ok(entries) = std::fs::read_dir(&level.dir) else {
            continue;
        };
        let mut folders: Vec<PathBuf> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.join(MACHINE_FILE).is_file())
            .collect();
        folders.sort();
        for folder in folders {
            let name = folder
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let claim = match load_machine_dir(&folder) {
                Ok(machine) if machine.name == name => Ok(LibraryMachine {
                    name: machine.name,
                    description: machine.description,
                    source: level.source.clone(),
                    path: folder.clone(),
                }),
                Ok(machine) => Err(format!(
                    "declares the name {:?}; rename the directory or the machine so they match",
                    machine.name
                )),
                Err(problems) => Err(problems
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("; ")),
            };
            if let Err(error) = &claim {
                library
                    .warnings
                    .push(format!("{}: {error}", folder.display()));
            }
            library.claims.entry(name).or_insert(claim);
        }
    }
    library
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn write(root: &Path, folder: &str, name: &str) {
        let dir = root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join(MACHINE_FILE),
            format!("format = 1\nname = \"{name}\"\nversion = 2\ndescription = \"Goes.\"\n\n[states.go]\nentry = true\nagent = {{ prompt = \"go.md\" }}\n"),
        )
        .unwrap();
        std::fs::write(dir.join("go.md"), "Go.\n").unwrap();
    }

    #[test]
    fn a_name_belongs_to_the_first_folder_that_claims_it() {
        let project = tempfile::tempdir().unwrap();
        let user = tempfile::tempdir().unwrap();
        write(project.path(), "sweep", "sweep");
        write(user.path(), "sweep", "sweep");
        write(user.path(), "folder", "another-name");
        // A broken folder keeps its name: running it shows its errors.
        std::fs::create_dir_all(project.path().join("broken")).unwrap();
        std::fs::write(project.path().join("broken/machine.toml"), "format = 1\n").unwrap();
        write(user.path(), "broken", "broken");
        // A folder without machine.toml is not a flow.
        std::fs::create_dir_all(user.path().join("notes")).unwrap();

        let library = scan_library(&[("project", &project), ("user", &user)].map(
            |(source, dir)| Level {
                source: source.to_string(),
                dir: dir.path().to_path_buf(),
            },
        ));
        let listed: Vec<(&str, &str)> = library
            .machines()
            .map(|machine| (machine.name.as_str(), machine.source.as_str()))
            .collect();
        assert_eq!(listed, [("sweep", "project")]);
        assert_eq!(
            library.resolve("sweep").unwrap().path,
            project.path().join("sweep")
        );
        assert!(
            library
                .resolve("broken")
                .unwrap_err()
                .starts_with("the library machine \"broken\" exists but is broken")
        );
        assert_eq!(
            library.resolve("absent").unwrap_err(),
            "no library machine named \"absent\" (machines: sweep)"
        );
        assert_eq!(library.warnings.len(), 2, "{:?}", library.warnings);
    }
}
