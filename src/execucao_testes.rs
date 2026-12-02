use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

const LACO: &str = r#"
[states.fazer]
entry = true
agent = { prompt = "p.md", model = "haiku" }
inputs = { ajustes = "juiz.ajustes?" }
outputs = { plano = "text" }
max_entries = 2
next = ["a", "b"]

[states.a]
agent = { prompt = "p.md" }
inputs = { plano = "fazer.plano" }
outputs = { nota = "int" }
max_entries = 2
next = "juiz"

[states.b]
agent = { prompt = "p.md" }
inputs = { plano = "fazer.plano" }
outputs = { nota = "int" }
max_entries = 2
next = "juiz"

[states.juiz]
kind = "python"
run = "nodes/n.py:f"
join = ["a", "b"]
inputs = { a = "a.nota", b = "b.nota" }
outputs = { acao = "enum(aceitar, refazer)", ajustes = "text" }
max_entries = 2
route = { on = "acao", aceitar = "fim", refazer = "fazer" }

[states.fim]
agent = { prompt = "p.md" }
inputs = { plano = "fazer.plano" }
outputs = { texto = "text" }
"#;

const LISTA: &str = r#"
[states.listar]
kind = "python"
run = "nodes/n.py:f"
entry = true
outputs = { itens = "list[text]" }
next = "cada"

[states.cada]
agent = { prompt = "p.md" }
inputs = { item = "listar.itens" }
outputs = { nota = "text", peso = "int" }
foreach = { over = "item", max = 3 }
next = "fim"

[states.fim]
agent = { prompt = "p.md" }
inputs = { notas = "cada.nota", pesos = "cada.peso" }
outputs = { texto = "text" }
"#;

const UM: &str = r#"
[states.um]
entry = true
agent = { prompt = "p.md" }
outputs = { texto = "text" }
"#;

struct Cena {
    pasta: PathBuf,
    maquina: Machine,
    ex: Execucao,
    r: Value,
    acoes: Vec<Value>,
    agora: u64,
}

impl Drop for Cena {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.pasta);
    }
}

