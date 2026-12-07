"""What the scripts say to the user, in the language the mod asks for; English when it does not."""

MESSAGES = {
    "windows": {
        "en": "prime works on macOS and Linux, not on Windows.",
        "pt-BR": "O prime funciona no macOS e no Linux, não no Windows.",
        "es": "prime funciona en macOS y Linux, no en Windows.",
    },
    "needs_rust": {
        "en": "Flows need a small program, and it could not be downloaded. Check the internet and try again, or install Rust to build it here: https://rustup.rs",
        "pt-BR": "Os fluxos precisam de um programa pequeno, e não deu para baixá-lo. Confira a internet e tente de novo, ou instale o Rust para compilá-lo aqui: https://rustup.rs",
        "es": "Los flujos necesitan un programa pequeño, y no se pudo descargar. Comprueba internet e inténtalo de nuevo, o instala Rust para compilarlo aquí: https://rustup.rs",
    },
    "wrong_program": {
        "en": "The flow program that was downloaded is not the one this version of the mod expects. It was deleted and nothing ran. Try again and, if it repeats, tell us: https://github.com/alexkads/claude-prime/issues",
        "pt-BR": "O programa dos fluxos que foi baixado não é o que esta versão do mod espera. Ele foi apagado e nada rodou. Tente de novo e, se repetir, avise: https://github.com/alexkads/claude-prime/issues",
        "es": "El programa de los flujos que se descargó no es el que espera esta versión del mod. Se borró y no se ejecutó nada. Inténtalo de nuevo y, si se repite, avísanos: https://github.com/alexkads/claude-prime/issues",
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
