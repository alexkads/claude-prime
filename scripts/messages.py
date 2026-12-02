"""What the scripts say to the user, in the language the mod asks for; English when it does not."""

MESSAGES = {
    "windows": {
        "en": "prime works on macOS and Linux, not on Windows.",
        "pt-BR": "O prime funciona no macOS e no Linux, não no Windows.",
        "es": "prime funciona en macOS y Linux, no en Windows.",
    },
    "needs_rust": {
        "en": "Flows need Rust to build their program the first time: https://rustup.rs",
        "pt-BR": "Os fluxos precisam do Rust para compilar o programa deles na primeira vez: https://rustup.rs",
        "es": "Los flujos necesitan Rust para compilar su programa la primera vez: https://rustup.rs",
    },
    "did_not_build": {
        "en": "The flow program did not build:\n{error}",
        "pt-BR": "O programa dos fluxos não compilou:\n{error}",
        "es": "El programa de los flujos no se compiló:\n{error}",
    },
    "gate_stopped": {
        "en": "[stopped: ran past {seconds:g} s]",
        "pt-BR": "[parado: passou de {seconds:g} s]",
        "es": "[detenido: pasó de {seconds:g} s]",
    },
    "start_cut": {
        "en": "[start cut]",
        "pt-BR": "[início cortado]",
        "es": "[inicio cortado]",
    },
    "ran_past": {
        "en": "ran past {seconds:g} s",
        "pt-BR": "passou de {seconds:g} s",
        "es": "pasó de {seconds:g} s",
    },
    "exited": {
        "en": "exited with {code}: {error}",
        "pt-BR": "terminou com {code}: {error}",
        "es": "terminó con {code}: {error}",
    },
}


def say(request, key, **values):
    texts = MESSAGES[key]
    return texts.get(request.get("language"), texts["en"]).format(**values)
