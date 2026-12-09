# Origem dos dados de referência

Fonte do **banco inicial** (`dfe-api preparar-banco`, plano §7.10). `tabelas.csv` é o manifesto: tabela, arquivo (ou pasta), versão e fonte gravadas em `tabelas_versoes`. Versão vazia = a do próprio arquivo (IBPT, NCM); fonte vazia = a do próprio arquivo.

Os CSVs gerados saem de `ferramentas/gerar_dados.py` (ver o cabeçalho do script):

```sh
python dados/ferramentas/gerar_dados.py --fontes <pasta de trabalho> --baixar
```

| Arquivo | Formato | Fonte | Situação em 09/12/2026 |
|---|---|---|---|
| `ufs.csv` | `codigo,sigla,nome,fuso_horario,autorizador_nfe,autorizador_nfce,svc` | Código e nome: API de localidades do IBGE. Autorizadores: `sped-nfe/storage/autorizadores.json`. SVC: tabela do Portal Nacional da NF-e (a mesma de `Svc::padrao` da DFe-Lib). Fuso: capital da UF | 27 UFs |
| `municipios.csv` | `codigo,uf_codigo,nome` (`nome_busca` é calculado na importação) | API de localidades do IBGE (`/api/v1/localidades/municipios`) | 5.571 municípios |
| `paises.csv` | `codigo,nome,sigla_iso` | Tabela BACEN/IBGE do ACBr (`ACBrNFSeXConversao.pas`) | 248 países |
| `cfops.csv` | `codigo,descricao` | CONFAZ, Ajuste SINIEF 03/22 (redação vigente, alterada pelos Ajustes 41/22 e 29/23), sem os títulos de grupo | 609 CFOPs |
| `ncm.json` | JSON oficial do Siscomex | Portal Único Siscomex (cópia de `terceiros/NCM`) | Resolução Gecex nº 926/2026; 10.516 códigos de 8 dígitos |
| `webservices.csv` | `orgao,modelo,ambiente,servico,versao,url,operacao_soap` | `sped-nfe/storage` (`wsnfe_4.00_mod55.xml`, `wsnfe_4.00_mod65.xml`, `uri_consulta_nfce.json`) + Sefin Nacional (NFS-e) | sped-nfe de 08/12/2026; 419 endereços |
| `ibpt/TabelaIBPTax{UF}*.csv` | CSV oficial do IBPT (`;`, Windows-1252) | IBPT / De Olho no Imposto (cópia dos exemplos do ACBr) | versão 26.2.D, vigência de 17/11/2026 a **20/12/2026** |
| `aliquotas_ibscbs.csv` | `tributo,ente_codigo,aliquota,vigencia_inicio,vigencia_fim` (`ente_codigo` vazio = todos) | LC 214/2025, ano-teste de 2026, editado à mão | só 2026 |

## Pendentes

- **`cclass_trib`**: sem fonte local; o portal Conformidade Fácil (SVRS) recusou o download automático. Formato aceito pelo importador: `cst,codigo,descricao,tipo_aliquota,reducao_ibs,reducao_cbs,indicadores,documentos,vigencia_inicio,vigencia_fim` (reduções em %, `indicadores` objeto JSON, `documentos` lista JSON).
- **`servicos_nacionais`** (NFS-e, etapa F9): sem fonte local. Formato: `codigo,descricao,item_lc116,nbs`.
- **`aliquotas_ibscbs` de 2027 em diante**: incluir quando as alíquotas de referência forem publicadas.
- **IBPT**: a tabela 26.2.D vence em 20/12/2026; depois disso o `vTotTrib` fica sem dado até a próxima importação.

## Conversões feitas pelo gerador

- Webservices: elemento do sped-nfe → serviço da DFe-Lib (`NfeAutorizacao` → `autorizacao`, `NfeRetAutorizacao` → `retorno_autorizacao`, `NfeConsultaQR` → `url_qr_code` etc.); `SVCAN`/`SVCRS` → `SVC-AN`/`SVC-RS`. Ficam de fora `CscNFCe`, `NfeConsultaDest`, `NfeDownloadNF` e o `RecepcaoEPEC` antigo do AN (o EPEC da NF-e usa o `RecepcaoEvento` do AN). QR Code e URL de consulta da NFC-e ficam **por UF** (órgão = sigla), também nas UFs atendidas pela SVRS.
- NFS-e: base da API da Sefin Nacional (`https://sefin.nfse.gov.br/SefinNacional`; homologação = produção restrita).