impl Cena {
    fn nova(run: &str, estados: &str) -> Self {
        static N: AtomicU32 = AtomicU32::new(0);
        let pasta = std::env::temp_dir().join(format!(
            "prime-fluxo-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let fluxo = pasta.join("teste");
        fs::create_dir_all(fluxo.join("nodes")).unwrap();
        fs::write(fluxo.join("p.md"), "Faça.").unwrap();
        fs::write(fluxo.join("nodes/n.py"), "def f(e):\n    return {}\n").unwrap();
        fs::write(
            fluxo.join("machine.toml"),
            format!("format = 1\nname = \"teste\"\nversion = 1\ndescription = \"t\"\n[run]\n{run}\n{estados}"),
        )
        .unwrap();
        let maquina = pa_factory::load_machine_dir(&fluxo)
            .unwrap_or_else(|p| panic!("{}", crate::biblioteca::juntar(&p)));
        let (ex, r) = Execucao::iniciar(&maquina, &pasta, Map::new(), &pasta, 0);
        let mut cena = Self {
            pasta,
            maquina,
            ex,
            r: Value::Null,
            acoes: Vec::new(),
            agora: 0,
        };
        cena.guardar(r);
        cena
    }

    /// O papel do mod: todo agente pedido começa na hora, e o id dele é `ag-<chave>`.
    fn guardar(&mut self, r: Value) {
        let novas = r["acoes"].as_array().unwrap().clone();
        self.r = r;
        self.acoes = novas.clone();
        for acao in novas.iter().filter(|a| a["tipo"] == "agente") {
            let chave = acao["chave"].as_str().unwrap().to_string();
            let r = self.mandar(Evento::Iniciado {
                agente: format!("ag-{chave}"),
                chave,
            });
            assert_eq!(r["acoes"], json!([]));
            self.r["prazo"] = r["prazo"].clone();
        }
    }

    fn mandar(&mut self, evento: Evento) -> Value {
        // Cada evento passa pelo arquivo, como no programa.
        self.ex = serde_json::from_str(&serde_json::to_string(&self.ex).unwrap()).unwrap();
        self.ex
            .receber(&self.maquina, &self.pasta, evento, self.agora)
    }

    fn evento(&mut self, evento: Evento) {
        let r = self.mandar(evento);
        self.guardar(r);
    }

    fn chaves(&self) -> Vec<&str> {
        self.acoes
            .iter()
            .filter_map(|a| a["chave"].as_str())
            .collect()
    }

    fn entregar(&mut self, chave: &str, valores: Value) -> Option<String> {
        let Value::Object(valores) = valores else {
            panic!("objeto")
        };
        let r = self.mandar(Evento::Entregar {
            agente: format!("ag-{chave}"),
            valores,
        });
        r["recusa"].as_str().map(str::to_string)
    }

    fn agente(&mut self, chave: &str, valores: Value) {
        assert_eq!(self.entregar(chave, valores), None);
        self.fim(chave, "");
    }

    fn fim(&mut self, chave: &str, erro: &str) {
        self.evento(Evento::Fim {
            agente: format!("ag-{chave}"),
            erro: erro.into(),
        });
    }

    fn python(&mut self, chave: &str, valores: Value) {
        self.evento(Evento::Resultado {
            chave: chave.into(),
            valores: Some(valores),
            erro: String::new(),
            tempo: false,
        });
    }

    fn situacao(&self) -> &str {
        self.r["visao"]["situacao"].as_str().unwrap()
    }
}

#[test]
fn uma_volta_refaz_com_os_ajustes_e_a_juncao_espera_os_dois() {
    let mut c = Cena::nova("", LACO);
    assert_eq!(c.chaves(), ["0.0.1"]);
    assert_eq!(c.acoes[0]["modelo"], "haiku");
    assert!(
        c.acoes[0]["prompt"]
            .as_str()
            .unwrap()
            .contains("(sem valor)")
    );
    c.agente("0.0.1", json!({ "plano": "v1" }));
    assert_eq!(c.chaves(), ["1.0.1", "2.0.1"]);
    c.agente("1.0.1", json!({ "nota": 3 }));
    assert!(c.chaves().is_empty());
    c.agente("2.0.1", json!({ "nota": 4 }));
    assert_eq!(c.acoes[0]["entradas"], json!({ "a": 3, "b": 4 }));
    c.python("3.0.1", json!({ "acao": "refazer", "ajustes": "encurte" }));
    assert!(c.acoes[0]["prompt"].as_str().unwrap().contains("encurte"));
    c.agente("4.0.1", json!({ "plano": "v2" }));
    c.agente("5.0.1", json!({ "nota": 9 }));
    assert!(c.chaves().is_empty(), "b da segunda volta ainda roda");
    c.agente("6.0.1", json!({ "nota": 8 }));
    assert_eq!(c.acoes[0]["entradas"], json!({ "a": 9, "b": 8 }));
    c.python("7.0.1", json!({ "acao": "aceitar", "ajustes": "" }));
    assert!(c.acoes[0]["prompt"].as_str().unwrap().contains("v2"));
    c.agente("8.0.1", json!({ "texto": "pronto" }));
    assert_eq!(c.situacao(), "concluido");
    let aviso = c.r["aviso"].as_str().unwrap();
    assert!(aviso.contains("concluído") && aviso.contains("pronto"));
}

#[test]
fn a_volta_barrada_aparece_no_aviso() {
    let mut c = Cena::nova(
        "",
        &LACO.replace(
            "ajustes = \"juiz.ajustes?\" }\noutputs = { plano = \"text\" }\nmax_entries = 2",
            "ajustes = \"juiz.ajustes?\" }\noutputs = { plano = \"text\" }\nmax_entries = 1",
        ),
    );
    c.agente("0.0.1", json!({ "plano": "v1" }));
    c.agente("1.0.1", json!({ "nota": 3 }));
    c.agente("2.0.1", json!({ "nota": 4 }));
    c.python("3.0.1", json!({ "acao": "refazer", "ajustes": "x" }));
    assert_eq!(c.situacao(), "concluido");
    assert!(
        c.r["aviso"]
            .as_str()
            .unwrap()
            .contains("fazer já tinha rodado 1")
    );
}

#[test]
fn um_agente_por_item_com_limite_de_paralelo_e_de_itens() {
    let mut c = Cena::nova("max_parallel = 2", LISTA);
    c.python("0.0.1", json!({ "itens": ["x", "y", "z", "sobra"] }));
    assert_eq!(c.chaves(), ["1.0.1", "1.1.1"]);
    c.agente("1.1.1", json!({ "nota": "B", "peso": 2 }));
    assert_eq!(c.chaves(), ["1.2.1"]);
    c.agente("1.2.1", json!({ "nota": "C", "peso": 3 }));
    c.agente("1.0.1", json!({ "nota": "A", "peso": 1 }));
    let prompt = c.acoes[0]["prompt"].as_str().unwrap();
    assert!(prompt.contains("A\n\nB\n\nC") && prompt.contains("[1,2,3]"));
}

#[test]
fn lista_vazia_passa_direto() {
    let mut c = Cena::nova("", LISTA);
    c.python("0.0.1", json!({ "itens": [] }));
    assert_eq!(c.chaves(), ["2.0.1"]);
}

#[test]
fn a_entrega_errada_volta_com_o_campo_e_a_incompleta_diz_o_que_falta() {
    let mut c = Cena::nova("", LISTA);
    c.python("0.0.1", json!({ "itens": ["x"] }));
    assert!(
        c.entregar("1.0.1", json!({ "peso": "muito" }))
            .unwrap()
            .contains("peso")
    );
    assert!(c.entregar("1.0.1", json!({ "outra": 1 })).is_some());
    assert!(
        c.entregar("1.0.1", json!({ "peso": 2 }))
            .unwrap()
            .contains("nota")
    );
    assert_eq!(c.entregar("1.0.1", json!({ "nota": "ok" })), None);
    assert!(c.entregar("de-fora", json!({ "nota": "ok" })).is_some());
}

#[test]
fn repete_e_ignora_o_resultado_da_tentativa_antiga() {
    let mut c = Cena::nova("", &format!("{UM}retries = 1\n"));
    c.fim("0.0.1", "");
    assert_eq!(c.chaves(), ["0.0.2"]);
    assert!(c.entregar("0.0.1", json!({ "texto": "velho" })).is_some());
    c.agente("0.0.2", json!({ "texto": "novo" }));
    assert!(c.r["aviso"].as_str().unwrap().contains("novo"));
}

#[test]
fn a_falha_pausa_e_retomar_refaz_so_ela() {
    let mut c = Cena::nova("", LISTA);
    c.python("0.0.1", json!({ "itens": ["x", "y"] }));
    c.fim("1.0.1", "caiu");
    assert_eq!(c.situacao(), "pausado");
    assert!(c.r["aviso"].as_str().unwrap().contains("caiu"));
    c.agente("1.1.1", json!({ "nota": "B", "peso": 2 }));
    assert_eq!((c.situacao(), c.r["aviso"].is_null()), ("pausado", true));
    c.evento(Evento::Retomar);
    assert_eq!(c.chaves(), ["1.0.2"]);
    c.agente("1.0.2", json!({ "nota": "A", "peso": 1 }));
    assert_eq!(c.chaves(), ["2.0.1"]);
}

#[test]
fn continue_segue_sem_a_etapa_que_falhou() {
    let estados = LISTA
        .replace("cada.nota\"", "cada.nota?\"")
        .replace("cada.peso\"", "cada.peso?\"");
    let mut c = Cena::nova("failure_policy = \"continue\"", &estados);
    c.python("0.0.1", json!({ "itens": ["x"] }));
    c.fim("1.0.1", "caiu");
    assert!(
        c.acoes[0]["prompt"]
            .as_str()
            .unwrap()
            .contains("(sem valor)")
    );
    c.agente("2.0.1", json!({ "texto": "fim" }));
    assert_eq!(c.situacao(), "falhou");
    assert!(c.r["aviso"].as_str().unwrap().contains("cada: caiu"));

    // Sem a entrada obrigatória, a etapa seguinte falha também.
    let mut c = Cena::nova("failure_policy = \"continue\"", LISTA);
    c.python("0.0.1", json!({ "itens": ["x"] }));
    c.fim("1.0.1", "caiu");
    assert_eq!((c.situacao(), c.chaves().len()), ("falhou", 0));
}

#[test]
fn fail_fast_e_parar_cancelam_o_que_roda() {
    let mut c = Cena::nova("failure_policy = \"fail_fast\"", LISTA);
    c.python("0.0.1", json!({ "itens": ["x", "y"] }));
    c.fim("1.0.1", "caiu");
    assert_eq!(c.situacao(), "falhou");
    assert_eq!(
        c.acoes,
        [json!({ "tipo": "cancelar", "agente": "ag-1.1.1" })]
    );
    c.fim("1.1.1", "aborted");
    assert_eq!((c.situacao(), c.r["aviso"].is_null()), ("falhou", true));

    let mut c = Cena::nova("", UM);
    c.evento(Evento::Parar {
        motivo: "você mandou".into(),
    });
    assert_eq!((c.situacao(), c.r["aviso"].is_null()), ("parado", true));
    assert_eq!(c.acoes.len(), 1);
    // Um agente que nasceu depois da parada também é cancelado.
    let r = c.mandar(Evento::Iniciado {
        chave: "0.0.1".into(),
        agente: "tarde".into(),
    });
    assert_eq!(r["acoes"][0]["agente"], "tarde");
}

#[test]
fn os_limites_pausam_e_retomar_da_outra_cota() {
    let mut c = Cena::nova("max_children = 1", LISTA);
    c.python("0.0.1", json!({ "itens": ["x", "y"] }));
    assert_eq!((c.situacao(), c.chaves().len()), ("pausado", 1));
    c.agente("1.0.1", json!({ "nota": "A", "peso": 1 }));
    c.evento(Evento::Retomar);
    assert_eq!(c.chaves(), ["1.1.1"]);

    let mut c = Cena::nova("budget = \"10s\"", UM);
    assert_eq!(c.r["prazo"], 10_000);
    c.agora = 10_000;
    c.evento(Evento::Tempo);
    assert_eq!(c.situacao(), "pausado");

    let mut c = Cena::nova("", &format!("{UM}budget = \"5s\"\nretries = 3\n"));
    c.agora = 5000;
    c.evento(Evento::Tempo);
    assert_eq!((c.situacao(), c.chaves().len()), ("pausado", 0));
    assert_eq!(c.acoes[0]["tipo"], "cancelar");
}

#[test]
fn o_arquivo_entregue_e_copiado() {
    let mut c = Cena::nova("", &UM.replace("\"text\"", "\"file\""));
    assert!(
        c.entregar("0.0.1", json!({ "texto": "nao-existe" }))
            .is_some()
    );
    let original = c.pasta.join("laudo.txt");
    fs::write(&original, "conteúdo").unwrap();
    c.agente("0.0.1", json!({ "texto": "laudo.txt" }));
    fs::remove_file(&original).unwrap();
    let guardado = c.ex.etapas["um"].valores.as_ref().unwrap()["texto"]
        .as_str()
        .unwrap();
    assert_eq!(fs::read_to_string(guardado).unwrap(), "conteúdo");
}

#[test]
fn le_os_parametros_digitados() {
    let c = Cena::nova(
        "",
        &format!(
            "[params]\ntarefa = {{ type = \"text\" }}\nmaximo = {{ type = \"int\", default = 3 }}\n{UM}"
        ),
    );
    let ler = |t| crate::biblioteca::ler_params(&c.maquina, t);
    assert_eq!(
        json!(ler("arrume o a=b").unwrap()),
        json!({ "tarefa": "arrume o a=b", "maximo": 3 })
    );
    assert_eq!(
        json!(ler("maximo=5 tarefa=duas palavras").unwrap()),
        json!({ "tarefa": "duas palavras", "maximo": 5 })
    );
    for errado in [
        "",
        "maximo=5",
        "tarefa=x maximo=muito",
        "sobra tarefa=x",
        "tarefa=x tarefa=y",
    ] {
        assert!(ler(errado).is_err(), "{errado}");
    }
}
