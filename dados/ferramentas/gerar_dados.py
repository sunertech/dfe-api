"""Gera os CSVs de `dados/` a partir das fontes descritas em `dados/ORIGEM.md`.

Uso (na raiz do DFe-API):

    python dados/ferramentas/gerar_dados.py --fontes CAMINHO [--baixar] [--terceiros ../terceiros]
    python dados/ferramentas/gerar_dados.py --so cclass_trib,servicos_nacionais

`--fontes` é uma pasta de trabalho com os arquivos baixados da internet (IBGE e CONFAZ);
com `--baixar`, o script baixa esses arquivos para lá antes de gerar. As demais fontes vêm dos
projetos de terceiros em `../terceiros`: sped-nfe, ACBr, a tabela NCM do Siscomex, a planilha
oficial do cClassTrib (`CST_cClassTrib_*.xlsx`) e a página da lista de serviços da NFS-e.
`--so` gera só as tabelas pedidas (`--fontes` só é exigido por ufs, municipios e cfops).

Arquivos gerados: ufs.csv, municipios.csv, paises.csv, cfops.csv, webservices.csv, ncm.json,
ibpt/*.csv, cclass_trib.csv e servicos_nacionais.csv. A linha do cClassTrib em `tabelas.csv`
recebe a versão do nome da planilha; o resto de `tabelas.csv` e `aliquotas_ibscbs.csv` são
editados à mão.

Só biblioteca padrão (o .xlsx é lido como zip de XMLs).
"""

import argparse
import csv
import datetime
import glob
import html
import json
import os
import re
import shutil
import sys
import urllib.request
import xml.etree.ElementTree as ET
import zipfile

URLS = {
    "ibge_municipios.json": "https://servicodados.ibge.gov.br/api/v1/localidades/municipios?view=nivelado",
    "ibge_ufs.json": "https://servicodados.ibge.gov.br/api/v1/localidades/estados?orderBy=id",
    "cfop_aj03_22.html": "https://www.confaz.fazenda.gov.br/legislacao/ajustes/2022/AJ003_22",
}

# Fuso horário (IANA) da capital de cada UF.
FUSOS = {
    "AC": "America/Rio_Branco", "AL": "America/Maceio", "AM": "America/Manaus",
    "AP": "America/Belem", "BA": "America/Bahia", "CE": "America/Fortaleza",
    "DF": "America/Sao_Paulo", "ES": "America/Sao_Paulo", "GO": "America/Sao_Paulo",
    "MA": "America/Fortaleza", "MG": "America/Sao_Paulo", "MS": "America/Campo_Grande",
    "MT": "America/Cuiaba", "PA": "America/Belem", "PB": "America/Fortaleza",
    "PE": "America/Recife", "PI": "America/Fortaleza", "PR": "America/Sao_Paulo",
    "RJ": "America/Sao_Paulo", "RN": "America/Fortaleza", "RO": "America/Porto_Velho",
    "RR": "America/Boa_Vista", "RS": "America/Sao_Paulo", "SC": "America/Sao_Paulo",
    "SE": "America/Maceio", "SP": "America/Sao_Paulo", "TO": "America/Araguaina",
}

# SVC padrão da UF (tabela do Portal Nacional da NF-e, a mesma de `Svc::padrao` da DFe-Lib).
SVC_RS = {"AM", "BA", "GO", "MA", "MS", "MT", "PE", "PR"}

# Elemento do sped-nfe → serviço da DFe-Lib (enum Servico em snake_case).
SERVICOS = {
    "NfeAutorizacao": "autorizacao",
    "NfeRetAutorizacao": "retorno_autorizacao",
    "NfeConsultaProtocolo": "consulta_protocolo",
    "NfeStatusServico": "status_servico",
    "RecepcaoEvento": "recepcao_evento",
    "NfeInutilizacao": "inutilizacao",
    "NfeConsultaCadastro": "consulta_cadastro",
    "NfeDistribuicaoDFe": "distribuicao_dfe",
    "NfeConsultaQR": "url_qr_code",
}
# Só na NFC-e (EPEC da SEFAZ-SP). Na NF-e, o EPEC vai pelo RecepcaoEvento do AN.
SERVICOS_NFCE = {"RecepcaoEPEC": "recepcao_epec", "EPECStatusServico": "status_servico_epec"}

ORGAOS = {"SVCAN": "SVC-AN", "SVCRS": "SVC-RS"}

# NFS-e Nacional: a URL é a base da API (a Lib acrescenta /nfse, /dps/{id}…).
SEFIN = {
    "producao": "https://sefin.nfse.gov.br/SefinNacional",
    "homologacao": "https://sefin.producaorestrita.nfse.gov.br/SefinNacional",
}

