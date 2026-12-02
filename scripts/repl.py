"""Cliente do REPL. Lê um pedido em JSON no stdin e escreve a resposta em JSON no stdout.

  repl.py executar   {"sessao", "agente", "codigo", "limite", "pai", "pasta"}
  repl.py aguardar   {"sessao", "limite"}   espera um bash() terminar sem o modelo ver
  repl.py colher     {"sessao"}   entrega os avisos prontos e os apaga
  repl.py encerrar   {"sessao"}   fecha todos os REPLs da sessão
"""
import fcntl
import glob
import hashlib
import json
import os
import shutil
import signal
import socket
import subprocess
import sys
import tempfile
import time

AQUI = os.path.dirname(os.path.abspath(__file__))
FOLGA = 5  # segundos além do limite antes de concluir que o kernel travou
OCIOSO_SUBAGENTE = 900


def curto(texto):
    return hashlib.sha256(texto.encode()).hexdigest()[:12]


def base():
    """Pasta só deste usuário: quem alcança o socket executa código como ele."""
    pasta = os.path.join(tempfile.gettempdir(), "prime-%d" % os.getuid())
    os.makedirs(pasta, mode=0o700, exist_ok=True)
    dados = os.lstat(pasta)
    if os.path.islink(pasta) or dados.st_uid != os.getuid() or dados.st_mode & 0o077:
        raise RuntimeError("%s não é uma pasta privada deste usuário" % pasta)
    return pasta


def conectar(caminho):
    conexao = socket.socket(socket.AF_UNIX)
    try:
        conexao.connect(caminho)
        return conexao
    except (FileNotFoundError, ConnectionRefusedError):
        conexao.close()
        return None


def abrir(raiz, pedido):
    """Conecta ao kernel, criando se preciso. Devolve (conexão, é_novo)."""
    caminho = raiz + ".sock"
    with open(raiz + ".trava", "w") as trava:
        fcntl.flock(trava, fcntl.LOCK_EX)
        conexao = conectar(caminho)
        if conexao:
            return conexao, False
        if os.path.exists(caminho):
            os.unlink(caminho)
        os.makedirs(raiz, mode=0o700, exist_ok=True)
        registro = os.path.join(raiz, "kernel.log")
        ocioso = OCIOSO_SUBAGENTE if pedido.get("agente") else 0
        with open(registro, "wb") as log:
            processo = subprocess.Popen(
                [sys.executable, os.path.join(AQUI, "kernel.py"), caminho, raiz,
                 str(pedido["pai"]), str(ocioso)],
                stdin=subprocess.DEVNULL, stdout=log, stderr=log,
                cwd=pedido["pasta"], start_new_session=True, close_fds=True,
            )
        prazo = time.monotonic() + 15
        while time.monotonic() < prazo and processo.poll() is None:
            conexao = conectar(caminho)
            if conexao:
                return conexao, True
            time.sleep(0.02)
        with open(registro, errors="replace") as f:
            raise RuntimeError("O REPL não iniciou: " + f.read()[-2000:])


def matar(raiz):
    try:
        with open(raiz + ".pid") as f:
            pid = int(f.read())
    except (FileNotFoundError, ValueError):
        pid = None
    # Só mata se o socket ainda responde: um pid velho pode já ser de outro programa.
    conexao = conectar(raiz + ".sock") if pid else None
    if conexao:
        conexao.close()
        for sinal in (signal.SIGTERM, signal.SIGKILL):
            try:
                os.kill(pid, sinal)
                for _ in range(40):
                    time.sleep(0.05)
                    os.kill(pid, 0)
            except ProcessLookupError:
                break
    for fim in (".sock", ".pid", ".trava"):
        try:
            os.unlink(raiz + fim)
        except FileNotFoundError:
            pass


def raiz_de(pedido):
    return os.path.join(base(), "%s-%s" % (curto(pedido["sessao"]), curto(pedido.get("agente") or "")))


def kernel_vivo(raiz):
    try:
        with open(raiz + ".pid") as f:
            os.kill(int(f.read()), 0)
        return True
    except (FileNotFoundError, ValueError, ProcessLookupError):
        return False


def aguardar(pedido):
    raiz = raiz_de(pedido)
    prazo = time.monotonic() + pedido["limite"]
    while time.monotonic() < prazo:
        esperando = glob.glob(os.path.join(raiz, "aviso-*.espera"))
        if glob.glob(os.path.join(raiz, "aviso-*.json")):
            return {"estado": "pronto"}
        if not esperando or not kernel_vivo(raiz):
            return {"estado": "nada"}
        time.sleep(0.5)
    return {"estado": "rodando"}


def colher(pedido):
    avisos = []
    for arquivo in sorted(glob.glob(os.path.join(raiz_de(pedido), "aviso-*.json")), key=os.path.getmtime):
        try:
            with open(arquivo, encoding="utf-8") as f:
                avisos.append(json.load(f))
            os.unlink(arquivo)
        except FileNotFoundError:
            pass  # o código viu o resultado neste instante
    return {"avisos": avisos}


def executar(pedido):
    raiz = raiz_de(pedido)
    conexao, novo = abrir(raiz, pedido)
    limite = pedido["limite"]
    with conexao:
        conexao.sendall((json.dumps({"codigo": pedido["codigo"], "limite": limite}) + "\n").encode())
        linhas = conexao.makefile("r", encoding="utf-8")
        linhas.readline()  # a vez desta célula chegou: só agora o prazo começa
        conexao.settimeout(limite + FOLGA)
        try:
            linha = linhas.readline()
        except socket.timeout:
            matar(raiz)
            return {"saida": "", "erro": "A célula passou de %g s e não aceitou a interrupção. "
                    "O REPL foi reiniciado e as variáveis se perderam." % limite, "novo": novo}
    if not linha:
        matar(raiz)
        return {"saida": "", "erro": "O REPL morreu durante a célula e as variáveis se perderam. "
                "A próxima chamada abre outro.", "novo": novo}
    return dict(json.loads(linha), novo=novo)


def encerrar(pedido):
    prefixo = os.path.join(base(), curto(pedido["sessao"]) + "-")
    raizes = {c[:-5] for c in glob.glob(prefixo + "*.sock")}
    for raiz in raizes:
        matar(raiz)
    for resto in glob.glob(prefixo + "*"):
        shutil.rmtree(resto, ignore_errors=True) if os.path.isdir(resto) else os.unlink(resto)
    return {"encerrados": len(raizes)}


def main():
    # Interrompido pelo Claude Code: sair fecha a conexão, e o kernel interrompe a célula.
    signal.signal(signal.SIGTERM, lambda *_: os._exit(143))
    acao = {"executar": executar, "aguardar": aguardar, "colher": colher, "encerrar": encerrar}[sys.argv[1]]
    try:
        resposta = acao(json.load(sys.stdin))
    except (OSError, RuntimeError) as erro:
        resposta = {"saida": "", "erro": str(erro)}
    json.dump(resposta, sys.stdout, ensure_ascii=False)


if __name__ == "__main__":
    main()
