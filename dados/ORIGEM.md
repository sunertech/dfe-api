# Origem dos dados de referência

Fonte do **banco inicial** (`dfe-api preparar-banco`, plano §7.10). `tabelas.csv` é o manifesto: tabela, arquivo (ou pasta), versão e fonte gravadas em `tabelas_versoes`. Versão vazia = a do próprio arquivo (IBPT, NCM); fonte vazia = a do próprio arquivo.

Os CSVs gerados saem de `ferramentas/gerar_dados.py` (ver o cabeçalho do script):

```sh
python dados/ferramentas/gerar_dados.py --fontes <pasta de trabalho> --baixar
python dados/ferramentas/gerar_dados.py --so cclass_trib,servicos_nacionais   # só as fontes de terceiros/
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
| `cclass_trib.csv` | `cst,codigo,descricao,descricao_completa,tipo_aliquota,reducao_ibs,reducao_cbs,indicadores,documentos,vigencia_inicio,vigencia_fim` (reduções em %; `descricao_completa` vazia = repete a curta; `indicadores` = objeto JSON com `tributacao_regular`, `credito_presumido`, `estorno_credito` e `monofasia`; `documentos` = lista JSON de `nfe`, `nfce` e `nfse`, `[]` = nenhum) | Planilha oficial da SVRS/Conformidade Fácil (`terceiros/CST_cClassTrib_*.xlsx`, aba `cClassTrib`) | versão de 03/10/2025; 142 códigos. Pode haver versão mais nova no portal |
| `servicos_nacionais.csv` | `codigo,descricao,item_lc116,nbs` (`codigo` = cTribNac de 6 dígitos; `item_lc116` = `NN.NN`; `nbs` = 9 dígitos) | Portal da NFS-e: página "Lista de Serviços Anexa à Lei Complementar nº 116" (`terceiros/Lista de Serviços…html`) | 335 códigos; sem NBS |

## Pendentes

- **`cclass_trib` mais recente**: a planilha de 03/10/2025 é a que está em `terceiros/`. Para atualizar, basta colocar a nova (`CST_cClassTrib_AAAA-MM-DD_*.xlsx`) e rodar o gerador com `--so cclass_trib`: ele usa a de data mais recente e grava a versão em `tabelas.csv`.
- **NBS dos serviços nacionais**: a página não traz a correlação cTribNac × NBS; `nbs` fica vazio.
- **`aliquotas_ibscbs` de 2027 em diante**: incluir quando as alíquotas de referência forem publicadas.
- **IBPT**: a tabela 26.2.D vence em 20/12/2026; depois disso o `vTotTrib` fica sem dado até a próxima importação.

## Conversões feitas pelo gerador

- Webservices: elemento do sped-nfe → serviço da DFe-Lib (`NfeAutorizacao` → `autorizacao`, `NfeRetAutorizacao` → `retorno_autorizacao`, `NfeConsultaQR` → `url_qr_code` etc.); `SVCAN`/`SVCRS` → `SVC-AN`/`SVC-RS`. Ficam de fora `CscNFCe`, `NfeConsultaDest`, `NfeDownloadNF` e o `RecepcaoEPEC` antigo do AN (o EPEC da NF-e usa o `RecepcaoEvento` do AN). QR Code e URL de consulta da NFC-e ficam **por UF** (órgão = sigla), também nas UFs atendidas pela SVRS.
- NFS-e: base da API da Sefin Nacional (`https://sefin.nfse.gov.br/SefinNacional`; homologação = produção restrita).
- cClassTrib:
  - `descricao` = "Nome cClassTrib"; `descricao_completa` = "Descrição cClassTrib" (com o artigo da LC 214/2025).
  - `tipo_aliquota`: "Padrão" → `padrao`, "Fixa" → `fixa`, "Sem alíquota" → `sem_aliquota`, "Uniforme setorial" → `uniforme_setorial`, "Uniforme nacional (referência)" → `uniforme_nacional`.
  - `indicadores`: `ind_gTribRegular` → `tributacao_regular`, `ind_gCredPresOper` → `credito_presumido`, `ind_gEstornoCred` → `estorno_credito`; `monofasia` = qualquer `ind_gMono*` (Padrao, Reten, Ret, Dif). Célula vazia conta como 0 (820006 e 830001).
  - `documentos`: `indNFe`, `indNFCe` e `indNFSe` iguais a 1. Os outros documentos da planilha (CT-e, BP-e, NF3e, NFCom…) ficam de fora; 53 códigos não valem em NF-e nem NFC-e, e a DFe-Lib os recusa nesses modelos (A19).
  - **Correções da planilha oficial:** o código `5100002` (7 dígitos) vira `510002`; os redutores sociais 210001, 210002 e 210003 têm `x` nas colunas de documento e ficam com `[]`; esses três e o 510002 não têm `dIniVig` e recebem 2026-01-01, o início de todas as outras linhas.
  - A aba `CST` (indicadores por CST, como gRed e gDif) não é importada: nem a Lib nem a API usam esses dados.
- Serviços nacionais: cada célula `NNNNNN - descrição` da tabela da página vira uma linha; `item_lc116` = os 4 primeiros dígitos como `NN.NN`, exceto o grupo 99 (990101, serviço sem incidência de ISSQN e ICMS), que não é item da LC 116.
