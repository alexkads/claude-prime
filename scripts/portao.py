"""Roda um portão: o comando que diz se o trabalho terminou.

stdin:  {"comando", "pasta", "limite", "anterior"}  (anterior: a marca da última rodada, ou null)
stdout: {"passou", "codigo", "saida", "marca", "repetido"}

Se o workspace não mudou desde a rodada anterior, o comando não roda de novo
("repetido": true): o resultado seria o mesmo. Fora de um repositório Git, sempre roda.
"""
import hashlib
import json
import os
import signal
import subprocess
import sys

LIMITE_SAIDA = 6000
GIT = ["git", "--no-optional-locks", "-c", "core.fsmonitor=false", "-c", "diff.autoRefreshIndex=false"]
# Pastas geradas: o próprio portão escreve nelas, e isso não é mudança do trabalho.
FORA = ["target", "node_modules", ".next", "dist", "__pycache__", ".pytest_cache"]
FILTRO = ["--", "."] + [":(exclude,glob)**/%s/**" % p for p in FORA]


def git(pasta, *argumentos):
    return subprocess.run(GIT + list(argumentos), cwd=pasta, check=True, timeout=60,
                          stdout=subprocess.PIPE, stderr=subprocess.DEVNULL).stdout


def marca(pasta):
    """Resumo do conteúdo do workspace, ou None quando não dá para saber."""
    try:
        raiz = git(pasta, "rev-parse", "--show-toplevel").decode().rstrip("\n")
        soma = hashlib.sha256(git(raiz, "rev-parse", "HEAD"))
        soma.update(git(raiz, "diff", "--no-ext-diff", "--no-textconv", "--binary",
                        "--submodule=short", "--ignore-submodules=none", "HEAD", *FILTRO))
        novos = git(raiz, "ls-files", "--others", "--exclude-standard", "-z", *FILTRO)
        for nome in sorted(filter(None, novos.split(b"\0"))):
            caminho = os.path.join(os.fsencode(raiz), nome)
            soma.update(b"\0" + nome + b"\0")
            if os.path.islink(caminho):
                soma.update(os.readlink(caminho))
            elif os.path.isfile(caminho):
                with open(caminho, "rb") as f:
                    for pedaco in iter(lambda: f.read(1 << 20), b""):
                        soma.update(pedaco)
        return soma.hexdigest()
    except (OSError, subprocess.SubprocessError):
        return None


def rodar(comando, pasta, limite):
    processo = subprocess.Popen(["/bin/bash", "-c", comando], cwd=pasta, start_new_session=True,
                                stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)

    def matar(*_):
        try:
            os.killpg(processo.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass

    signal.signal(signal.SIGTERM, lambda *_: (matar(), os._exit(143)))
    try:
        saida, _ = processo.communicate(timeout=limite)
        return processo.returncode, saida
    except subprocess.TimeoutExpired:
        matar()
        saida, _ = processo.communicate()
        return None, saida + ("\n[parado: passou de %g s]" % limite).encode()


def main():
    pedido = json.load(sys.stdin)
    antes = marca(pedido["pasta"])
    if antes and antes == pedido.get("anterior"):
        json.dump({"repetido": True, "marca": antes}, sys.stdout)
        return
    codigo, saida = rodar(pedido["comando"], pedido["pasta"], pedido["limite"])
    texto = saida.decode("utf-8", "replace").strip()
    if len(texto) > LIMITE_SAIDA:
        texto = "[começo cortado]\n" + texto[-LIMITE_SAIDA:]
    json.dump({"repetido": False, "passou": codigo == 0, "codigo": codigo, "saida": texto,
               "marca": marca(pedido["pasta"])}, sys.stdout, ensure_ascii=False)


if __name__ == "__main__":
    main()
