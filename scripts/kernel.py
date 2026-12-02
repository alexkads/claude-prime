"""REPL Python persistente: um processo por sessão (e por subagente).

Escuta num socket Unix. Cada conexão traz uma célula em JSON e recebe duas linhas:
{"inicio": n} quando a célula começa e o resultado quando termina. As células rodam
uma por vez, na thread principal, para que o limite de tempo e o Stop interrompam.
"""
import ast
import atexit
import glob
import json
import linecache
import os
import select
import shutil
import signal
import socket
import subprocess
import sys
import threading
import time
import traceback
import types

LIMITE_SAIDA = 12000
FIM_NO_AVISO = 2000


class TempoEsgotado(BaseException):
    pass


class Processo:
    """Comando iniciado por bash(). A saída vai para um arquivo, não para o contexto."""

    def __init__(self, comando, numero, pasta, cwd):
        self.comando = comando
        self.arquivo = os.path.join(pasta, "processo-%d.log" % numero)
        self._aviso = os.path.join(pasta, "aviso-%d" % numero)
        self._inicio = time.monotonic()
        with open(self.arquivo, "wb") as saida:
            self._p = subprocess.Popen(
                ["/bin/bash", "-c", comando],
                stdin=subprocess.DEVNULL, stdout=saida, stderr=subprocess.STDOUT,
                cwd=cwd, start_new_session=True,
            )
        self.pid = self._p.pid
        self._por_avisar = True
        open(self._aviso + ".espera", "w").close()

    def _visto(self):
        """O código já tem o resultado: não há o que avisar."""
        self._por_avisar = False
        for fim in (".espera", ".json"):
            try:
                os.unlink(self._aviso + fim)
            except FileNotFoundError:
                pass

    def _avisar(self):
        """Se terminou, deixa o aviso em arquivo para o mod colher."""
        if not self._por_avisar or self._p.poll() is None:
            return
        self._por_avisar = False
        with open(self.arquivo, "rb") as f:
            f.seek(max(0, os.fstat(f.fileno()).st_size - FIM_NO_AVISO))
            fim = f.read().decode("utf-8", "replace")
        with open(self._aviso + ".tmp", "w", encoding="utf-8") as f:
            json.dump({"comando": self.comando, "codigo": self._p.returncode, "saida": fim,
                       "segundos": round(time.monotonic() - self._inicio), "arquivo": self.arquivo}, f)
        # O .json aparece antes de o .espera sumir: quem olha nunca vê os dois faltando.
        os.replace(self._aviso + ".tmp", self._aviso + ".json")
        os.unlink(self._aviso + ".espera")

    @property
    def codigo(self):
        """Código de saída, ou None enquanto roda."""
        codigo = self._p.poll()
        if codigo is not None:
            self._visto()
        return codigo

    @property
    def saida(self):
        with open(self.arquivo, encoding="utf-8", errors="replace") as f:
            return f.read()

    def esperar(self, segundos=None):
        """Espera terminar e devolve o próprio processo. Estourado o prazo, ele segue rodando."""
        try:
            self._p.wait(segundos)
            self._visto()
        except subprocess.TimeoutExpired:
            pass
        return self

    def parar(self):
        self._visto()
        for sinal in (signal.SIGTERM, signal.SIGKILL):
            try:
                os.killpg(self.pid, sinal)
            except (ProcessLookupError, PermissionError):
                break
            try:
                self._p.wait(2)
                break
            except subprocess.TimeoutExpired:
                continue
        return self

    def __repr__(self):
        estado = "rodando" if self.codigo is None else "saiu com %d" % self.codigo
        return "<Processo %d %s: %s>" % (self.pid, estado, self.comando[:80])


