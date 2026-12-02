//! The type grammar shared by params, ports, and record fields.
//!
//! A type is written as a string in `machine.toml`: `text`, `int`, `float`,
//! `bool`, `file`, `json`, `enum(a, b)`, `list[T]`, or the name of a record
//! declared under `[types.<name>]`. A trailing `?` marks a slot (an output
//! or a record field) that may be absent. There is no null: an absent slot
//! is left out.

use std::collections::BTreeMap;
use std::fmt::{self, Write as _};

use serde_json::Value;

use crate::say;
use crate::suggest::did_you_mean;

/// One type in the grammar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Text,
    Int,
    Float,
    Bool,
    /// A path to a file the step produced.
    File,
    /// Any JSON value, unchecked.
    Json,
    /// One of a closed set of lowercase words.
    Enum(Vec<String>),
    List(Box<Type>),
    /// A record declared under `[types.<name>]`.
    Record(String),
}

impl fmt::Display for Type {
    /// The machine.toml spelling: `text`, `enum(a, b)`, `list[finding]`.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Text => f.write_str("text"),
            Self::Int => f.write_str("int"),
            Self::Float => f.write_str("float"),
            Self::Bool => f.write_str("bool"),
            Self::File => f.write_str("file"),
            Self::Json => f.write_str("json"),
            Self::Enum(values) => write!(f, "enum({})", values.join(", ")),
            Self::List(item) => write!(f, "list[{item}]"),
            Self::Record(name) => f.write_str(name),
        }
    }
}

impl fmt::Display for Slot {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mark = if self.optional { "?" } else { "" };
        write!(f, "{}{mark}", self.ty)
    }
}

/// A type in a position that may be optional (an output or a record field).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Slot {
    pub ty: Type,
    pub optional: bool,
    /// What the value is, for the subagent that delivers it.
    pub description: Option<String>,
}

/// A value of the wrong type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mismatch {
    /// Where it is, as `verdict.findings[0].severity`.
    pub path: String,
    pub reason: String,
}

impl fmt::Display for Mismatch {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.path, self.reason)
    }
}

/// The declared records: name to its fields in declaration order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Records(pub BTreeMap<String, Vec<(String, Slot)>>);

impl Records {
    #[must_use]
    pub fn fields(&self, name: &str) -> Option<&[(String, Slot)]> {
        self.0.get(name).map(Vec::as_slice)
    }
}

/// The deepest value nesting [`check_value`] walks before refusing.
const MAX_VALUE_DEPTH: usize = 64;

/// Parse a slot: a type with an optional trailing `?`.
///
/// # Errors
/// Returns the reason the text is not a type.
pub fn parse_slot(text: &str) -> Result<Slot, String> {
    let text = text.trim();
    let required = text.strip_suffix('?');
    Ok(Slot {
        ty: parse_type(required.unwrap_or(text))?,
        optional: required.is_some(),
        description: None,
    })
}

/// Parse a type with no `?`.
///
/// # Errors
/// Returns the reason the text is not a type.
pub fn parse_type(text: &str) -> Result<Type, String> {
    let text = text.trim();
    if let Some(body) = text
        .strip_prefix("enum(")
        .and_then(|rest| rest.strip_suffix(')'))
    {
        let mut values: Vec<String> = Vec::new();
        for raw in body.split(',') {
            let value = raw.trim();
            if !is_word(value) {
                return Err(say!(
                    "{text:?}: the values of an enum are lowercase words (a-z, 0-9, _ and -), and {value:?} is not one",
                    "{text:?}: os valores de um enum são palavras minúsculas (a-z, 0-9, _ e -), e {value:?} não é uma",
                    "{text:?}: los valores de un enum son palabras en minúsculas (a-z, 0-9, _ y -), y {value:?} no lo es"
                ));
            }
            if values.iter().any(|seen| seen == value) {
                return Err(say!(
                    "{text:?}: {value:?} appears twice",
                    "{text:?}: {value:?} aparece duas vezes",
                    "{text:?}: {value:?} aparece dos veces"
                ));
            }
            values.push(value.to_string());
        }
        return Ok(Type::Enum(values));
    }
    if let Some(inner) = text
        .strip_prefix("list[")
        .and_then(|rest| rest.strip_suffix(']'))
    {
        if inner.trim_end().ends_with('?') {
            return Err(say!(
                "{text:?}: the items of a list cannot be optional; what is absent is left out",
                "{text:?}: os itens de uma lista não podem ser opcionais; o que falta fica de fora",
                "{text:?}: los elementos de una lista no pueden ser opcionales; lo que falta queda fuera"
            ));
        }
        return Ok(Type::List(Box::new(parse_type(inner)?)));
    }
    match text {
        "text" => Ok(Type::Text),
        "int" => Ok(Type::Int),
        "float" => Ok(Type::Float),
        "bool" => Ok(Type::Bool),
        "file" => Ok(Type::File),
        "json" => Ok(Type::Json),
        name if is_word(name) => Ok(Type::Record(name.to_string())),
        other => {
            let hint = type_hint(other, &Records::default());
            Err(say!(
                "{other:?} is not a type{hint}; use text, int, float, bool, file, json, enum(a, b), list[T] or a record of [types]",
                "{other:?} não é um tipo{hint}; use text, int, float, bool, file, json, enum(a, b), list[T] ou um registro de [types]",
                "{other:?} no es un tipo{hint}; usa text, int, float, bool, file, json, enum(a, b), list[T] o un registro de [types]"
            ))
        }
    }
}