# "Tipo de Alíquota" da planilha do cClassTrib → cclass_trib.tipo_aliquota.
TIPOS_ALIQUOTA = {
    "Padrão": "padrao",
    "Fixa": "fixa",
    "Sem alíquota": "sem_aliquota",
    "Uniforme setorial": "uniforme_setorial",
    "Uniforme nacional (referência)": "uniforme_nacional",
}

# Erros de digitação da planilha oficial (anotados em ORIGEM.md).
CORRECOES_CCLASSTRIB = {"5100002": "510002"}

# dIniVig vazio na planilha: a tabela inteira começa em 01/01/2026.
VIGENCIA_PADRAO = "2026-01-01"

# Grupos exigidos (nomes do GruposExigidos da DFe-Lib) ← colunas da planilha.
GRUPOS = {
    "tributacao_regular": ["ind_gTribRegular"],
    "credito_presumido": ["ind_gCredPresOper"],
    "estorno_credito": ["ind_gEstornoCred"],
    "monofasia": ["ind_gMonoPadrao", "ind_gMonoReten", "ind_gMonoRet", "ind_gMonoDif"],
}

DOCUMENTOS = [("indNFe", "nfe"), ("indNFCe", "nfce"), ("indNFSe", "nfse")]


def escrever(caminho, cabecalho, linhas):
    with open(caminho, "w", encoding="utf-8", newline="") as f:
        w = csv.writer(f, lineterminator="\n")
        w.writerow(cabecalho)
        w.writerows(linhas)
    print(f"{os.path.relpath(caminho)}: {len(linhas)} linhas")


def baixar(fontes):
    os.makedirs(fontes, exist_ok=True)
    for nome, url in URLS.items():
        req = urllib.request.Request(url, headers={"User-Agent": "dfe-api-gerar-dados"})
        with urllib.request.urlopen(req, timeout=60) as r, open(os.path.join(fontes, nome), "wb") as f:
            f.write(r.read())
        print(f"baixado {nome}")


def ufs(fontes, sped, saida):
    estados = json.load(open(os.path.join(fontes, "ibge_ufs.json"), encoding="utf-8"))
    autorizadores = json.load(open(os.path.join(sped, "autorizadores.json"), encoding="utf-8"))
    linhas = []
    for e in sorted(estados, key=lambda e: e["id"]):
        uf = e["sigla"]
        linhas.append([
            e["id"], uf, e["nome"], FUSOS[uf],
            autorizadores["55"][uf], autorizadores["65"][uf],
            "SVC-RS" if uf in SVC_RS else "SVC-AN",
        ])
    assert len(linhas) == 27
    escrever(os.path.join(saida, "ufs.csv"),
             ["codigo", "sigla", "nome", "fuso_horario", "autorizador_nfe", "autorizador_nfce", "svc"],
             linhas)


def municipios(fontes, saida):
    dados = json.load(open(os.path.join(fontes, "ibge_municipios.json"), encoding="utf-8"))
    linhas = sorted((m["municipio-id"], m["UF-id"], m["municipio-nome"]) for m in dados)
    assert len({l[0] for l in linhas}) == len(linhas)
    escrever(os.path.join(saida, "municipios.csv"), ["codigo", "uf_codigo", "nome"], linhas)


def paises(terceiros, saida):
    pas = os.path.join(terceiros, "ACBrLib", "Fontes", "ACBrDFe", "ACBrNFSeX", "Base",
                       "ACBrNFSeXConversao.pas")
    texto = open(pas, "rb").read().decode("cp1252")
    itens = re.findall(
        r"\(CodPaisIBGE:\s*(\d+);\s*DescricaoPaisIBGE:\s*'((?:[^']|'')*)';\s*ISO2:\s*'([^']*)'", texto)
    linhas = sorted((int(c), n.replace("''", "'").strip(), iso.strip()) for c, n, iso in itens)
    assert len({l[0] for l in linhas}) == len(linhas)
    assert (1058, "BRASIL", "BR") in linhas
    escrever(os.path.join(saida, "paises.csv"), ["codigo", "nome", "sigla_iso"], linhas)


