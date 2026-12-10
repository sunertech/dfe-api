# DFe-API — Endpoints (desenho)

> Para integrar um sistema, use [`docs/api/`](api/inicio.md): só o que está implementado, com exemplos conferidos. Este arquivo é o desenho original e inclui rotas que ficaram fora do v1.

> Parte do [plano da API](plano.md). Tabelas em [`banco.md`](banco.md).

---

## 1. Convenções

| Item | Regra |
|---|---|
| Base | `http://127.0.0.1:{DFE_PORTA}/v1` |
| Autenticação | `Authorization: Bearer <DFE_TOKEN>` em **todas** as rotas, exceto `GET /v1/saude` → sem token ou token inválido: `401` |
| Formato | JSON UTF-8; nomes de campos em `snake_case` português |
| Decimais | **string** (`"12.50"`, `"1.235"`), nunca número de ponto flutuante |
| Datas | RFC 3339 com offset do fuso configurado na resposta; aceita qualquer offset na entrada |
| Paginação | `?pagina=1&por_pagina=50` (máx. 500) → `{ "dados": [...], "pagina": 1, "por_pagina": 50, "total": 1234 }` |
| Filtros de período | `?de=2026-12-01&ate=2026-12-31` |
| Idempotência | header `Idempotency-Key` (UUID) nas rotas marcadas **[I]**: mesma chave + mesmo corpo devolve a resposta gravada; mesma chave + corpo diferente → `409`; ainda processando → `409` + `Retry-After` |
| Segredos | campos **somente escrita** (senha, CSC, CSRT, `.pfx`): nunca aparecem em respostas |
| Erros | `application/problem+json` (RFC 9457), ver §15 |

---

## 2. Sistema

| Método | Rota | Descrição |
|---|---|---|
| GET | `/v1/saude` | **Público.** `{"status":"ok"}`. Só liveness, sem dados |
| GET | `/v1/sistema` | Versão, `iniciado_em`, `uptime_s`, `host_loopback`, `banco: {versao_migracao, banco_inicial: {gerado_em, versao_api, migracao} \| null}` (F1) e `cache` do `Provedor`: `{entradas, bytes, limite_bytes, acertos, faltas}` (F2). Também `emitentes` (ambiente e validade do certificado ativo), `contingencias_abertas`, `alertas_abertos` e `notas_pendentes` |
| GET | `/v1/configuracoes` | Configurações de negócio (segredos omitidos) |
| PATCH | `/v1/configuracoes` | Altera chaves (`timeout_nfce_ms`, `contingencia_automatica`, `prazo_contingencia_h`, `responsavel_tecnico`…) sem reiniciar; `null` volta ao padrão. `responsavel_tecnico_csrt` é somente escrita (o GET mostra `responsavel_tecnico_csrt_configurado`). Lista e padrões em [`banco.md`](banco.md) §8 |
| GET | `/v1/alertas` | `?resolvidos=false&severidade=critico&tipo=`. Tipos: `rejeicao_contingencia`, `numero_duplicado`, `falha_xsd`, `protocolo_divergente`, `prazo_contingencia`, `nota_incerta`, `substituicao_recusada`, `inutilizacao_recusada`, `cancelamento_recusado`, `tarefa_falhou`, `xml_danificado`, `certificado_vencendo`, `lacuna_numeracao`, `ncm_invalido` |
| POST | `/v1/alertas/{id}/resolver` | Marca como resolvido |
| POST | `/v1/backups` | Gera backup agora (`VACUUM INTO`) → `201` `{nome, bytes, criado_em}`. Mantém os últimos `backup.manter` |
| GET | `/v1/backups` | Lista backups |
| GET | `/v1/backups/{nome}` | Download do arquivo |
| GET | `/v1/notificacoes` | SSE (`text/event-stream`): `nota.<situação>` (`nota.autorizada`, `nota.rejeitada`, `nota.contingencia`, `nota.incerta`…), `contingencia.aberta`, `contingencia.encerrada`, `alerta.criado`; `data` é o JSON do recurso. `perdidas` (`{quantidade}`) avisa o cliente lento de que perdeu algumas. Exige o token no cabeçalho, então use `fetch` com leitura do stream, não `EventSource` |

