# prime

Mod do Claude Code que traz o modo de trabalho do [Prime Agent](https://github.com/PrimeIntellect-ai/prime-agent) (MIT, commit `e955fba`), com scripts Python por trás.

| Comando | O que faz |
| --- | --- |
| `/meta <objetivo>` | Define a meta. Também `pausar`, `retomar` e `limpar`. |
| `/portao <comando>` | Acrescenta um comando que diz se o trabalho terminou. Também `limpar`. |
| `/autonomo [--rodadas N] [--turnos N] [--minutos N] [--tokens N] [tarefa]` | Trabalha sem perguntar. Também `parar`. |
| `/prime` | Abre o painel. `/prime reiniciar` zera o REPL. |

O modelo ganha `mcp__prime__python` (REPL persistente) e `mcp__prime__meta` (ver e concluir a meta).

- `scripts/kernel.py`: o REPL, um processo por sessão e por subagente. Acaba junto com o Claude Code.
- `scripts/repl.py`: o cliente que abre, usa e encerra o REPL.
- `scripts/portao.py`: roda um portão e não repete se os arquivos não mudaram.
- `hooks/regras.ts`: limites e textos. `hooks/register.tsx`: o mod.

Limites padrão: 3 rodadas de continuação, 12 turnos (cada resposta do modelo conta um), 30 minutos, 80.000 tokens (entrada, saída e gravação de cache; a leitura do cache não conta), 3 novas tentativas por portão e 5 minutos por execução. Os limites são conferidos entre os turnos, não no meio de um.

Um `bash()` do REPL que termina sem o modelo ver o resultado gera um aviso, entregue quando a conversa está parada. Subagente não recebe aviso.

O código Python passa pela permissão normal do Claude Code. Os portões rodam sem perguntar, e por isso só o usuário os cria.

Para instalar em todas as sessões:

```bash
claude plugin install prime --marketplace alexkads/claude-prime
```

Depois de mudar o código, suba a `version` em `.claude-plugin/plugin.json`, envie ao GitHub e rode `claude plugin marketplace update claude-prime` e `claude plugin update prime@claude-prime`.

Para testar sem instalar: `claude --plugin-dir <pasta deste repositório>`. Os tipos em `.claude-plugin/types/` são gerados pelo Claude Code quando ele carrega o mod.

Testes: `python3 tests/test_scripts.py` e `claude plugin test .`