const SIMPLE: [&str; 6] = ["text", "int", "float", "bool", "file", "json"];

pub(crate) fn is_builtin(name: &str) -> bool {
    SIMPLE.contains(&name) || matches!(name, "enum" | "list")
}

/// The type the author probably meant, with the names other languages give.
fn type_hint(name: &str, records: &Records) -> String {
    let known = match name.to_lowercase().as_str() {
        "string" | "str" => "text",
        "integer" | "number" => "int",
        "double" => "float",
        "boolean" => "bool",
        "path" => "file",
        "object" | "any" | "dict" => "json",
        _ => {
            let records = records.0.keys().map(String::as_str);
            return did_you_mean(name, SIMPLE.into_iter().chain(records));
        }
    };
    did_you_mean(known, [known])
}

/// Why `ty` cannot be used: it names a record the flow does not have.
pub(crate) fn unknown_record(ty: &Type, records: &Records) -> Option<String> {
    let name = record_names(ty)
        .into_iter()
        .find(|name| !records.0.contains_key(*name))?;
    let hint = type_hint(name, records);
    Some(if hint.is_empty() {
        say!(
            "there is no type {name:?}; a record is declared in [types.{name}]",
            "não existe o tipo {name:?}; um registro é declarado em [types.{name}]",
            "no existe el tipo {name:?}; un registro se declara en [types.{name}]"
        )
    } else {
        say!(
            "there is no type {name:?}{hint}",
            "não existe o tipo {name:?}{hint}",
            "no existe el tipo {name:?}{hint}"
        )
    })
}

/// A lowercase word: an enum value, a record name.
pub(crate) fn is_word(text: &str) -> bool {
    let mut chars = text.chars();
    chars
        .next()
        .is_some_and(|first| first.is_ascii_lowercase() || first.is_ascii_digit())
        && chars.all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_' || c == '-')
}

/// Every record name a type refers to, outermost first.
pub(crate) fn record_names(ty: &Type) -> Vec<&str> {
    match ty {
        Type::Record(name) => vec![name.as_str()],
        Type::List(inner) => record_names(inner),
        Type::Text
        | Type::Int
        | Type::Float
        | Type::Bool
        | Type::File
        | Type::Json
        | Type::Enum(_) => Vec::new(),
    }
}

/// Check one JSON value against a type.
///
/// `path` names the value in the error (`verdict.findings[0].severity`).
///
/// # Errors
/// Returns the first mismatch.
pub fn check_value(
    ty: &Type,
    value: &Value,
    records: &Records,
    path: &str,
) -> Result<(), Mismatch> {
    check_at(ty, value, records, path, 0)
}

