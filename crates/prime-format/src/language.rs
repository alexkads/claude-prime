//! The language of what the user reads. What only the model reads stays in English.

use std::cell::Cell;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Language {
    #[default]
    English,
    Portuguese,
    Spanish,
}

thread_local! {
    static CURRENT: Cell<Language> = const { Cell::new(Language::English) };
}

/// A code the mod sends and this program does not know gives English.
pub fn choose(code: &str) {
    CURRENT.set(match code {
        "pt-BR" => Language::Portuguese,
        "es" => Language::Spanish,
        _ => Language::English,
    });
}

pub fn current() -> Language {
    CURRENT.get()
}

/// `format!` with the text in English, in Portuguese and in Spanish. The arguments come after a `;`.
macro_rules! say {
    ($en:literal, $pt:literal, $es:literal $(; $($args:tt)*)?) => {
        match $crate::language::current() {
            $crate::language::Language::English => format!($en $(, $($args)*)?),
            $crate::language::Language::Portuguese => format!($pt $(, $($args)*)?),
            $crate::language::Language::Spanish => format!($es $(, $($args)*)?),
        }
    };
}

pub(crate) use say;