## 3. SEFAZ e contingência

| Método | Rota | Descrição |
|---|---|---|
| GET | `/v1/sefaz/status` | Último status conhecido por órgão/modelo/ambiente (`sefaz_status`) |
| POST | `/v1/sefaz/status/consultar` | `{emitente_id?, modelo}`: força a consulta (30 s de intervalo mínimo; `429` com `Retry-After` se cedo demais) |
| GET | `/v1/sefaz/cadastro` | `?uf=&documento=`: consulta cadastro de contribuinte (NF-e, opcional) |
| GET | `/v1/contingencias` | Histórico; `?abertas=true` |
| POST | `/v1/contingencias` | Entrada manual: `{emitente_id?, modelo, tipo?: "offline"\|"svc_an"\|"svc_rs", motivo}` (15 a 256 caracteres; vai no `xJust`). Sem `tipo`: `offline` na NFC-e, o SVC da UF na NF-e. `409` se já há uma aberta no modelo. Só sai com `/encerrar` (a automática sai sozinha quando a SEFAZ volta) |
| POST | `/v1/contingencias/{id}/encerrar` | Encerra; o sincronizador passa a transmitir as pendentes |

## 4. Emitentes, certificados e séries

| Método | Rota | Descrição |
|---|---|---|
| GET | `/v1/emitentes` | Lista |
| POST | `/v1/emitentes` | Cria (documento, IE, regime, endereço, ambiente). `municipio` é o nome, sem diferenciar acento, caixa, hífen ou apóstrofo; a UF é a do campo `uf` (opcional) ou a do CEP. A resposta traz `municipio`, `uf` e `municipio_codigo` (só de leitura). Vale também para os endereços de cliente, do destinatário e do tomador, em que o CEP é opcional: sem CEP e sem `uf`, o nome vale se só existir numa UF |
| GET | `/v1/emitentes/{id}` | Detalhe (sem segredos; `csc_configurado: true/false`) |
| PATCH | `/v1/emitentes/{id}` | Altera (trocar ambiente invalida o `Contexto` em memória) |
| PUT | `/v1/emitentes/{id}/csc` | `{ambiente, id, csc}` (somente escrita) → `204` |
| GET | `/v1/emitentes/{id}/certificados` | Histórico: titular, validade, ativo |
| POST | `/v1/emitentes/{id}/certificados` | `multipart`: `arquivo` (.pfx) + `senha`. Valida senha, titular = emitente e validade; ativa (`?ativar=true`, padrão) |
| POST | `/v1/certificados/{id}/ativar` | Troca o certificado ativo |
| DELETE | `/v1/certificados/{id}` | Remove um inativo (`409` se ativo) |
| GET | `/v1/emitentes/{id}/series` | Séries por modelo/ambiente |
| POST | `/v1/emitentes/{id}/series` | `{modelo, ambiente, serie, proximo_numero}` |
| PATCH | `/v1/series/{id}` | Ajusta `proximo_numero` (**nunca** para número já usado) ou desativa |
| GET | `/v1/series/{id}/lacunas` | Números a resolver: `[{numero_inicial, numero_final, situacao, nota_id}]`, `situacao` ∈ `sem_nota` (pulado), `rejeitada`, `descartada` |
| GET | `/v1/emitentes/{id}/autorizados-xml` | Lista `autXML` |
| PUT | `/v1/emitentes/{id}/autorizados-xml` | Substitui a lista |

## 5. Caixas (PDVs)

| Método | Rota | Descrição |
|---|---|---|
| GET / POST | `/v1/caixas` | Lista / cria (`emitente_id?` = o único ativo, `serie_nfce_id`, `serie_nfe_id`, `cupom_colunas`, `cupom_colunas_condensado`) |
| GET / PATCH / DELETE | `/v1/caixas/{id}` | Detalhe / altera / desativa |

Não há rotas de impressora: a API não imprime e não gera ESC/POS. Cada PDV traduz as **linhas formatadas** do cupom (§9) para a sua impressora; o caixa só guarda a largura (colunas) usada para compor as linhas.

