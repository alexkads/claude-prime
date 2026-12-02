//! The flows found in a list of folders, searched in order.

use std::collections::BTreeMap;
use std::path::PathBuf;

use crate::load::{MACHINE_FILE, load_machine_dir};
use crate::say;
use crate::suggest::{did_you_mean, listed};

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
    claims: BTreeMap<String, Result<LibraryMachine, Vec<String>>>,
    /// Every broken folder, with its first problem, in the order they were read.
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
            Some(Err(problems)) => {
                let list = problems.join("\n- ");
                Err(say!(
                    "The flow {name:?} has problems and does not run until they are fixed:\n- {list}",
                    "O fluxo {name:?} tem problemas e não roda até serem corrigidos:\n- {list}",
                    "El flujo {name:?} tiene problemas y no se ejecuta hasta corregirlos:\n- {list}"
                ))
            }
            None => {
                let names = || self.machines().map(|machine| machine.name.as_str());
                let (hint, known) = (did_you_mean(name, names()), listed(names()));
                Err(say!(
                    "There is no flow {name:?}{hint}. Flows: {known}.",
                    "Não há um fluxo {name:?}{hint}. Fluxos: {known}.",
                    "No hay un flujo {name:?}{hint}. Flujos: {known}."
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
                Ok(machine) => {
                    let other = machine.name;
                    let message = say!(
                        "{other:?} is not the name of the folder; make them the same",
                        "{other:?} não é o nome da pasta; deixe os dois iguais",
                        "{other:?} no es el nombre de la carpeta; deja los dos iguales"
                    );
                    Err(vec![format!("{MACHINE_FILE}: name: {message}")])
                }
                Err(problems) => Err(problems.iter().map(ToString::to_string).collect()),
            };
            if let Err(problems) = &claim
                && let Some((first, others)) = problems.split_first()
            {
                let more = match others.len() {
                    0 => String::new(),
                    n => say!(" (and {n} more)", " (e mais {n})", " (y {n} más)"),
                };
                library
                    .warnings
                    .push(format!("{}: {first}{more}", folder.display()));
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
                .starts_with("The flow \"broken\" has problems and does not run until they are fixed:\n- machine.toml: name: missing\n- ")
        );
        assert_eq!(
            library.resolve("swep").unwrap_err(),
            "There is no flow \"swep\" (did you mean \"sweep\"?). Flows: sweep."
        );
        assert_eq!(library.warnings.len(), 2, "{:?}", library.warnings);
    }
}
