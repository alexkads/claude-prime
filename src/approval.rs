//! A flow of a project came with the project, not from the user: it only runs once the user approved
//! exactly these files. What was approved is kept as a copy, and the run is compared with it.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use prime_format::{Machine, Work};
use serde_json::{Value, json};

use prime_format::say;

type Files = BTreeMap<PathBuf, Vec<u8>>;

pub fn approve(approved: &Path, machine: &Machine) -> Result<String, String> {
    save(approved, &machine.dir, &machine.dir)?;
    Ok(say!(
        "Approved: {} in {}. If any of its files changes, it needs your approval again.\n{}",
        "Aprovado: {} em {}. Se algum arquivo dele mudar, ele precisa da sua aprovação de novo.\n{}",
        "Aprobado: {} en {}. Si cambia alguno de sus archivos, necesita tu aprobación de nuevo.\n{}";
        machine.name,
        machine.dir.display(),
        describe(machine)
    ))
}

/// Approves for `folder` the files in `from`: the folder itself, or the copy the user was shown.
pub fn save(approved: &Path, folder: &Path, from: &Path) -> Result<(), String> {
    let save = || -> io::Result<()> {
        // Before anything is removed: the copy may be gone, after a day.
        fs::read_dir(from)?;
        let target = place(approved, folder)?;
        if target.exists() {
            fs::remove_dir_all(&target)?;
        }
        copy_dir(from, &target)
    };
    save().map_err(|e| {
        say!(
            "could not save the approval: {e}",
            "não deu para guardar a aprovação: {e}",
            "no se pudo guardar la aprobación: {e}"
        )
    })
}

/// None when the user approved exactly the files in `copy`, which is what will run: a change made
/// after this check does not matter. Otherwise, what the mod shows for the user to decide.
pub fn refusal(approved: &Path, machine: &Machine, copy: &Path) -> Result<Option<Value>, String> {
    let compare = || -> io::Result<(PathBuf, bool)> {
        let saved = place(approved, &machine.dir)?;
        let same = saved.is_dir() && files(&saved)? == files(copy)?;
        Ok((saved, same))
    };
    let (saved, same) = compare().map_err(|e| {
        say!(
            "could not check the approval: {e}",
            "não deu para conferir a aprovação: {e}",
            "no se pudo comprobar la aprobación: {e}"
        )
    })?;
    if same {
        return Ok(None);
    }
    // The mod recognises this text, in any language, by the folder in a line and the command at the end.
    let text = say!(
        "The flow {name} comes from this project, and you have not approved its current files. Nothing ran.\nFolder: {}\n{}\nRead the folder. If you trust it: /flow approve {name}",
        "O fluxo {name} vem deste projeto, e você não aprovou os arquivos atuais dele. Nada rodou.\nPasta: {}\n{}\nLeia a pasta. Se confiar nela: /flow approve {name}",
        "El flujo {name} viene de este proyecto, y no has aprobado sus archivos actuales. No se ejecutó nada.\nCarpeta: {}\n{}\nLee la carpeta. Si confías en ella: /flow approve {name}";
        machine.dir.display(),
        describe(machine),
        name = machine.name,
    );
    Ok(Some(json!({
        "text": text,
        "flow": machine.name,
        "folder": machine.dir,
        "shown": copy,
        "saved": saved.is_dir().then_some(saved),
        "steps": crate::text::steps(machine),
    })))
}

fn describe(machine: &Machine) -> String {
    let mut text = crate::text::summary(machine);
    let commands: Vec<String> = machine
        .states
        .iter()
        .filter_map(|state| match &state.work {
            Work::Command(call) => Some(format!("\n- {}: {}", state.id, call.line)),
            Work::Agent(_) => None,
        })
        .collect();
    if !commands.is_empty() {
        text.push_str(&say!(
            "\nCommands that run on your computer without asking for permission, in the folder of the project:{}",
            "\nComandos que rodam no seu computador sem pedir permissão, na pasta do projeto:{}",
            "\nComandos que se ejecutan en tu ordenador sin pedir permiso, en la carpeta del proyecto:{}";
            commands.concat()
        ));
    }
    text
}

/// One place per folder: the same flow in another project is another approval.
fn place(approved: &Path, dir: &Path) -> io::Result<PathBuf> {
    let full = dir.canonicalize()?;
    Ok(approved.join(full.strip_prefix("/").unwrap_or(&full)))
}

fn files(dir: &Path) -> io::Result<Files> {
    let mut found = Files::new();
    collect(dir, Path::new(""), &mut found)?;
    Ok(found)
}

fn collect(dir: &Path, inside: &Path, found: &mut Files) -> io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = inside.join(entry.file_name());
        if entry.path().is_dir() {
            if entry.file_name() != "__pycache__" {
                collect(&entry.path(), &name, found)?;
            }
        } else {
            found.insert(name, fs::read(entry.path())?);
        }
    }
    Ok(())
}

pub fn copy_dir(from: &Path, to: &Path) -> io::Result<()> {
    fs::create_dir_all(to)?;
    for entry in fs::read_dir(from)? {
        let entry = entry?;
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            if entry.file_name() != "__pycache__" {
                copy_dir(&entry.path(), &target)?;
            }
        } else {
            fs::copy(entry.path(), target)?;
        }
    }
    Ok(())
}
