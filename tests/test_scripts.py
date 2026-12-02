"""Testa o REPL e os portões com processos de verdade: python3 tests/test_scripts.py"""
import json
import os
import signal
import subprocess
import sys
import tempfile
import time
import unittest
import uuid

SCRIPTS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "scripts")


def chamar(script, *argumentos, **pedido):
    r = subprocess.run([sys.executable, os.path.join(SCRIPTS, script), *argumentos],
                       input=json.dumps(pedido), stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                       universal_newlines=True, timeout=60)
    assert r.returncode == 0, r.stderr
    return json.loads(r.stdout)


def esperar(condicao, segundos=10):
    prazo = time.monotonic() + segundos
    while not condicao():
        assert time.monotonic() < prazo, "a condição não aconteceu"
        time.sleep(0.05)


def vivo(pid):
    try:
        os.kill(pid, 0)
        return True
    except ProcessLookupError:
        return False


class Repl(unittest.TestCase):
    def setUp(self):
        self.sessao = uuid.uuid4().hex
        self.pasta = tempfile.TemporaryDirectory()
        self.addCleanup(self.pasta.cleanup)
        self.addCleanup(lambda: chamar("repl.py", "encerrar", sessao=self.sessao))

    def pedido(self, codigo, limite=20, agente="", pai=None):
        return dict(codigo=codigo, limite=limite, agente=agente, sessao=self.sessao,
                    pasta=self.pasta.name, pai=pai or os.getpid())

    def rodar(self, codigo, **opcoes):
        return chamar("repl.py", "executar", **self.pedido(codigo, **opcoes))

    def test_variaveis_ficam_entre_chamadas(self):
        self.assertTrue(self.rodar("import math\nx = 41")["novo"])
        r = self.rodar("x + 1")
        self.assertEqual((r["saida"], r["erro"], r["novo"]), ("42\n", None, False))

    def avisos(self, limite=10):
        estado = chamar("repl.py", "aguardar", sessao=self.sessao, limite=limite)["estado"]
        return estado, chamar("repl.py", "colher", sessao=self.sessao)["avisos"]

    def test_bash_que_termina_depois_da_celula_avisa_uma_vez(self):
        r = self.rodar("p = bash('sleep 1; echo pronto; exit 3')")
        self.assertEqual(r["pendentes"], 1)
        self.assertEqual(self.avisos(limite=0.2), ("rodando", []))
        estado, (aviso,) = self.avisos()
        self.assertEqual((estado, aviso["codigo"], aviso["saida"]), ("pronto", 3, "pronto\n"))
        self.assertEqual(self.avisos(), ("nada", []))

    def test_resultado_ja_visto_nao_avisa(self):
        self.assertEqual(self.rodar("bash('true').esperar()")["pendentes"], 0)
        self.assertEqual(self.rodar("bash('sleep 60').parar()")["pendentes"], 0)
        self.rodar("p = bash('true')\nq = bash('sleep 1')")
        self.assertEqual(chamar("repl.py", "aguardar", sessao=self.sessao, limite=10)["estado"], "pronto")
        self.assertEqual(self.rodar("p.codigo, q.esperar().codigo")["pendentes"], 0)
        self.assertEqual(self.avisos(), ("nada", []))

    def test_erro_mostra_a_linha_e_mantem_as_variaveis(self):
        r = self.rodar("x = 7\n1 / 0")
        self.assertIn("ZeroDivisionError", r["erro"])
        self.assertIn("1 / 0", r["erro"])
        self.assertNotIn("kernel.py", r["erro"])
        self.assertIn("SyntaxError", self.rodar("def")["erro"])
        self.assertIn("SystemExit", self.rodar("exit()")["erro"])
        self.assertEqual(self.rodar("x")["saida"], "7\n")

    def test_limite_interrompe_sem_perder_as_variaveis(self):
        r = self.rodar("x = 1\nprint('antes')\nimport time\ntime.sleep(30)", limite=1)
        self.assertIn("interrompida", r["erro"])
        self.assertEqual(r["saida"], "antes\n")
        self.assertEqual(self.rodar("x")["saida"], "1\n")

    def test_celula_que_ignora_a_interrupcao_reinicia_o_repl(self):
        r = self.rodar("while True:\n  try:\n    while True: pass\n  except BaseException: pass", limite=1)
        self.assertIn("reiniciado", r["erro"])
        self.assertTrue(self.rodar("1")["novo"])

    def test_stop_interrompe_a_celula(self):
        self.rodar("import time, os")
        marca = os.path.join(self.pasta.name, "rodando")
        cliente = subprocess.Popen([sys.executable, os.path.join(SCRIPTS, "repl.py"), "executar"],
                                   stdin=subprocess.PIPE, stdout=subprocess.DEVNULL)
        codigo = "open(%r, 'w').close()\ntime.sleep(40)\nfim = True" % marca
        cliente.stdin.write(json.dumps(self.pedido(codigo, limite=50)).encode())
        cliente.stdin.close()
        esperar(lambda: os.path.exists(marca))
        cliente.send_signal(signal.SIGTERM)
        cliente.wait(5)
        comeco = time.monotonic()
        self.assertEqual(self.rodar("'fim' in globals()")["saida"], "False\n")
        self.assertLess(time.monotonic() - comeco, 5)

    def test_saida_grande_volta_cortada_com_arquivo(self):
        r = self.rodar("print('a' * 50000)")
        self.assertLess(len(r["saida"]), 13000)
        with open(r["arquivo"]) as f:
            self.assertEqual(len(f.read()), 50001)

    def test_pega_a_saida_dos_processos_filhos(self):
        self.assertEqual(self.rodar("import os\nos.system('echo filho')")["saida"], "filho\n0\n")

    def test_bash_em_segundo_plano(self):
        r = self.rodar("p = bash('sleep 0.3; echo pronto; exit 3')\np.codigo")
        self.assertEqual(r["saida"], "")
        self.assertEqual(self.rodar("p.esperar(10)\n(p.codigo, p.saida)")["saida"], "(3, 'pronto\\n')\n")

    def test_roda_na_pasta_do_projeto(self):
        with open(os.path.join(self.pasta.name, "json.txt"), "w") as f:
            f.write("ola")
        self.assertEqual(self.rodar("open('json.txt').read()")["saida"], "ola\n")

    def test_subagente_tem_repl_proprio(self):
        self.rodar("x = 1")
        self.assertIn("NameError", self.rodar("x", agente="a1")["erro"])
        self.assertEqual(chamar("repl.py", "encerrar", sessao=self.sessao)["encerrados"], 2)

    def test_acaba_junto_com_o_claude_code(self):
        pai = subprocess.Popen(["sleep", "60"])
        pids = self.rodar("import os\np = bash('sleep 60')\nprint(os.getpid(), p.pid)", pai=pai.pid)["saida"].split()
        self.assertEqual(len(pids), 2)
        pai.kill()
        pai.wait()
        esperar(lambda: not any(vivo(int(p)) for p in pids))


