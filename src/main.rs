//! Um pedido JSON na entrada, uma resposta JSON na saída.
//!
//! O programa só decide: o mod inicia os subagentes, roda as etapas Python e conta de volta o que
//! aconteceu. O estado de cada execução fica em `<raiz>/<id>/estado.json`.

mod biblioteca;
mod execucao;
mod texto;

use std::fs;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use pa_factory::{Level, Machine, load_machine_dir};
use serde::Deserialize;
use serde_json::{Value, json};

use execucao::{Evento, Execucao};

const EXECUCOES_GUARDADAS: usize = 20;
const UM_DIA: Duration = Duration::from_secs(24 * 60 * 60);

#[derive(Deserialize)]
struct Nivel {
    nome: String,
    pasta: PathBuf,
}

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Pedido {
    Listar {
        niveis: Vec<Nivel>,
    },
    Conferir {
        niveis: Vec<Nivel>,
        nome: String,
    },
    Iniciar {
        niveis: Vec<Nivel>,
        /// `<fluxo> [parâmetros]`, como o usuário digitou.
        texto: String,
        raiz: PathBuf,
        /// Onde os agentes e as etapas Python trabalham.
        pasta: PathBuf,
    },
    Evento {
        execucao: PathBuf,
        evento: Evento,
    },
}

fn main() {
    let resposta = ler_pedido()
        .and_then(atender)
        .unwrap_or_else(|erro| json!({ "erro": erro }));
    let mut saida = std::io::stdout();
    let escreveu = serde_json::to_writer(&mut saida, &resposta)
        .map_err(std::io::Error::from)
        .and_then(|()| saida.flush());
    if escreveu.is_err() {
        std::process::exit(1);
    }
}

fn ler_pedido() -> Result<Pedido, String> {
    let mut entrada = String::new();
    std::io::stdin()
        .read_to_string(&mut entrada)
        .map_err(|e| format!("não deu para ler o pedido: {e}"))?;
    serde_json::from_str(&entrada).map_err(|e| format!("pedido inválido: {e}"))
}

fn atender(pedido: Pedido) -> Result<Value, String> {
    match pedido {
        Pedido::Listar { niveis } => Ok(biblioteca::listar(&como_niveis(niveis))),
        Pedido::Conferir { niveis, nome } => {
            let maquina = biblioteca::achar(&como_niveis(niveis), &nome)?;
            Ok(json!({ "texto": texto::descrever(&maquina) }))
        }
        Pedido::Iniciar {
            niveis,
            texto,
            raiz,
            pasta,
        } => iniciar(&como_niveis(niveis), &texto, &raiz, &pasta),
        Pedido::Evento { execucao, evento } => {
            let mut estado: Execucao = ler_estado(&execucao)?;
            let maquina = carregar(&execucao.join("fluxo").join(&estado.fluxo))?;
            let saida = estado.receber(&maquina, &execucao, evento, agora());
            gravar_estado(&execucao, &estado)?;
            Ok(saida)
        }
    }
}

fn iniciar(niveis: &[Level], texto: &str, raiz: &Path, pasta: &Path) -> Result<Value, String> {
    let texto = texto.trim();
    let (nome, resto) = texto.split_once(char::is_whitespace).unwrap_or((texto, ""));
    let maquina = biblioteca::achar(niveis, nome)?;
    let params = biblioteca::ler_params(&maquina, resto.trim())?;
    apagar_antigas(raiz);
    let instante = agora();
    let execucao = raiz.join(format!("{instante}-{}", std::process::id()));
    // Uma cópia: editar o fluxo no meio não muda a execução que já começou.
    let copia = execucao.join("fluxo").join(&maquina.name);
    copiar(&maquina.dir, &copia).map_err(|e| format!("não deu para copiar o fluxo: {e}"))?;
    let maquina = carregar(&copia)?;
    let (estado, mut saida) = Execucao::iniciar(&maquina, &execucao, params, pasta, instante);
    gravar_estado(&execucao, &estado)?;
    saida["execucao"] = json!(execucao);
    Ok(saida)
}

fn como_niveis(niveis: Vec<Nivel>) -> Vec<Level> {
    niveis
        .into_iter()
        .map(|n| Level {
            source: n.nome,
            dir: n.pasta,
        })
        .collect()
}

fn carregar(pasta: &Path) -> Result<Machine, String> {
    load_machine_dir(pasta).map_err(|problemas| biblioteca::juntar(&problemas))
}

fn agora() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

fn ler_estado(execucao: &Path) -> Result<Execucao, String> {
    let caminho = execucao.join("estado.json");
    let texto = fs::read_to_string(&caminho).map_err(|e| format!("{}: {e}", caminho.display()))?;
    serde_json::from_str(&texto).map_err(|e| format!("{}: {e}", caminho.display()))
}

fn gravar_estado(execucao: &Path, estado: &Execucao) -> Result<(), String> {
    let gravar = || -> std::io::Result<()> {
        let novo = execucao.join("estado.json.novo");
        fs::write(&novo, serde_json::to_vec_pretty(estado)?)?;
        fs::rename(&novo, execucao.join("estado.json"))
    };
    gravar().map_err(|e| {
        format!(
            "não deu para gravar o estado em {}: {e}",
            execucao.display()
        )
    })
}

fn copiar(de: &Path, para: &Path) -> std::io::Result<()> {
    fs::create_dir_all(para)?;
    for entrada in fs::read_dir(de)? {
        let entrada = entrada?;
        let destino = para.join(entrada.file_name());
        if entrada.path().is_dir() {
            if entrada.file_name() != "__pycache__" {
                copiar(&entrada.path(), &destino)?;
            }
        } else {
            fs::copy(entrada.path(), destino)?;
        }
    }
    Ok(())
}

/// Guarda as últimas execuções. As de menos de um dia ficam: podem ser de outra sessão aberta.
fn apagar_antigas(raiz: &Path) {
    let Ok(lidas) = fs::read_dir(raiz) else {
        return;
    };
    let mut pastas: Vec<PathBuf> = lidas
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.join("estado.json").is_file())
        .collect();
    pastas.sort();
    let sobram = pastas.len().saturating_sub(EXECUCOES_GUARDADAS);
    for pasta in pastas.into_iter().take(sobram) {
        let velha = fs::metadata(pasta.join("estado.json"))
            .and_then(|m| m.modified())
            .is_ok_and(|m| m.elapsed().is_ok_and(|t| t > UM_DIA));
        if velha {
            let _ = fs::remove_dir_all(&pasta);
        }
    }
}
