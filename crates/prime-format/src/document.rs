//! A TOML file as it is read: every value keeps its place, so that an error can name its line.

use std::collections::BTreeSet;

use serde_json::Value;
use toml::Spanned;
use toml::de::{DeTable, DeValue};

use crate::machine::Diagnostic;
use crate::say;
use crate::suggest::did_you_mean;

pub(crate) struct Document<'a> {
    file: &'a str,
    text: &'a str,
    root: DeTable<'a>,
}

impl<'a> Document<'a> {
    pub(crate) fn parse(file: &'a str, text: &'a str) -> Result<Self, Diagnostic> {
        match DeTable::parse(text) {
            Ok(root) => Ok(Self {
                file,
                text,
                root: root.into_inner(),
            }),
            Err(error) => {
                let reason = error.message().trim();
                let message = say!(
                    "not valid TOML: {reason}",
                    "não é um TOML válido: {reason}",
                    "no es un TOML válido: {reason}"
                );
                let mut problem = Diagnostic::new(file, "", message);
                problem.line = error.span().map(|span| line_at(text, span.start));
                Err(problem)
            }
        }
    }

    pub(crate) fn root(&self) -> Table<'_> {
        Table {
            file: self.file,
            at: String::new(),
            entries: &self.root,
        }
    }

    /// Gives a line to each problem of this file: the one of its path, or of what exists of it.
    pub(crate) fn locate(&self, problems: &mut [Diagnostic]) {
        for problem in problems {
            if problem.line.is_none() && problem.file == self.file {
                problem.line = self.line_of(&problem.at);
            }
        }
    }

    /// The line of a path, or of what exists of it.
    pub(crate) fn line_of(&self, path: &str) -> Option<usize> {
        let mut found = None;
        let mut rest = path;
        let mut table = Some(&self.root);
        while let Some(entries) = table {
            // A key can have dots of its own: the longest that fits is the one.
            let Some((key, value)) = entries
                .iter()
                .filter(|(key, _)| {
                    rest.strip_prefix(key.get_ref().as_ref())
                        .is_some_and(|after| after.is_empty() || after.starts_with(['.', '[']))
                })
                .max_by_key(|(key, _)| key.get_ref().len())
            else {
                break;
            };
            found = Some(key.span().start);
            rest = &rest[key.get_ref().len()..];
            let mut value = value;
            while let Some((index, after)) =
                rest.strip_prefix('[').and_then(|rest| rest.split_once(']'))
                && let Some(item) = index
                    .parse::<usize>()
                    .ok()
                    .and_then(|index| value.get_ref().get(index))
            {
                found = Some(item.span().start);
                value = item;
                rest = after;
            }
            rest = rest.strip_prefix('.').unwrap_or_default();
            table = value.get_ref().as_table();
        }
        found.map(|offset| line_at(self.text, offset))
    }
}

pub(crate) fn line_at(text: &str, offset: usize) -> usize {
    text.as_bytes()
        .iter()
        .take(offset)
        .filter(|byte| **byte == b'\n')
        .count()
        + 1
}

/// One table of the file. Each reader reports a value of another type and answers as if it were absent.
pub(crate) struct Table<'a> {
    file: &'a str,
    /// Its path, as `states.judge.agent`; empty for the file itself.
    pub(crate) at: String,
    entries: &'a DeTable<'a>,
}

impl<'a> Table<'a> {
    pub(crate) fn path(&self, key: &str) -> String {
        if self.at.is_empty() {
            key.to_string()
        } else {
            format!("{}.{key}", self.at)
        }
    }

    pub(crate) fn report(&self, key: &str, message: String, problems: &mut Vec<Diagnostic>) {
        let at = if key.is_empty() {
            self.at.clone()
        } else {
            self.path(key)
        };
        problems.push(Diagnostic::new(self.file, at, message));
    }

    pub(crate) fn get(&self, key: &str) -> Option<&'a DeValue<'a>> {
        self.entries.get(key).map(Spanned::get_ref)
    }

    /// The keys and values, in the order of the file.
    pub(crate) fn entries(&self) -> impl Iterator<Item = (&'a str, &'a DeValue<'a>)> {
        self.entries
            .iter()
            .map(|(key, value)| (key.get_ref().as_ref(), value.get_ref()))
    }

    /// Reports every key that is not one of `known`.
    pub(crate) fn only(&self, known: &[&str], problems: &mut Vec<Diagnostic>) {
        for (key, _) in self.entries() {
            if known.contains(&key) {
                continue;
            }
            // A key that is already there is not the one the author meant.
            let free = known
                .iter()
                .copied()
                .filter(|name| self.get(name).is_none());
            let hint = did_you_mean(key, free);
            let known = known.join(", ");
            self.report(
                key,
                if hint.is_empty() {
                    say!(
                        "unknown field; the fields here are {known}",
                        "campo desconhecido; os campos daqui são {known}",
                        "campo desconocido; los campos de aquí son {known}"
                    )
                } else {
                    say!(
                        "unknown field{hint}",
                        "campo desconhecido{hint}",
                        "campo desconocido{hint}"
                    )
                },
                problems,
            );
        }
    }

    pub(crate) fn text(&self, key: &str, problems: &mut Vec<Diagnostic>) -> Option<String> {
        self.read(key, &text_kind(), problems, |value| {
            value.as_str().map(str::to_string)
        })
    }

    pub(crate) fn required_text(
        &self,
        key: &str,
        problems: &mut Vec<Diagnostic>,
    ) -> Option<String> {
        self.required(key, problems);
        self.text(key, problems)
    }