fn check_at(
    ty: &Type,
    value: &Value,
    records: &Records,
    path: &str,
    depth: usize,
) -> Result<(), Mismatch> {
    let wrong = |path: &str, reason: String| {
        Err(Mismatch {
            path: path.to_string(),
            reason,
        })
    };
    if depth > MAX_VALUE_DEPTH {
        return wrong(
            path,
            say!(
                "nested deeper than {MAX_VALUE_DEPTH} levels",
                "mais de {MAX_VALUE_DEPTH} níveis, um dentro do outro",
                "más de {MAX_VALUE_DEPTH} niveles, uno dentro de otro"
            ),
        );
    }
    let fits = match ty {
        Type::Json => true,
        Type::Text => value.is_string(),
        Type::File => {
            if value.as_str().is_some_and(|text| text.trim().is_empty()) {
                return wrong(
                    path,
                    say!(
                        "the path of a file cannot be empty",
                        "o caminho de um arquivo não pode ser vazio",
                        "la ruta de un archivo no puede estar vacía"
                    ),
                );
            }
            value.is_string()
        }
        Type::Int => value.is_i64() || value.is_u64(),
        Type::Float => value.is_number(),
        Type::Bool => value.is_boolean(),
        Type::Enum(values) => {
            if let Some(text) = value.as_str()
                && !values.iter().any(|known| known == text)
            {
                let known = values.join(", ");
                return wrong(
                    path,
                    say!(
                        "{text:?} is not one of {known}",
                        "{text:?} não é um destes: {known}",
                        "{text:?} no es uno de estos: {known}"
                    ),
                );
            }
            value.is_string()
        }
        Type::List(item) => {
            for (index, entry) in value.as_array().into_iter().flatten().enumerate() {
                check_at(item, entry, records, &format!("{path}[{index}]"), depth + 1)?;
            }
            value.is_array()
        }
        Type::Record(name) => {
            let fields = records.fields(name).unwrap_or_default();
            if let Some(object) = value.as_object() {
                let names = || fields.iter().map(|(field, _)| field.as_str());
                if let Some(key) = object.keys().find(|key| !names().any(|name| name == *key)) {
                    let known = names().collect::<Vec<_>>().join(", ");
                    return wrong(
                        path,
                        say!(
                            "unknown field {key:?} (a {name} has {known})",
                            "campo {key:?} desconhecido ({name} tem {known})",
                            "campo {key:?} desconocido ({name} tiene {known})"
                        ),
                    );
                }
                for (field, slot) in fields {
                    let path = format!("{path}.{field}");
                    match object.get(field) {
                        None if slot.optional => {}
                        None => {
                            return wrong(
                                &path,
                                say!(
                                    "missing (a {name} requires it)",
                                    "faltou ({name} exige)",
                                    "falta ({name} lo exige)"
                                ),
                            );
                        }
                        Some(Value::Null) if slot.optional => {
                            return wrong(
                                &path,
                                say!(
                                    "null is not a value; leave an optional field out",
                                    "null não é um valor; deixe de fora um campo opcional",
                                    "null no es un valor; deja fuera un campo opcional"
                                ),
                            );
                        }
                        Some(inner) => check_at(&slot.ty, inner, records, &path, depth + 1)?,
                    }
                }
            }
            value.is_object()
        }
    };
    if fits {
        return Ok(());
    }
    let (expected, got) = (describe(ty), json_kind(value));
    wrong(
        path,
        say!(
            "expected {expected}, got {got}",
            "esperava {expected}, veio {got}",
            "esperaba {expected}, llegó {got}"
        ),
    )
}

fn json_kind(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => say!(
            "the number {number}",
            "o número {number}",
            "el número {number}"
        ),
        Value::String(text) if text.chars().count() > 40 => say!("a text", "um texto", "un texto"),
        Value::String(text) => say!("the text {text:?}", "o texto {text:?}", "el texto {text:?}"),
        Value::Array(_) => say!("a list", "uma lista", "una lista"),
        Value::Object(_) => say!("an object", "um objeto", "un objeto"),
    }
}

/// A type as a reader sees it: `one of approve | rework`, `a list of finding objects`.
#[must_use]
pub fn describe(ty: &Type) -> String {
    match ty {
        Type::Text => say!("text", "texto", "texto"),
        Type::Int => say!("a whole number", "número inteiro", "número entero"),
        Type::Float => say!("a number", "número", "número"),
        Type::Bool => say!("true or false", "true ou false", "true o false"),
        Type::File => say!(
            "the path of a file",
            "caminho de um arquivo",
            "ruta de un archivo"
        ),
        Type::Json => say!(
            "any JSON value",
            "qualquer valor JSON",
            "cualquier valor JSON"
        ),
        Type::Enum(values) => {
            let values = values.join(" | ");
            say!(
                "one of {values}",
                "um destes: {values}",
                "uno de estos: {values}"
            )
        }
        Type::List(item) => match item.as_ref() {
            Type::Text => say!("a list of texts", "lista de textos", "lista de textos"),
            Type::Int => say!(
                "a list of whole numbers",
                "lista de números inteiros",
                "lista de números enteros"
            ),
            Type::Float => say!("a list of numbers", "lista de números", "lista de números"),
            Type::File => say!(
                "a list of paths of files",
                "lista de caminhos de arquivos",
                "lista de rutas de archivos"
            ),
            Type::Json => say!(
                "a list of JSON values",
                "lista de valores JSON",
                "lista de valores JSON"
            ),
            Type::Record(name) => say!(
                "a list of {name} objects",
                "lista de objetos {name}",
                "lista de objetos {name}"
            ),
            Type::Bool | Type::Enum(_) | Type::List(_) => {
                let item = describe(item);
                say!(
                    "a list; each item is {item}",
                    "lista; cada item é {item}",
                    "lista; cada elemento es {item}"
                )
            }
        },
        Type::Record(name) => say!("a {name} object", "um objeto {name}", "un objeto {name}"),
    }
}