## 6. Cadastros

CRUD padrão para cada recurso: `GET /v1/{recurso}?busca=&arquivados=&pagina=`, `POST /v1/{recurso}`, `GET|PATCH|DELETE /v1/{recurso}/{id}`.

- `busca` ignora acento e caixa; todas as palavras precisam aparecer.
- `PATCH` é um *merge patch* (RFC 7396): só o que veio muda, `null` limpa o campo, e o resultado passa pela mesma validação da criação. Campo desconhecido → `400`.
- `DELETE` remove; com referência (venda/nota), **arquiva** (clientes, produtos, perfis, serviços) ou **desativa** (caixas, formas de pagamento), e a unidade em uso dá `409`. Resposta: `{"situacao": "removido" | "arquivado" | "desativado"}`. Alterar um arquivado o traz de volta.

| Recurso | Rotas extras |
|---|---|
| `/v1/clientes` | `GET /v1/clientes/documento/{documento}`; endereços: `GET|POST /v1/clientes/{id}/enderecos`, `PATCH|DELETE /v1/clientes/{id}/enderecos/{endereco_id}` |
| `/v1/produtos` | `GET /v1/produtos/codigo/{codigo}` (código interno **ou** GTIN, para leitor de código de barras); `POST /v1/produtos/importar` (CSV, opcional, ainda não feito). `ncm` precisa existir e estar vigente em `ncms` (`400` com o campo) |
| `/v1/unidades` | — |
| `/v1/formas-pagamento` | — |
| `/v1/perfis-tributarios` | `POST /v1/perfis-tributarios/{id}/simular`: `{valor, quantidade?, uf_destino?, data?, emitente_id?, ncm?, origem?}` → `{cfop, icms_codigo, item, totais}` calculados pela Lib (ICMS, PIS/COFINS, **IBS/CBS**, aproximados), para conferência do contador. Códigos e alíquotas do perfil são conferidos no cadastro |
| `/v1/servicos` | (NFS-e) |

## 7. Tabelas de referência

| Método | Rota | Descrição |
|---|---|---|
| GET | `/v1/tabelas` | Lista das 10 tabelas de referência: `tabela`, `versao` (`null` = nunca importada), `fonte`, `registros`, `importado_em` (UTC) |
| POST | `/v1/tabelas/{tabela}/importar` | `multipart`: um ou mais `arquivo` e, opcionais, `versao`, `fonte` e `uf`. `tabela` ∈ `ufs`, `municipios`, `paises`, `cfops`, `ncms` (JSON oficial do Siscomex), `webservices`, `ibpt` (CSV oficial, um por UF; UF pelo nome `TabelaIBPTax{UF}…` ou pelo campo `uf`), `cclass_trib`, `aliquotas_ibscbs`, `servicos_nacionais`; formatos em `dados/ORIGEM.md`. Limite de 128 MB. Transacional (no IBPT, só as UFs enviadas); limpa o cache do `Provedor`. Resposta: `{tabela, versao, fonte, importados, registros}`. `400` com `erros[].campo` = `arquivo:linha`; `404` tabela desconhecida; `409` código em uso que sumiria |
| POST | `/v1/tabelas/atualizar` | `multipart`: `arquivo` = banco de referência (`.db`, gerado por `preparar-banco`). Limite de 512 MB. Troca só as tabelas com versão diferente, numa transação; limpa o cache. Resposta: lista `{tabela, versao_anterior, versao, registros}` (vazia = nada a fazer). `400` pacote danificado ou de versão mais nova do binário; `409` código em uso que sumiria |
| GET | `/v1/ufs` | Como as demais listas abaixo, paginada (§1) |
| GET | `/v1/municipios` | `?uf=SP&busca=campinas` (para autocompletar: os cadastros recebem o nome) |
| GET | `/v1/paises` | `?busca=` |
| GET | `/v1/cfops` | `?busca=` |
| GET | `/v1/ncms` | `?busca=&data=`: busca em `ncms` (código ou descrição completa, sem acento); só NCMs vigentes na data (padrão: hoje) |
| GET | `/v1/ncms/{codigo}` | Código, descrição, descrição completa, vigência e ato. `404` se não existe |
| GET | `/v1/ibpt/{ncm}` | `?uf=&ex=` (`uf` obrigatória). `404` sem linha |
| GET | `/v1/cclass-trib` | `?cst=&documento=nfce&data=&busca=` (só as vigentes na data; padrão: hoje) |
| GET | `/v1/aliquotas-ibscbs` | `?municipio=3509502&data=2026-12-09` → `{cbs, ibs_uf, ibs_mun}` vigentes |
| GET | `/v1/webservices` | `?orgao=&modelo=&ambiente=` |
| GET | `/v1/servicos-nacionais` | `?busca=` |

