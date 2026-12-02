import subprocess

PARTES = 6


def git(*argumentos):
    r = subprocess.run(["git", *argumentos], capture_output=True, text=True)
    if r.returncode != 0:
        raise ValueError(r.stderr.strip())
    return [nome for nome in r.stdout.split("\0") if nome]


def listar(entradas):
    """Reparte os arquivos mudados em até seis partes, com os vizinhos juntos."""
    base = entradas["base"]
    if base.startswith("-"):
        raise ValueError(f"base inválida: {base}")
    mudados = git("diff", "--name-only", "--relative", "-z", base, "--")
    novos = git("ls-files", "--others", "--exclude-standard", "-z")
    arquivos = sorted({*mudados, *novos})
    if not arquivos:
        raise ValueError(f"nenhuma mudança em relação a {base}")
    tamanho = -(-len(arquivos) // PARTES)
    return {"partes": ["\n".join(arquivos[i : i + tamanho]) for i in range(0, len(arquivos), tamanho)]}
