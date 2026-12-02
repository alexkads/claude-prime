//! Acha os fluxos, confere se o executor dá conta deles e lê os parâmetros digitados.

use pa_factory::types::Type;
use pa_factory::{Diagnostic, Level, Machine, MachineKind, Work, compile, scan_library};
use serde_json::{Map, Value, json};

/// Uma etapa Python é uma chamada só, e o motor do Claude Code a corta em dez minutos.
pub const LIMITE_PYTHON_MS: u64 = 9 * 60 * 1000;

pub fn juntar(problemas: &[Diagnostic]) -> String {
    problemas
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join("\n")
}

pub fn listar(niveis: &[Level]) -> Value {
    let achados = scan_library(niveis);
    let fluxos: Vec<Value> = achados
        .machines()
        .filter(|m| m.kind == MachineKind::Directory)
        .map(|m| json!({ "nome": m.name, "descricao": m.description, "origem": m.source }))
        .collect();
    json!({ "fluxos": fluxos, "problemas": achados.warnings })
}

/// Acha pelo nome e confere tudo antes de qualquer etapa rodar.
pub fn achar(niveis: &[Level], nome: &str) -> Result<Machine, String> {
    if nome.is_empty() {
        return Err("Diga o nome do fluxo.".to_string());
    }
    let achados = scan_library(niveis);
    let fluxo = achados.resolve(nome)?;
    if fluxo.kind != MachineKind::Directory {
        return Err(format!(
            "{nome}: o formato MACHINE.md não roda aqui, só uma pasta com machine.toml"
        ));
    }
    let maquina =
        pa_factory::load_machine_dir(&fluxo.path).map_err(|problemas| juntar(&problemas))?;
    let problemas = sem_suporte(&maquina);
    if problemas.is_empty() {
        Ok(maquina)
    } else {
        Err(problemas.join("\n"))
    }
}

/// O que o formato aceita e este executor não faz. Recusar é melhor que ignorar.
pub fn sem_suporte(maquina: &Machine) -> Vec<String> {
    let mut problemas = Vec::new();
    for estado in &maquina.states {
        let id = &estado.id;
        if estado.resident {
            problemas.push(format!("{id}: resident não é suportado"));
        }
        match &estado.work {
            Work::Agent(agente) => {
                if agente.thinking.is_some() {
                    problemas.push(format!(
                        "{id}: thinking não é suportado; o Claude Code não deixa escolher o esforço de um subagente"
                    ));
                }
                if let Some(modelo) = &agente.model
                    && !modelo_aceito(modelo)
                {
                    problemas.push(format!(
                        "{id}: o modelo {modelo:?} não roda aqui; use haiku, sonnet, opus, fable ou um id claude-*"
                    ));
                }
            }
            Work::Python(_) => {
                if estado.budget_ms.is_some_and(|ms| ms > LIMITE_PYTHON_MS) {
                    problemas.push(format!("{id}: etapa Python tem no máximo 9 minutos"));
                }
            }
        }
    }
    problemas
}

fn modelo_aceito(modelo: &str) -> bool {
    matches!(modelo, "haiku" | "sonnet" | "opus" | "fable") || modelo.starts_with("claude-")
}

/// `a=1 b=texto com espaços`: cada valor vai até o próximo `parâmetro=`. Sem nenhum `=`, o texto
/// inteiro é o valor do único parâmetro obrigatório.
pub fn ler_params(maquina: &Machine, texto: &str) -> Result<Map<String, Value>, String> {
    let mut marcas: Vec<(usize, usize, &str)> = Vec::new();
    for param in &maquina.params {
        let chave = format!("{}=", param.name);
        for (inicio, _) in texto.match_indices(&chave) {
            let no_comeco = texto[..inicio]
                .chars()
                .next_back()
                .is_none_or(char::is_whitespace);
            if no_comeco {
                marcas.push((inicio, inicio + chave.len(), &param.name));
            }
        }
    }
    marcas.sort_unstable();

    let mut digitados: Vec<(&str, &str)> = Vec::new();
    if marcas.is_empty() && !texto.is_empty() {
        let obrigatorios: Vec<&str> = maquina
            .params
            .iter()
            .filter(|p| p.default.is_none())
            .map(|p| p.name.as_str())
            .collect();
        let [unico] = obrigatorios.as_slice() else {
            return Err(format!(
                "Diga cada parâmetro como nome=valor. {}",
                crate::texto::params(maquina)
            ));
        };
        digitados.push((unico, texto));
    } else if let Some((primeira, _, _)) = marcas.first()
        && !texto[..*primeira].trim().is_empty()
    {
        return Err(format!(
            "Não entendi {:?} antes dos parâmetros. {}",
            texto[..*primeira].trim(),
            crate::texto::params(maquina)
        ));
    }
    for (i, (_, inicio, nome)) in marcas.iter().enumerate() {
        let fim = marcas.get(i + 1).map_or(texto.len(), |m| m.0);
        digitados.push((nome, texto[*inicio..fim].trim()));
    }

    let mut valores = Map::new();
    for (nome, digitado) in digitados {
        let valor = match maquina.param(nome).map(|p| &p.ty) {
            Some(Type::Text | Type::Enum(_) | Type::File) | None => json!(digitado),
            Some(_) => serde_json::from_str(digitado).unwrap_or_else(|_| json!(digitado)),
        };
        if valores.insert(nome.to_string(), valor).is_some() {
            return Err(format!("O parâmetro {nome} apareceu duas vezes."));
        }
    }
    // O compile confere os tipos e completa os valores padrão.
    let pronto = compile(maquina, &valores).map_err(|problemas| juntar(&problemas))?;
    Ok(pronto
        .get("params")
        .and_then(Value::as_object)
        .cloned()
        .unwrap_or_default())
}