## 8. Vendas

| Método | Rota | Descrição |
|---|---|---|
| GET | `/v1/vendas` | `?estado=&caixa_id=&de=&ate=` |
| POST | `/v1/vendas` **[I]** | Cria venda (itens e pagamentos opcionais). Com `finalizar: true` faz tudo em uma chamada: finaliza, emite e devolve o cupom em linhas formatadas. `400` não deixa venda nem consome número. `referencia_externa` repetida devolve a nota já emitida |
| GET | `/v1/vendas/{id}` | Inclui itens, pagamentos e notas vinculadas |
| PATCH | `/v1/vendas/{id}` | Cliente/consumidor, observação, desconto/acréscimo (só `aberta`) |
| POST | `/v1/vendas/{id}/itens` | Adiciona item (comanda incremental) |
| PATCH | `/v1/vendas/{id}/itens/{item_id}` | Quantidade/desconto (só `aberta`) |
| DELETE | `/v1/vendas/{id}/itens/{item_id}` | Cancela o item (marca `cancelado`) |
| POST | `/v1/vendas/{id}/pagamentos` | Adiciona pagamento |
| DELETE | `/v1/vendas/{id}/pagamentos/{pagamento_id}` | Estorna pagamento (só `aberta`) |
| POST | `/v1/vendas/{id}/finalizar` **[I]** | `{emitir: "nfce"\|"nfe"\|"nenhum", cupom: "linhas"\|"dados"\|"nenhum", colunas?, colunas_condensado?, destinatario?, endereco_id?}` → venda + nota (+ cupom na NFC-e). Na NF-e o destinatário é o cliente da venda (no endereço principal ou no `endereco_id`) ou o `destinatario` (§14.4). `409` se a venda já tem nota que vale (rejeitada: `/reemitir` ou `/descartar`). Venda fechada com `nenhum` pode ser documentada depois |
| POST | `/v1/vendas/{id}/cancelar` **[I]** | `{motivo}`: cancela a venda; nota autorizada → evento 110111 (`200`); nota ainda sem resposta da SEFAZ → tarefas transmitir → cancelar (`202`); nota rejeitada → descartada. Com nota, o `motivo` vai no evento (15 a 255 caracteres). Se a SEFAZ recusar (`422`), a venda fica como está |
| GET | `/v1/vendas/{id}/comprovante` | Comprovante **não fiscal** (pré-conta/conferência): `?formato=linhas` (padrão, mesmo contrato de linhas do cupom) \| `pdf`; `colunas` do caixa ou da query |

## 9. Documentos fiscais (notas)

