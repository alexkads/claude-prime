"""Roda a função de uma etapa Python num processo próprio, com limite de tempo."""

import json
import os
import signal
import subprocess
import sys
import tempfile
import traceback
from pathlib import Path


def funcao(pedido):
    """No processo da etapa: o que a função imprime vai para o stderr e só o resultado para o stdout."""
    saida = os.fdopen(os.dup(1), "w")
    os.dup2(2, 1)
    arquivo = Path(pedido["arquivo"])
    sys.path[0:1] = [str(arquivo.parent), pedido["pasta"]]
    try:
        resultado = {"valores": getattr(__import__(arquivo.stem), pedido["funcao"])(pedido["entradas"])}
        texto = json.dumps(resultado, allow_nan=False)
    except Exception as erro:
        traceback.print_exc()
        texto = json.dumps({"erro": f"{type(erro).__name__}: {erro}"})
    saida.write(texto)
    saida.close()


def main():
    texto = sys.stdin.read()
    pedido = json.loads(texto)
    if sys.argv[1:] == ["funcao"]:
        funcao(pedido)
        return
    # Arquivos, e não pipes: um processo que a função deixou para trás seguraria o pipe aberto.
    with tempfile.TemporaryFile("w+") as saida, tempfile.TemporaryFile("w+", errors="replace") as erros:
        processo = subprocess.Popen(
            [sys.executable, "-B", __file__, "funcao"],
            stdin=subprocess.PIPE,
            stdout=saida,
            stderr=erros,
            cwd=pedido["pasta"],
            text=True,
            start_new_session=True,
        )
        Path(pedido["pid"]).write_text(str(processo.pid))
        try:
            processo.communicate(texto, timeout=pedido["limite"])
            tempo = False
        except subprocess.TimeoutExpired:
            tempo = True
        finally:
            try:
                os.killpg(processo.pid, signal.SIGKILL)
            except (ProcessLookupError, PermissionError):
                pass
            processo.wait()
            Path(pedido["pid"]).unlink(missing_ok=True)
        saida.seek(0)
        erros.seek(0)
        resultado = saida.read()
        if tempo:
            resultado = json.dumps({"erro": f"passou de {pedido['limite']:g} s", "tempo": True})
        elif not resultado:
            resultado = json.dumps({"erro": f"saiu com {processo.returncode}: {erros.read()[-1500:]}"})
        print(resultado)


if __name__ == "__main__":
    main()
