"""Chama o programa dos fluxos (Rust) e o compila na primeira vez. Um JSON entra, um JSON sai."""

import fcntl
import hashlib
import json
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

RAIZ = Path(__file__).resolve().parent.parent
DADOS = Path(os.environ.get("CLAUDE_PLUGIN_DATA") or Path.home() / ".cache" / "claude-prime")


def versao():
    """Muda com o código, e não só com o número da versão."""
    resumo = hashlib.sha256()
    for arquivo in [RAIZ / "Cargo.toml", RAIZ / "Cargo.lock", *sorted((RAIZ / "src").glob("*.rs"))]:
        resumo.update(arquivo.name.encode() + b"\0" + arquivo.read_bytes())
    return resumo.hexdigest()[:16]


def programa():
    pronto = DADOS / "programa" / versao() / "bin" / "prime-fluxo"
    if pronto.exists():
        return pronto
    DADOS.mkdir(parents=True, exist_ok=True)
    with open(DADOS / "compilando", "w") as trava:
        fcntl.flock(trava, fcntl.LOCK_EX)
        if not pronto.exists():
            compilar(pronto.parent.parent)
    return pronto


def compilar(destino):
    cargo = shutil.which("cargo") or shutil.which("cargo", path=str(Path.home() / ".cargo" / "bin"))
    if not cargo:
        raise RuntimeError("Os fluxos precisam do Rust para compilar o programa na primeira vez: https://rustup.rs")
    ambiente = {**os.environ, "PATH": f"{Path(cargo).parent}:{os.environ.get('PATH', '')}"}
    with tempfile.TemporaryDirectory() as alvo:
        r = subprocess.run(
            [cargo, "install", "--path", str(RAIZ), "--locked", "--quiet", "--root", str(destino)],
            env={**ambiente, "CARGO_TARGET_DIR": alvo},
            cwd=RAIZ,
            capture_output=True,
            text=True,
        )
    if r.returncode != 0:
        shutil.rmtree(destino, ignore_errors=True)
        raise RuntimeError(f"O programa dos fluxos não compilou:\n{r.stderr[-1500:]}")
    for velho in destino.parent.iterdir():
        if velho != destino:
            shutil.rmtree(velho, ignore_errors=True)


def main():
    pedido = json.load(sys.stdin)
    if "pasta" in pedido:
        pedido["raiz"] = str(DADOS / "execucoes")
        pedido["niveis"] = [
            {"nome": "projeto", "pasta": str(Path(pedido["pasta"]) / ".claude" / "fluxos")},
            {"nome": "usuário", "pasta": str(Path.home() / ".claude" / "fluxos")},
            {"nome": "prime", "pasta": str(RAIZ / "fluxos")},
        ]
    try:
        r = subprocess.run([programa()], input=json.dumps(pedido), capture_output=True, text=True)
    except (RuntimeError, OSError) as erro:
        print(json.dumps({"erro": str(erro)}))
        return
    sys.stderr.write(r.stderr)
    sys.stdout.write(r.stdout)
    sys.exit(r.returncode)


if __name__ == "__main__":
    main()