| Método | Rota | Descrição |
|---|---|---|
| POST | `/v1/nfce` **[I]** | Emissão **avulsa** de NFC-e (payload completo, sem venda prévia); devolve `nota` + `cupom` (linhas formatadas) |
| POST | `/v1/nfe` **[I]** | Emissão **avulsa** de NF-e, inclusive devolução (§14.4) → `201` autorizada, `202` sem resposta ou lote em processamento, `422` recusada |
| POST | `/v1/nfse` **[I]** | Emissão de NFS-e Nacional (§14.5) → `201` autorizada, `202` sem resposta da Sefin, `422` recusada |
| GET | `/v1/notas` | `?modelo=&situacao=&serie=&numero=&venda_id=&de=&ate=&documento=` |
| GET | `/v1/notas/{id}` | Detalhe + situação + protocolo + QR |
| GET | `/v1/notas/chave/{chave}` | Busca por chave de acesso |
| GET | `/v1/notas/pendentes` | O que falta resolver: `contingencia` (com `prazo_ate` e `segundos_restantes`), `incertas`, `em_andamento` e `rejeitadas` |
| GET | `/v1/notas/{id}/xml` | `?tipo=autorizado` (padrão: `procNFe` ou a NFS-e) \| `assinado` (na NFS-e, a DPS) \| `retorno` → `application/xml` |
| GET | `/v1/notas/{id}/cupom` | **NFC-e** ([contrato da Lib](../../DFe-Lib/docs/interfaces.md), §7), gerado do XML salvo. `?formato=linhas` (padrão, reimpressão; `&colunas=&colunas_condensado=` sobrescrevem as do caixa) \| `dados` \| `pdf` (80 mm, via do consumidor, para e-mail). `409` para outros modelos |
| GET | `/v1/notas/{id}/danfe` | **NF-e:** DANFE A4 em PDF. `409` para NFC-e (use `/cupom`) e, por enquanto, para NFS-e (decisão A22) |
| GET | `/v1/notas/{id}/historico` | Transições de estado |
| GET | `/v1/notas/{id}/payload` | *Snapshot* da nota (entidade `Nota` da Lib, ou `Dps` na NFS-e): é sobre ele que se aplicam as `correcoes` do `/reemitir` |
| GET | `/v1/notas/{id}/eventos` | Eventos fiscais da nota |
| POST | `/v1/notas/{id}/enviar-email` | *(fora do v1)* `{para}` com XML + PDF (cupom 80 mm na NFC-e, DANFE A4 na NF-e) |
| POST | `/v1/notas/{id}/transmitir` | Transmite agora (`criada`, `assinada` ou `contingencia`), mesmo com contingência aberta → `200` autorizada, `202` ainda sem resposta, `422` recusada |
| POST | `/v1/notas/{id}/consultar` | Consulta na SEFAZ e acerta a situação local → `{nota, sefaz: {situacao, cstat, motivo}}`, `situacao` ∈ `autorizada`, `cancelada`, `denegada`, `inexistente`, `outra` |
| POST | `/v1/notas/{id}/reemitir` **[I]** | Nota `rejeitada`: `{correcoes?, remontar?}` e reenvia com **o mesmo número**. `correcoes` é um *merge patch* sobre o `/payload` (modelo, série, número, código e emissão não mudam); `remontar: true` refaz a nota a partir da venda, com o cadastro de hoje. Aceita as opções do cupom e responde como a emissão. Correção inválida → `400`, sem mudar a nota |
| POST | `/v1/notas/{id}/descartar` | Nota `rejeitada`/`criada`/`assinada`, nunca autorizada: abandona, libera a venda para outra nota e agenda inutilização do número |
| POST | `/v1/notas/{id}/cancelar` **[I]** | `{justificativa}` (15–255 caracteres): evento 110111 → `200`; na NFS-e, evento 101101, com `codigo` = 1 (erro na emissão), 2 (serviço não prestado) ou 9 (outros, o padrão); `202` com as tarefas, se a nota ainda não foi autorizada; `409` fora do prazo (`prazo_cancelamento_*`); `422` recusado pela SEFAZ; `503` sem resposta (pode repetir) |
| POST | `/v1/notas/{id}/cancelar-substituicao` **[I]** | NFC-e: `{chave_substituta, justificativa}`: evento 110112 (normalmente automático pelo reconciliador) |
| POST | `/v1/notas/{id}/carta-correcao` **[I]** | NF-e: `{texto}` (15 a 1.000 caracteres): evento 110110 (sequência automática, até 20) → `{evento}` |
| POST | `/v1/notas/{id}/eventos` **[I]** | NF-e: evento RTC genérico `{tipo, dados}`. *(Fora do v1: entra conforme a Lib for suportando cada evento)* |

**Nota fiscal nunca tem `DELETE`.**

## 10. Inutilizações

