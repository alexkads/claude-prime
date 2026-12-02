# prime

Mod do Claude Code que traz o modo de trabalho do [Prime Agent](https://github.com/PrimeIntellect-ai/prime-agent) (MIT, commit `e955fba`), com scripts Python por trás.

| Comando | O que faz |
| --- | --- |
| `/meta <objetivo>` | Define a meta. Também `pausar`, `retomar` e `limpar`. |
| `/portao <comando>` | Acrescenta um comando que diz se o trabalho terminou. Também `limpar`. |
| `/autonomo [--rodadas N] [--turnos N] [--minutos N] [--tokens N] [tarefa]` | Trabalha sem perguntar. Também `parar`. |
| `/fluxo rodar <nome> [parâmetro=valor]` | Roda subagentes em etapas, com saídas conferidas. Sozinho, lista os fluxos. Também `conferir <nome>`, `parar` e `retomar`. |
| `/refinar [foco]` | Procura na conversa o que vale guardar e propõe uma mudança pequena na memória, numa skill, num agente ou no `CLAUDE.md`. |
| `/prime` | Abre o painel. `/prime reiniciar` zera o REPL. |

O modelo ganha `mcp__prime__python` (REPL persistente) e `mcp__prime__meta` (ver e concluir a meta).

- `scripts/kernel.py`: o REPL, um processo por sessão e por subagente. Acaba junto com o Claude Code.
- `scripts/repl.py`: o cliente que abre, usa e encerra o REPL.
- `scripts/portao.py`: roda um portão e não repete se os arquivos não mudaram.
- `scripts/fluxo.py`: compila o programa dos fluxos no primeiro uso e repassa os pedidos a ele.
- `scripts/etapa.py`: roda uma etapa Python num processo próprio, com limite de tempo.
- `src/`: o programa em Rust que decide qual etapa vem agora e confere cada saída. Não chama modelo nenhum: quem inicia os subagentes é o mod.
- `hooks/regras.ts`: limites e textos. `hooks/register.tsx`: o mod.

Limites padrão: 3 rodadas de continuação, 12 turnos (cada resposta do modelo conta um), 30 minutos, 80.000 tokens (entrada, saída e gravação de cache; a leitura do cache não conta), 3 novas tentativas por portão e 5 minutos por execução. Os limites são conferidos entre os turnos, não no meio de um.

Um `bash()` do REPL que termina sem o modelo ver o resultado gera um aviso, entregue quando a conversa está parada. Subagente não recebe aviso.

O código Python passa pela permissão normal do Claude Code. Os portões rodam sem perguntar, e por isso só o usuário os cria.

## Fluxos

Um fluxo é uma pasta com um `machine.toml`, no formato do [`pa-factory`](https://github.com/PrimeIntellect-ai/prime-agent/tree/e955fba0803be8450ade01644e3d8082052ae763/crates/pa-factory), que faz a leitura e a checagem dos tipos. O mod procura nesta ordem:

1. `.claude/fluxos/<nome>/` do projeto;
2. `~/.claude/fluxos/<nome>/`;
3. `fluxos/<nome>/` deste repositório, que traz o `revisar-mudancas`.

```toml
format = 1
name = "somar"
version = 1

[params]
ate = { type = "int", default = 2 }

[states.listar]
entry = true
kind = "python"
run = "nodes/n.py:listar"          # recebe um dict e devolve um dict
outputs = { numeros = "list[int]" }
next = "dobrar"

[states.dobrar]
agent = { prompt = "prompts/dobrar.md", model = "haiku" }   # usa {{n}}
inputs = { n = "listar.numeros" }
outputs = { dobro = "int" }
foreach = { over = "n", max = 3 }  # um subagente por item
retries = 1
```

- O subagente entrega as saídas por `mcp__prime__entregar`. Se o tipo estiver errado, a entrega é recusada e ele corrige.
- Uma falha que esgota as tentativas pausa o fluxo. Corrija e use `/fluxo retomar`.
- Só o usuário começa, para e retoma um fluxo. Parar a resposta, ou sair da sessão, também para o fluxo.
- Limites padrão: 8 etapas ao mesmo tempo, 50 subagentes por execução, 10 passagens por etapa e 60 segundos por etapa Python (9 minutos no máximo).
- Não há suporte a `resident`, `thinking`, `MACHINE.md` nem modelos fora do Claude. O `/fluxo conferir` avisa.
- As etapas Python rodam sem perguntar. Leia um fluxo de outra pessoa antes de rodar.
- O primeiro uso compila o programa e leva cerca de um minuto. Precisa do Rust (`cargo`) e de internet.

## Instalar e desenvolver

Para instalar em todas as sessões:

```bash
claude plugin install prime --marketplace alexkads/claude-prime
```

Depois de mudar o código, suba a `version` em `.claude-plugin/plugin.json`, envie ao GitHub e rode `claude plugin marketplace update claude-prime` e `claude plugin update prime@claude-prime`.

Para testar sem instalar: `claude --plugin-dir <pasta deste repositório>`. Os tipos em `.claude-plugin/types/` são gerados pelo Claude Code quando ele carrega o mod.

Testes: `cargo test`, `python3 tests/test_scripts.py` e `claude plugin test .`

## Licença

[MIT](LICENSE). O `pa-factory`, usado pelos fluxos, é do Prime Agent e também é MIT.