class Portao(unittest.TestCase):
    def setUp(self):
        pasta = tempfile.TemporaryDirectory()
        self.addCleanup(pasta.cleanup)
        self.pasta = pasta.name
        for comando in (["init", "-q"], ["-c", "user.name=t", "-c", "user.email=t@t", "-c", "commit.gpgsign=false",
                                         "commit", "-q", "--allow-empty", "-m", "i"]):
            subprocess.run(["git", *comando], cwd=self.pasta, check=True)

    def rodar(self, comando, anterior=None, limite=20, pasta=None):
        return chamar("portao.py", comando=comando, pasta=pasta or self.pasta, limite=limite, anterior=anterior)

    def escrever(self, nome, texto):
        caminho = os.path.join(self.pasta, nome)
        os.makedirs(os.path.dirname(caminho), exist_ok=True)
        with open(caminho, "w") as f:
            f.write(texto)

    def test_passou_e_falhou(self):
        self.assertTrue(self.rodar("true")["passou"])
        r = self.rodar("echo motivo >&2; exit 2")
        self.assertEqual((r["passou"], r["codigo"], r["saida"]), (False, 2, "motivo"))

    def test_so_repete_quando_o_trabalho_muda(self):
        marca = self.rodar("false")["marca"]
        self.assertTrue(self.rodar("true", marca)["repetido"])
        self.escrever("target/saida", "gerado")
        self.assertTrue(self.rodar("true", marca)["repetido"])
        self.escrever("novo.txt", "a")
        depois = self.rodar("true", marca)
        self.assertFalse(depois["repetido"])
        self.escrever("novo.txt", "b")
        self.assertFalse(self.rodar("true", depois["marca"])["repetido"])

    def test_fora_do_git_sempre_roda(self):
        with tempfile.TemporaryDirectory() as fora:
            r = self.rodar("true", pasta=fora)
            self.assertIsNone(r["marca"])
            self.assertFalse(self.rodar("true", r["marca"], pasta=fora)["repetido"])

    def test_limite_mata_o_grupo(self):
        r = self.rodar("sleep 60 & echo $!; wait", limite=1)
        self.assertFalse(r["passou"])
        self.assertIn("passou de 1 s", r["saida"])
        esperar(lambda: not vivo(int(r["saida"].split()[0])))


class Etapa(unittest.TestCase):
    def rodar(self, corpo, limite=20, **entradas):
        with tempfile.TemporaryDirectory() as pasta:
            arquivo = os.path.join(pasta, "no.py")
            with open(arquivo, "w") as f:
                f.write(f"import os, subprocess, time\ndef f(e):\n    {corpo}\n")
            pid = os.path.join(pasta, "pid")
            r = chamar("etapa.py", arquivo=arquivo, funcao="f", entradas=entradas, pasta=pasta, pid=pid, limite=limite)
            self.assertFalse(os.path.exists(pid))
            return r

    def test_devolve_o_dict_e_ignora_o_que_imprime(self):
        self.assertEqual(self.rodar("print('x'); return {'n': e['a'] + 1}", a=1), {"valores": {"n": 2}})

    def test_erros_chegam_como_texto(self):
        self.assertEqual(self.rodar("raise ValueError('sem base')"), {"erro": "ValueError: sem base"})
        self.assertIn("JSON", self.rodar("return {'n': object()}")["erro"])
        self.assertIn("saiu com 3", self.rodar("os._exit(3)")["erro"])

    def test_o_limite_mata_tudo(self):
        with tempfile.TemporaryDirectory() as pasta:
            visto = os.path.join(pasta, "filho")
            corpo = "open(e['v'], 'w').write(str(subprocess.Popen(['sleep', '60']).pid)); time.sleep(60)"
            self.assertTrue(self.rodar(corpo, limite=1, v=visto)["tempo"])
            with open(visto) as f:
                filho = int(f.read())
            esperar(lambda: not vivo(filho))


if __name__ == "__main__":
    unittest.main()