| Método | Rota | Descrição |
|---|---|---|
| GET | `/v1/inutilizacoes` | `?situacao=&de=&ate=` |
| POST | `/v1/inutilizacoes` **[I]** | `{emitente_id?, modelo, serie, numero_inicial, numero_final, justificativa}` (até 10.000 números) → `201` homologada, `202` sem resposta (a fila tenta de novo), `422` recusada. `409` se a faixa contém nota que não seja rejeitada ou descartada. Se a faixa inclui o próximo número da série, ela avança |
| GET | `/v1/inutilizacoes/{id}` | |
| GET | `/v1/inutilizacoes/{id}/xml` | XML processado |

## 11. Eventos fiscais

| Método | Rota | Descrição |
|---|---|---|
| GET | `/v1/eventos` | `?tipo=110111&situacao=&de=&ate=` |
| GET | `/v1/eventos/{id}` | |
| GET | `/v1/eventos/{id}/xml` | `procEventoNFe` |

## 12. Fila e sincronização

| Método | Rota | Descrição |
|---|---|---|
| GET | `/v1/tarefas` | `?estado=pendente&tipo=&nota_id=` |
| GET | `/v1/tarefas/{id}` | |
| POST | `/v1/tarefas/{id}/reexecutar` | Zera o backoff e agenda agora |
| POST | `/v1/tarefas/{id}/cancelar` | Cancela a tarefa (não desfaz efeitos já ocorridos) |
| POST | `/v1/sincronizar` | Dispara agora um ciclo do sincronizador + reconciliador → `202` |

## 13. Exportação e relatórios

| Método | Rota | Descrição |
|---|---|---|
| GET | `/v1/exportacoes/xml` | `?de=&ate=&modelo=&emitente_id=` (`de` e `ate` obrigatórios) → **ZIP** com XMLs autorizados, eventos e inutilizações (para o contador), em pastas por CNPJ. O `leia-me.txt` traz as quantidades e as notas do período que ainda não foram autorizadas |
| GET | `/v1/relatorios/resumo` | `?de=&ate=&emitente_id=`: quantidade e valor por situação/modelo; contingências do período |
| GET | `/v1/relatorios/faturamento` | `?de=&ate=&emitente_id=&agrupar=dia\|mes\|forma_pagamento\|produto\|caixa`: notas de venda autorizadas ou em contingência (venda sem nota não entra; pagamento já sem o troco) |
| GET | `/v1/relatorios/tributos` | `?de=&ate=&emitente_id=&agrupar=cfop\|icms\|pis_cofins\|cclass_trib`: base e valores de ICMS, PIS/COFINS, **IBS (UF/Mun), CBS, IS** |

---

## 14. Exemplos dos fluxos principais

### 14.1 Venda com emissão em uma chamada

```http
POST /v1/vendas
Authorization: Bearer 3f9c…
Idempotency-Key: 6b1e2c8a-1d2f-4c51-9a77-1f0a5b7c9e10
Content-Type: application/json

{
  "caixa_id": 1,
  "referencia_externa": "COMANDA-000123",
  "consumidor": { "documento": "12345678909" },
  "itens": [
    { "produto_id": 10, "quantidade": "2", "preco_unitario": "12.50" },
    { "produto_codigo": "7891234567895", "quantidade": "1" }
  ],
  "pagamentos": [
    { "forma_pagamento_id": 1, "valor": "40.00" },
    { "forma_pagamento_id": 3, "valor": "10.00",
      "cartao": { "bandeira": "visa", "autorizacao": "123456", "credenciadora_cnpj": "01027058000191" } }
  ],
  "finalizar": true,
  "emitir": "nfce"
}
```