def cfops(fontes, saida):
    texto = open(os.path.join(fontes, "cfop_aj03_22.html"), "rb").read().decode("utf-8")
    vistos = {}
    for atributos, corpo in re.findall(r"<p([^>]*)>(.*?)</p>", texto, re.S):
        # A5-2NovaRedacao = redação vigente; A8-3RedacaoAnt = redações anteriores.
        if "A5-2NovaRedacao" not in atributos:
            continue
        linha = re.sub(r"\s+", " ", html.unescape(re.sub(r"<[^>]+>", "", corpo))).strip()
        m = re.match(r"^(\d)\.(\d{3})\s*[-–]\s*(.+)$", linha)
        if not m:
            continue
        descricao = m.group(3).strip().rstrip(".").strip()
        letras = [c for c in descricao if c.isalpha()]
        if letras and all(c.isupper() for c in letras):
            continue  # título de grupo (5.100 - VENDAS DE PRODUÇÃO...)
        codigo = int(m.group(1) + m.group(2))
        if codigo in vistos and vistos[codigo] != descricao:
            sys.exit(f"CFOP {codigo} com duas redações vigentes")
        vistos[codigo] = descricao
    assert 5102 in vistos and 5405 in vistos and 5949 in vistos
    escrever(os.path.join(saida, "cfops.csv"), ["codigo", "descricao"], sorted(vistos.items()))


def webservices(sped, saida):
    linhas = {}

    def incluir(orgao, modelo, ambiente, servico, versao, url, operacao):
        chave = (orgao, modelo, ambiente, servico)
        if chave in linhas and linhas[chave][5] != url:
            sys.exit(f"duas URLs para {chave}")
        linhas[chave] = [orgao, modelo, ambiente, servico, versao, url, operacao]

    for arquivo, modelo in (("wsnfe_4.00_mod55.xml", "nfe"), ("wsnfe_4.00_mod65.xml", "nfce")):
        raiz = ET.parse(os.path.join(sped, arquivo)).getroot()
        for bloco in raiz.findall("UF"):
            sigla = bloco.findtext("sigla").strip()
            orgao = ORGAOS.get(sigla, sigla)
            for ambiente in bloco:
                if ambiente.tag not in ("producao", "homologacao"):
                    continue
                for e in ambiente:
                    url = (e.text or "").strip()
                    servico = SERVICOS.get(e.tag) or (SERVICOS_NFCE.get(e.tag) if modelo == "nfce" else None)
                    if not url or not servico:
                        continue
                    operacao = None if servico == "url_qr_code" else e.get("operation")
                    incluir(orgao, modelo, ambiente.tag, servico, e.get("version"), url, operacao)

    consulta = json.load(open(os.path.join(sped, "uri_consulta_nfce.json"), encoding="utf-8"))
    for tp_amb, ambiente in (("1", "producao"), ("2", "homologacao")):
        for uf, url in consulta[tp_amb].items():
            incluir(uf, "nfce", ambiente, "url_consulta_chave", "", url.strip(), None)

    for ambiente, url in SEFIN.items():
        for servico in ("nfse_emissao", "nfse_consulta", "nfse_eventos"):
            incluir("SEFIN", "nfse", ambiente, servico, "1.01", url, None)

    escrever(os.path.join(saida, "webservices.csv"),
             ["orgao", "modelo", "ambiente", "servico", "versao", "url", "operacao_soap"],
             [linhas[k] for k in sorted(linhas)])


def copias(terceiros, saida):
    ncm = sorted(glob.glob(os.path.join(terceiros, "NCM", "Tabela_NCM_Vigente_*.json")))[-1]
    shutil.copyfile(ncm, os.path.join(saida, "ncm.json"))
    print(f"dados/ncm.json <- {os.path.basename(ncm)}")
    destino = os.path.join(saida, "ibpt")
    os.makedirs(destino, exist_ok=True)
    for antigo in glob.glob(os.path.join(destino, "*.csv")):
        os.remove(antigo)
    arquivos = sorted(glob.glob(os.path.join(
        terceiros, "ACBrLib", "Exemplos", "ACBrTCP", "ACBrIBPTax", "tabela", "TabelaIBPTax*.csv")))
    assert len(arquivos) == 27, len(arquivos)
    for a in arquivos:
        shutil.copyfile(a, os.path.join(destino, os.path.basename(a)))
    print(f"dados/ibpt: {len(arquivos)} arquivos")


