"""Gera os CSVs de `dados/` a partir das fontes descritas em `dados/ORIGEM.md`.

Uso (na raiz do DFe-API):

    python dados/ferramentas/gerar_dados.py --fontes CAMINHO [--baixar] [--terceiros ../terceiros]

`--fontes` é uma pasta de trabalho com os arquivos baixados da internet (IBGE e CONFAZ);
com `--baixar`, o script baixa esses arquivos para lá antes de gerar. As demais fontes vêm dos
projetos de terceiros em `../terceiros` (sped-nfe, ACBr e a tabela NCM do Siscomex).

Arquivos gerados: ufs.csv, municipios.csv, paises.csv, cfops.csv, webservices.csv, ncm.json e
ibpt/*.csv. `aliquotas_ibscbs.csv` e `tabelas.csv` são editados à mão.
"""

import argparse
import csv
import glob
import html
import json
import os
import re
import shutil
import sys
import urllib.request
import xml.etree.ElementTree as ET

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


def main():
    raiz = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
    p = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    p.add_argument("--fontes", required=True, help="pasta com os arquivos do IBGE e do CONFAZ")
    p.add_argument("--baixar", action="store_true", help="baixa os arquivos para --fontes antes")
    p.add_argument("--terceiros", default=os.path.join(raiz, "..", "..", "terceiros"))
    a = p.parse_args()
    if a.baixar:
        baixar(a.fontes)
    sped = os.path.join(a.terceiros, "sped-nfe", "storage")
    ufs(a.fontes, sped, raiz)
    municipios(a.fontes, raiz)
    paises(a.terceiros, raiz)
    cfops(a.fontes, raiz)
    webservices(sped, raiz)
    copias(a.terceiros, raiz)


if __name__ == "__main__":
    main()