```http
201 Created
{
  "venda": { "id": 55, "estado": "finalizada", "total": "35.00", "pago": "50.00", "troco": "15.00" },
  "nota": {
    "id": 991, "modelo": "nfce", "serie": 1, "numero": 1234,
    "chave": "35261212345678000195650010000012341000012345",
    "situacao": "autorizada", "cstat": 100, "motivo": "Autorizado o uso da NF-e",
    "protocolo": "135260000012345", "data_autorizacao": "2026-12-09T10:15:03-03:00",
    "qrcode": "https://…?p=3526…|3|1", "url_consulta": "https://…",
    "valor_total": "35.00", "valor_tributos": "8.12", "valor_ibs": "0.04", "valor_cbs": "0.32"
  },
  "cupom": {
    "versao": "1",
    "colunas": 48,
    "colunas_condensado": 64,
    "vias": [
      {
        "via": "consumidor",
        "linhas": [
          { "tipo": "texto", "texto": "RESTAURANTE EXEMPLO LTDA", "alinhamento": "centro", "estilo": ["negrito"] },
          { "tipo": "separador", "caractere": "-" },
          { "tipo": "texto", "texto": "Valor total R$                             35,00", "alinhamento": "esquerda", "partes": [{ "texto": "Valor total R$" }, { "texto": "35,00", "alinhamento": "direita", "estilo": ["negrito"] }] },
          { "tipo": "qrcode", "conteudo": "https://…?p=3526…|3|1", "alinhamento": "centro", "correcao": "M" },
          { "tipo": "corte" }
        ]
      }
    ]
  }
}
```

- O `cupom` vem por padrão em **linhas formatadas** ([contrato da Lib](../../DFe-Lib/docs/interfaces.md), §7.3), na largura do caixa; acima está resumido (o exemplo completo está na Lib). O PDV percorre as linhas e traduz cada uma para a impressora.
- `"cupom": "dados"` devolve o JSON de dados (§7.2 da Lib); `"cupom": "nenhum"` omite (o PDV pode buscar depois em `GET /v1/notas/{id}/cupom`). `colunas`/`colunas_condensado` no corpo sobrescrevem as do caixa.
- Em contingência a resposta é a mesma, com `"situacao": "contingencia"`, `"contingencia": { "desde": "…", "motivo": "…", "prazo_ate": "…" }` e o cupom com "EMITIDA EM CONTINGÊNCIA", as vias exigidas e o QR off-line.

### 14.2 Emissão avulsa de NFC-e (sem cadastro de venda)

`POST /v1/nfce` aceita itens com `produto_id`/`produto_codigo` **ou** com dados completos (`codigo`, `descricao`, `ncm`, `cfop`, `unidade`, `perfil_tributario_id` ou `tributacao`, a entidade `Tributacao` da DFe-Lib), para PDVs que mantêm o próprio catálogo. A resposta tem `nota` e `cupom`, como no exemplo anterior.

### 14.3 Cancelamento

```http
POST /v1/notas/991/cancelar
Idempotency-Key: …
{ "justificativa": "Cliente desistiu da compra apos emissao" }
```

```http
200 OK
{ "nota": { "id": 991, "situacao": "cancelada" },
  "evento": { "id": 77, "tipo": "110111", "situacao": "registrado", "protocolo": "135260000099999" } }
```

Nota ainda em contingência → `202 Accepted` com `{ "tarefas": [ { "tipo": "transmitir" }, { "tipo": "cancelar" } ] }`.

### 14.4 NF-e

```http
POST /v1/nfe
{
  "cliente_id": 7,
  "itens": [ { "produto_id": 10, "quantidade": "2" } ],
  "pagamentos": [ { "forma_pagamento_id": 3, "valor": "25.00" } ]
}
```

| Campo | Padrão |
|---|---|
| `cliente_id` + `endereco_id?` **ou** `destinatario` | Obrigatório um dos dois. `destinatario`: `{documento, nome, indicador_ie?, ie?, im?, suframa?, email?, telefone?, endereco: {logradouro, numero, complemento?, bairro, municipio, uf?, cep?}}` |
| `itens` | Como na NFC-e avulsa (§14.2). O CFOP é o do perfil, interno ou interestadual conforme a UF de destino, ou o `cfop` do item |
| `pagamentos` | Como na NFC-e avulsa; nenhum = "sem pagamento" (90) |
| `natureza` | `VENDA` (`DEVOLUCAO` na devolução) |
| `operacao` | `saida` (ou `entrada`) |
| `finalidade` | `normal` (ou `devolucao`, `complementar`, `ajuste`, ou `{tipo, subtipo}` para as notas de crédito e débito) |
| `referencias` | Chaves das notas referenciadas (obrigatório na devolução) ou a entidade `Referencia` da DFe-Lib |
| `consumidor_final` | `true` se o destinatário não é contribuinte |
| `presenca` | `presencial`; `nao_se_aplica` se a finalidade não é normal |
| `desconto`, `acrescimo`, `frete`, `seguro` | `0`, rateados nos itens |
| `transporte`, `cobranca`, `retirada`, `entrega`, `intermediador` | Entidades da DFe-Lib |
| `data_saida`, `informacoes`, `informacoes_fisco`, `emitente_id`, `caixa_id`, `serie` | — |