/// `url: text. The address of the page (optional: leave it out when there is none)`, for a prompt.
#[must_use]
pub fn describe_slot(name: &str, slot: &Slot) -> String {
    let mut text = format!("`{name}`: {}", describe(&slot.ty));
    if let Some(description) = &slot.description {
        let _ = write!(text, ". {description}");
    }
    if slot.optional {
        text.push_str(&say!(
            " (optional: leave it out when there is none)",
            " (opcional: deixe de fora quando não houver)",
            " (opcional: déjalo fuera cuando no haya)"
        ));
    }
    text
}

/// A record's shape, one field per line, for a prompt.
#[must_use]
pub fn describe_record(name: &str, records: &Records) -> String {
    let mut out = say!(
        "A {name} object has these fields:\n",
        "Um objeto {name} tem estes campos:\n",
        "Un objeto {name} tiene estos campos:\n"
    );
    for (field, slot) in records.fields(name).unwrap_or_default() {
        let _ = writeln!(out, "  - {}", describe_slot(field, slot));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn verdict_records() -> Records {
        let finding = vec![
            (
                "severity".to_string(),
                parse_slot("enum(blocker, major, minor, nit)").unwrap(),
            ),
            ("at".to_string(), parse_slot("text").unwrap()),
            ("note".to_string(), parse_slot("text?").unwrap()),
        ];
        let verdict = vec![
            (
                "decision".to_string(),
                parse_slot("enum(approve, rework)").unwrap(),
            ),
            ("findings".to_string(), parse_slot("list[finding]").unwrap()),
        ];
        Records(BTreeMap::from([
            ("finding".to_string(), finding),
            ("verdict".to_string(), verdict),
        ]))
    }

    #[test]
    fn parses_the_grammar() {
        assert_eq!(
            parse_slot("list[enum(a, b-c)]?").unwrap(),
            Slot {
                ty: Type::List(Box::new(Type::Enum(vec!["a".into(), "b-c".into()]))),
                optional: true,
                description: None,
            }
        );
        assert_eq!(
            parse_type("finding").unwrap(),
            Type::Record("finding".into())
        );
        for (bad, reason) in [
            ("enum(a, a)", "appears twice"),
            ("enum(A)", "lowercase words"),
            ("list[text?]", "cannot be optional"),
            ("Text", "\"Text\" is not a type (did you mean \"text\"?)"),
            ("", "\"\" is not a type; use"),
        ] {
            let error = parse_slot(bad).unwrap_err();
            assert!(error.contains(reason), "{bad}: {error}");
        }
    }

    #[test]
    fn checks_values_with_exact_paths() {
        let records = verdict_records();
        let ty = Type::Record("verdict".into());
        let good = json!({"decision": "rework", "findings": [{"severity": "nit", "at": "a.rs:1"}]});
        assert_eq!(check_value(&ty, &good, &records, "verdict"), Ok(()));
        let cases = [
            (
                json!({"decision": "rework", "findings": [{"severity": "high", "at": "a.rs:1"}]}),
                "verdict.findings[0].severity: \"high\" is not one of blocker, major, minor, nit",
            ),
            (
                json!({"decision": "rework"}),
                "verdict.findings: missing (a verdict requires it)",
            ),
            (
                json!({"decision": "rework", "findings": [], "extra": 1}),
                "verdict: unknown field \"extra\" (a verdict has decision, findings)",
            ),
            (
                json!({"decision": "rework", "findings": [{"severity": "nit", "at": "x", "note": null}]}),
                "verdict.findings[0].note: null is not a value; leave an optional field out",
            ),
            (
                json!({"decision": 3, "findings": []}),
                "verdict.decision: expected one of approve | rework, got the number 3",
            ),
        ];
        for (value, expected) in cases {
            assert_eq!(
                check_value(&ty, &value, &records, "verdict").map_err(|e| e.to_string()),
                Err(expected.to_string())
            );
        }
        assert_eq!(
            check_value(&Type::Int, &json!(1.5), &records, "max_loc").map_err(|e| e.to_string()),
            Err("max_loc: expected a whole number, got the number 1.5".to_string())
        );
    }
}