def planilha(caminho, aba):
    """Linhas de uma aba de .xlsx como listas de texto (None = célula vazia)."""
    m = "{http://schemas.openxmlformats.org/spreadsheetml/2006/main}"
    r = "{http://schemas.openxmlformats.org/officeDocument/2006/relationships}"
    z = zipfile.ZipFile(caminho)
    textos = ["".join(t.text or "" for t in si.iter(m + "t"))
              for si in ET.fromstring(z.read("xl/sharedStrings.xml")).findall(m + "si")]
    alvos = {rel.get("Id"): rel.get("Target")
             for rel in ET.fromstring(z.read("xl/_rels/workbook.xml.rels"))}
    folhas = ET.fromstring(z.read("xl/workbook.xml")).find(m + "sheets")
    folha = next((f for f in folhas if f.get("name") == aba), None)
    if folha is None:
        sys.exit(f"{os.path.basename(caminho)}: sem a aba {aba}")
    alvo = alvos[folha.get(r + "id")].lstrip("/")
    dados = ET.fromstring(z.read(alvo if alvo.startswith("xl/") else "xl/" + alvo))

    def coluna(ref):
        n = 0
        for c in re.match(r"[A-Z]+", ref).group(0):
            n = n * 26 + ord(c) - 64
        return n - 1

    linhas = []
    for linha in dados.find(m + "sheetData").findall(m + "row"):
        valores = {}
        for c in linha.findall(m + "c"):
            v = c.find(m + "v")
            if c.get("t") == "inlineStr":
                valores[coluna(c.get("r"))] = "".join(t.text or "" for t in c.iter(m + "t"))
            elif v is not None:
                valores[coluna(c.get("r"))] = textos[int(v.text)] if c.get("t") == "s" else v.text
        linhas.append([valores.get(i) for i in range(max(valores) + 1)] if valores else [])
    return linhas


def data_excel(serial):
    return (datetime.date(1899, 12, 30) + datetime.timedelta(days=int(float(serial)))).isoformat()


def espacos(texto):
    return re.sub(r"\s+", " ", texto or "").strip()


def cclass_trib(terceiros, saida):
    arquivos = sorted(glob.glob(os.path.join(terceiros, "CST_cClassTrib_*.xlsx")))
    if not arquivos:
        sys.exit("sem CST_cClassTrib_*.xlsx em terceiros/")
    caminho = arquivos[-1]
    versao = re.search(r"(\d{4}-\d{2}-\d{2})", os.path.basename(caminho)).group(1)
    tabela = planilha(caminho, "cClassTrib")
    cabecalho = [espacos(c) for c in tabela[0]]
    indice = {nome: i for i, nome in enumerate(cabecalho)}

    def campo(linha, nome):
        i = indice[nome]
        return linha[i] if i < len(linha) else None

    def flag(linha, nome, aceita_x=False):
        v = campo(linha, nome)
        # "x" nos documentos só aparece nos redutores sociais 210001–210003 (também sem
        # dIniVig): ainda sem definição, contam como "não vale".
        if v == "x" and aceita_x:
            marcados_x.add(campo(linha, "cClassTrib"))
        elif v not in (None, "0", "1"):
            sys.exit(f"{nome} = {v!r}: esperava 0, 1 ou vazio")
        return v == "1"

    linhas, sem_vigencia, marcados_x = [], [], set()
    for linha in tabela[1:]:
        original = campo(linha, "cClassTrib") if linha else None
        if not original:
            continue
        codigo = CORRECOES_CCLASSTRIB.get(original, original)
        cst = campo(linha, "CST-IBS/CBS")
        if not re.fullmatch(r"\d{6}", codigo) or codigo[:3] != cst:
            sys.exit(f"cClassTrib {original!r} do CST {cst!r} fora do formato")
        tipo = espacos(campo(linha, "Tipo de Alíquota"))
        if tipo not in TIPOS_ALIQUOTA:
            sys.exit(f"cClassTrib {codigo}: tipo de alíquota desconhecido {tipo!r}")
        inicio = campo(linha, "dIniVig")
        if inicio is None:
            sem_vigencia.append(codigo)
        fim = campo(linha, "dFimVig")
        indicadores = {grupo: any(flag(linha, c) for c in colunas)
                       for grupo, colunas in GRUPOS.items()}
        documentos = [d for c, d in DOCUMENTOS if flag(linha, c, aceita_x=True)]
        linhas.append([
            cst, codigo,
            espacos(campo(linha, "Nome cClassTrib")),
            espacos(campo(linha, "Descrição cClassTrib")),
            TIPOS_ALIQUOTA[tipo],
            campo(linha, "pRedIBS") or "0",
            campo(linha, "pRedCBS") or "0",
            json.dumps(indicadores, separators=(",", ":")),
            json.dumps(documentos, separators=(",", ":")),
            data_excel(inicio) if inicio else VIGENCIA_PADRAO,
            data_excel(fim) if fim else "",
        ])
    linhas.sort(key=lambda l: l[1])
    assert len({l[1] for l in linhas}) == len(linhas), "cClassTrib repetido"
    if sem_vigencia:
        print(f"cClassTrib sem dIniVig (usado {VIGENCIA_PADRAO}): {', '.join(sem_vigencia)}")
    if marcados_x:
        print(f"cClassTrib com 'x' nos documentos (sem documento): {', '.join(sorted(marcados_x))}")
    escrever(os.path.join(saida, "cclass_trib.csv"),
             ["cst", "codigo", "descricao", "descricao_completa", "tipo_aliquota", "reducao_ibs",
              "reducao_cbs", "indicadores", "documentos", "vigencia_inicio", "vigencia_fim"],
             linhas)
    manifesto(saida, "cclass_trib", versao,
              f"SVRS Conformidade Fácil ({os.path.basename(caminho)})")