class Kernel:
    def __init__(self, caminho, pasta, pai, ocioso):
        self.caminho, self.pasta, self.pai, self.ocioso = caminho, pasta, pai, ocioso
        self.numero = 0
        self.processos = []
        self.rodando = False
        self.em_celula = threading.Lock()  # presa, o código ainda pode ver os resultados sozinho
        self.ultimo_uso = time.monotonic()
        self.modulo = types.ModuleType("__main__")
        self.modulo.__dict__.update(bash=self.bash, processos=self.processos)
        sys.modules["__main__"] = self.modulo

    def bash(self, comando, cwd=None):
        """Inicia um comando em segundo plano e devolve um Processo."""
        processo = Processo(comando, len(self.processos) + 1, self.pasta, cwd)
        self.processos.append(processo)
        return processo

    def encerrar(self):
        for p in self.processos:
            if p.codigo is None:
                p.parar()
        for fim in (".sock", ".pid", ".trava"):
            try:
                os.unlink(self.caminho[:-5] + fim)
            except FileNotFoundError:
                pass
        shutil.rmtree(self.pasta, ignore_errors=True)

    def vigiar(self):
        """Sai quando o Claude Code acaba, ou quando um REPL de subagente fica parado."""
        while True:
            time.sleep(0.5)
            if self.em_celula.acquire(blocking=False):
                try:
                    for p in self.processos:
                        p._avisar()
                except OSError:
                    traceback.print_exc()
                finally:
                    self.em_celula.release()
            parado = time.monotonic() - self.ultimo_uso
            vencido = self.ocioso and not self.rodando and parado > self.ocioso
            if vencido or not vivo(self.pai):
                self.encerrar()
                os._exit(0)

    def ao_sinal(self, numero, _quadro):
        if numero == signal.SIGTERM:
            self.encerrar()
            os._exit(0)
        if self.rodando:
            raise TempoEsgotado() if numero == signal.SIGALRM else KeyboardInterrupt()

    def executar(self, codigo, limite):
        nome = "<celula-%d>" % self.numero
        linecache.cache[nome] = (len(codigo), None, codigo.splitlines(True), nome)
        ambiente = self.modulo.__dict__
        try:
            arvore = ast.parse(codigo, nome)
            final = None
            if arvore.body and isinstance(arvore.body[-1], ast.Expr):
                final = ast.Expression(arvore.body.pop().value)
            self.rodando = True
            signal.setitimer(signal.ITIMER_REAL, limite)
            exec(compile(arvore, nome, "exec"), ambiente)
            if final is not None:
                valor = eval(compile(final, nome, "eval"), ambiente)
                if valor is not None:
                    ambiente["_"] = valor
                    print(valor if isinstance(valor, str) else repr(valor))
            return None
        except TempoEsgotado:
            return "Passou de %g s e foi interrompida. As variáveis continuam." % limite
        except KeyboardInterrupt:
            return "Interrompida. As variáveis continuam."
        except BaseException as erro:
            rastro = erro.__traceback__
            while rastro and rastro.tb_frame.f_code.co_filename == __file__:
                rastro = rastro.tb_next
            return "".join(traceback.format_exception(type(erro), erro, rastro)).strip()
        finally:
            self.rodando = False
            signal.setitimer(signal.ITIMER_REAL, 0)

    def capturar(self, codigo, limite):
        """Desvia os descritores 1 e 2, para pegar também o que os processos filhos escrevem."""
        arquivo = os.path.join(self.pasta, "celula-%d.txt" % self.numero)
        guardados = os.dup(1), os.dup(2)
        with open(arquivo, "wb") as destino:
            os.dup2(destino.fileno(), 1)
            os.dup2(destino.fileno(), 2)
        try:
            erro = self.executar(codigo, limite)
        finally:
            for fluxo in (sys.stdout, sys.stderr):
                try:
                    fluxo.flush()
                except (OSError, ValueError):
                    pass
            os.dup2(guardados[0], 1)
            os.dup2(guardados[1], 2)
            for descritor in guardados:
                os.close(descritor)
        saida, cortada = ler_cortado(arquivo)
        if not cortada:
            os.unlink(arquivo)
        return {"celula": self.numero, "saida": saida, "erro": erro,
                "arquivo": arquivo if cortada else None}

    def atender(self, conexao):
        pedido = json.loads(conexao.makefile("r", encoding="utf-8").readline())
        self.numero += 1
        enviar(conexao, {"inicio": self.numero})
        fim = threading.Event()

        def interromper_se_desligar():
            # O cliente não manda mais nada: ficar legível aqui quer dizer que ele morreu (Stop).
            while not fim.is_set():
                if select.select([conexao], [], [], 0.2)[0] and not fim.is_set():
                    os.kill(os.getpid(), signal.SIGINT)
                    return

        vigia = threading.Thread(target=interromper_se_desligar, daemon=True)
        vigia.start()
        with self.em_celula:
            antes = len(self.processos)
            try:
                resposta = self.capturar(pedido["codigo"], pedido["limite"])
            finally:
                fim.set()
                vigia.join()
            for p in self.processos[antes:]:
                p.codigo  # o que começou e acabou nesta célula não gera aviso
            resposta["pendentes"] = len(glob.glob(os.path.join(self.pasta, "aviso-*")))
        enviar(conexao, resposta)

    def servir(self, servidor):
        for numero in (signal.SIGINT, signal.SIGALRM, signal.SIGTERM):
            signal.signal(numero, self.ao_sinal)
        atexit.register(self.encerrar)
        threading.Thread(target=self.vigiar, daemon=True).start()
        while True:
            conexao, _ = servidor.accept()
            self.ultimo_uso = time.monotonic()
            with conexao:
                try:
                    self.atender(conexao)
                except (OSError, ValueError):
                    pass  # o cliente sumiu no meio; a próxima célula segue normal
            self.ultimo_uso = time.monotonic()


def vivo(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False
    except PermissionError:
        return True


def ler_cortado(arquivo):
    """Devolve começo e fim da saída; o meio fica só no arquivo."""
    with open(arquivo, "rb") as f:
        tamanho = os.fstat(f.fileno()).st_size
        if tamanho <= LIMITE_SAIDA:
            return f.read().decode("utf-8", "replace"), False
        metade = LIMITE_SAIDA // 2
        comeco = f.read(metade).decode("utf-8", "replace")
        f.seek(-metade, os.SEEK_END)
        fim = f.read().decode("utf-8", "replace")
    return "%s\n[... %d bytes cortados ...]\n%s" % (comeco, tamanho - 2 * metade, fim), True


def enviar(conexao, dado):
    conexao.sendall((json.dumps(dado, ensure_ascii=False) + "\n").encode())


def main():
    caminho, pasta, pai, ocioso = sys.argv[1], sys.argv[2], int(sys.argv[3]), float(sys.argv[4])
    sys.argv = [""]
    sys.path[0] = ""  # importa da pasta do projeto, não da pasta deste script
    servidor = socket.socket(socket.AF_UNIX)
    servidor.bind(caminho)
    servidor.listen(16)
    with open(caminho[:-5] + ".pid", "w") as f:
        f.write(str(os.getpid()))
    Kernel(caminho, pasta, pai, ocioso).servir(servidor)


if __name__ == "__main__":
    main()