    /// Reports a key that is not there.
    pub(crate) fn required(&self, key: &str, problems: &mut Vec<Diagnostic>) {
        if self.get(key).is_none() {
            let message = say!("missing", "faltou", "falta");
            self.report(key, message, problems);
        }
    }

    pub(crate) fn integer(&self, key: &str, problems: &mut Vec<Diagnostic>) -> Option<i64> {
        let kind = say!("a whole number", "um número inteiro", "un número entero");
        self.read(key, &kind, problems, as_integer)
    }

    pub(crate) fn flag(&self, key: &str, problems: &mut Vec<Diagnostic>) -> bool {
        let kind = say!("true or false", "true ou false", "true o false");
        self.read(key, &kind, problems, DeValue::as_bool)
            .unwrap_or_default()
    }

    /// One text or a list of them.
    pub(crate) fn texts(&self, key: &str, problems: &mut Vec<Diagnostic>) -> Vec<String> {
        let kind = say!(
            "a text or a list of texts",
            "um texto ou uma lista de textos",
            "un texto o una lista de textos"
        );
        self.read(key, &kind, problems, |value| match value {
            DeValue::String(text) => Some(vec![text.to_string()]),
            DeValue::Array(items) => items
                .iter()
                .map(|item| item.get_ref().as_str().map(str::to_string))
                .collect(),
            _ => None,
        })
        .unwrap_or_default()
    }

    pub(crate) fn table(&self, key: &str, problems: &mut Vec<Diagnostic>) -> Option<Table<'a>> {
        let entries = self.read(key, &table_kind(), problems, DeValue::as_table)?;
        Some(self.inside(self.path(key), entries))
    }

    /// The tables of a `[[key]]`.
    pub(crate) fn tables(&self, key: &str, problems: &mut Vec<Diagnostic>) -> Vec<Table<'a>> {
        let kind = format!("[[{key}]]");
        self.read(key, &kind, problems, |value| {
            value
                .as_array()?
                .iter()
                .enumerate()
                .map(|(i, item)| {
                    let entries = item.get_ref().as_table()?;
                    Some(self.inside(format!("{}[{i}]", self.path(key)), entries))
                })
                .collect()
        })
        .unwrap_or_default()
    }

    /// Each entry of the table `key` that is a text.
    pub(crate) fn pairs(
        &self,
        key: &str,
        problems: &mut Vec<Diagnostic>,
    ) -> Option<Vec<(String, String)>> {
        let table = self.table(key, problems)?;
        Some(
            table
                .entries()
                .filter_map(|(name, _)| Some((name.to_string(), table.text(name, problems)?)))
                .collect(),
        )
    }

    fn inside(&self, at: String, entries: &'a DeTable<'a>) -> Table<'a> {
        Table {
            file: self.file,
            at,
            entries,
        }
    }

    fn read<T>(
        &self,
        key: &str,
        kind: &str,
        problems: &mut Vec<Diagnostic>,
        read: impl FnOnce(&'a DeValue<'a>) -> Option<T>,
    ) -> Option<T> {
        let value = self.get(key)?;
        let found = read(value);
        if found.is_none() {
            let got = value_kind(value);
            self.report(
                key,
                say!(
                    "expected {kind}, got {got}",
                    "esperava {kind}, veio {got}",
                    "esperaba {kind}, llegó {got}"
                ),
                problems,
            );
        }
        found
    }
}

pub(crate) fn text_kind() -> String {
    say!(
        "a text in quotes",
        "um texto entre aspas",
        "un texto entre comillas"
    )
}

pub(crate) fn table_kind() -> String {
    say!(
        "a table of fields",
        "uma tabela de campos",
        "una tabla de campos"
    )
}

pub(crate) fn value_kind(value: &DeValue) -> String {
    match value {
        DeValue::String(text) => format!("{text:?}"),
        DeValue::Integer(number) => number.to_string(),
        DeValue::Float(number) => number.to_string(),
        DeValue::Boolean(flag) => flag.to_string(),
        DeValue::Datetime(when) => when.to_string(),
        DeValue::Array(_) => say!("a list", "uma lista", "una lista"),
        DeValue::Table(_) => say!("a table", "uma tabela", "una tabla"),
    }
}

fn as_integer(value: &DeValue) -> Option<i64> {
    let number = value.as_integer()?;
    i64::from_str_radix(number.as_str(), number.radix()).ok()
}

pub(crate) fn to_json(value: &DeValue) -> Value {
    match value {
        DeValue::String(text) => Value::from(text.as_ref()),
        DeValue::Integer(number) => {
            as_integer(value).map_or_else(|| Value::from(number.to_string()), Value::from)
        }
        DeValue::Float(number) => number
            .as_str()
            .parse::<f64>()
            .map_or(Value::Null, Value::from),
        DeValue::Boolean(flag) => Value::Bool(*flag),
        DeValue::Datetime(when) => Value::from(when.to_string()),
        DeValue::Array(items) => items.iter().map(|item| to_json(item.get_ref())).collect(),
        DeValue::Table(entries) => Value::Object(
            entries
                .iter()
                .map(|(key, value)| (key.get_ref().to_string(), to_json(value.get_ref())))
                .collect(),
        ),
    }
}

/// Reports every name that comes a second time in a list.
pub(crate) fn repeated(names: &[String]) -> Vec<&str> {
    let mut seen = BTreeSet::new();
    names
        .iter()
        .map(String::as_str)
        .filter(|name| !seen.insert(*name))
        .collect()
}