def servicos_nacionais(terceiros, saida):
    arquivos = glob.glob(os.path.join(terceiros, "Lista de Servi*116*.html"))
    if len(arquivos) != 1:
        sys.exit(f"esperava uma página da lista de serviços da LC 116 em terceiros/: {arquivos}")
    texto = open(arquivos[0], encoding="utf-8").read()
    linhas = []
    for celula in re.findall(r"<td[^>]*>(.*?)</td>", texto, re.S):
        valor = espacos(html.unescape(re.sub(r"<[^>]+>", " ", celula)))
        m = re.fullmatch(r"(\d{6})\s*-\s*(.+)", valor)
        if not m:
            sys.exit(f"célula fora do formato 'NNNNNN - descrição': {valor[:80]!r}")
        codigo = m.group(1)
        # 99 não é item da LC 116 (990101 = serviço sem incidência de ISSQN e ICMS).
        item = "" if codigo[:2] == "99" else f"{codigo[:2]}.{codigo[2:4]}"
        linhas.append([codigo, m.group(2), item, ""])
    linhas.sort()
    assert len({l[0] for l in linhas}) == len(linhas), "cTribNac repetido"
    escrever(os.path.join(saida, "servicos_nacionais.csv"),
             ["codigo", "descricao", "item_lc116", "nbs"], linhas)


def manifesto(saida, tabela, versao, fonte):
    """Atualiza versão e fonte de uma tabela em tabelas.csv, sem mexer nas outras linhas."""
    caminho = os.path.join(saida, "tabelas.csv")
    with open(caminho, encoding="utf-8", newline="") as f:
        linhas = list(csv.reader(f))
    alvo = next((l for l in linhas[1:] if l[0] == tabela), None)
    if alvo is None:
        sys.exit(f"tabelas.csv sem a linha de {tabela}")
    alvo[2], alvo[3] = versao, fonte
    with open(caminho, "w", encoding="utf-8", newline="") as f:
        csv.writer(f, lineterminator="\n").writerows(linhas)
    print(f"tabelas.csv: {tabela} versão {versao}")


GERADORES = ["ufs", "municipios", "paises", "cfops", "webservices", "copias", "cclass_trib",
             "servicos_nacionais"]
PRECISAM_DE_FONTES = {"ufs", "municipios", "cfops"}


def main():
    raiz = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--fontes", help="pasta com os arquivos do IBGE e do CONFAZ")
    p.add_argument("--baixar", action="store_true", help="baixa os arquivos para --fontes antes")
    p.add_argument("--terceiros", default=os.path.join(raiz, "..", "..", "terceiros"))
    p.add_argument("--so", help="gera só estas, separadas por vírgula: " + ", ".join(GERADORES))
    a = p.parse_args()
    escolhidos = a.so.split(",") if a.so else GERADORES
    desconhecidos = set(escolhidos) - set(GERADORES)
    if desconhecidos:
        p.error(f"--so: desconhecido(s) {', '.join(sorted(desconhecidos))}")
    if PRECISAM_DE_FONTES & set(escolhidos) and not a.fontes:
        p.error("--fontes é obrigatório para " + ", ".join(sorted(PRECISAM_DE_FONTES)))
    if a.baixar:
        baixar(a.fontes)
    sped = os.path.join(a.terceiros, "sped-nfe", "storage")
    passos = {
        "ufs": lambda: ufs(a.fontes, sped, raiz),
        "municipios": lambda: municipios(a.fontes, raiz),
        "paises": lambda: paises(a.terceiros, raiz),
        "cfops": lambda: cfops(a.fontes, raiz),
        "webservices": lambda: webservices(sped, raiz),
        "copias": lambda: copias(a.terceiros, raiz),
        "cclass_trib": lambda: cclass_trib(a.terceiros, raiz),
        "servicos_nacionais": lambda: servicos_nacionais(a.terceiros, raiz),
    }
    for nome in GERADORES:
        if nome in escolhidos:
            passos[nome]()


if __name__ == "__main__":
    main()