### 14.5 NFS-e

```http
POST /v1/nfse
{
  "servico_id": 3,
  "valor": "150.00",
  "tomador": { "documento": "529.982.247-25", "nome": "Fulano de Tal" }
}
```

| Campo | Padrão |
|---|---|
| `servico_id` | Obrigatório. Dá o código de tributação, a descrição, o preço e o ISS |
| `cliente_id` + `endereco_id?` **ou** `tomador` | Nenhum: a nota sai sem tomador. `tomador`: `{documento, nome, im?, email?, telefone?, endereco?}`; o endereço, como na NF-e (§14.4), com `cep` obrigatório |
| `valor`, `descricao`, `iss_aliquota`, `iss_retido` | Os do cadastro do serviço |
| `competencia` | Hoje |
| `municipio_prestacao` | O do emitente |
| `desconto_incondicionado`, `desconto_condicionado` | `0` |
| `tributacao_iss` (`tribISSQN`) | `1`, operação tributável |
| `regime_especial` (`regEspTrib`) | `0`, nenhum |
| `substituicao` | `{chave, motivo, descricao?}` da nota que esta substitui |
| `deducao`, `federal`, `total_tributos`, `ibs_cbs` | Entidades da DFe-Lib |
| `informacoes`, `emitente_id`, `serie` | — |

A série é cadastrada com `modelo: "nfse"`. Tomador estrangeiro ainda não é atendido.

---

## 15. Erros e códigos HTTP

```json
{
  "type": "https://dfe-api.local/erros/validacao",
  "title": "Dados inválidos",
  "status": 400,
  "detail": "2 campos com problema",
  "erros": [
    { "campo": "itens[1].produto_codigo", "mensagem": "Produto não encontrado" },
    { "campo": "pagamentos", "mensagem": "Soma dos pagamentos (R$ 30,00) menor que o total (R$ 35,00)" }
  ]
}
```

| Código | Quando |
|---|---|
| `200` | Leitura/ação concluída |
| `201` | Recurso criado; emissão **autorizada** ou **em contingência** (campo `situacao` diz qual) |
| `202` | Aceito para processamento assíncrono (tarefas encadeadas, NF-e com recibo) |
| `400` | Payload inválido ou reprovado em `verificar` (regras de negócio/cadastro, inclusive NCM inexistente ou fora de vigência): nenhum número é reservado |
| `401` | Token ausente/inválido |
| `403` | `Host` não permitido |
| `404` | Recurso inexistente |
| `409` | Conflito: estado não permite a ação, `Idempotency-Key` reutilizada com outro corpo, faixa de inutilização com nota válida, certificado ativo |
| `422` | **Rejeição/denegação da SEFAZ** (`type …/rejeicao-sefaz`: `cstat`, `motivo`, `nota_id`) ou **falha no XSD** (`type …/validacao-xsd`: lista de erros do schema, `nota_id`). Nos dois casos a nota existe e pode ser corrigida via `/reemitir` ou descartada via `/descartar` |
| `408` | A requisição passou de 120 s. A emissão continua: repita com a mesma `Idempotency-Key` ou consulte a nota |
| `413` | Corpo maior que o limite da rota |
| `429` | Consulta de status antes do intervalo mínimo (proteção contra cStat 656) |
| `503` | Sem certificado válido / emitente não configurado / tabelas obrigatórias ausentes (o banco inicial já traz todas) |
