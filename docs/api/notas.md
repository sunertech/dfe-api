# Notas fiscais

Emitir sem registrar venda, consultar, corrigir e cancelar. As notas feitas pelas [vendas](vendas.md) também aparecem aqui.

## NFC-e avulsa

### POST /v1/nfce

Para o PDV que tem o próprio cadastro de produtos.

```http
POST /v1/nfce
Idempotency-Key: pedido-778

{
  "caixa_id": 1,
  "itens": [
    {
      "codigo": "55",
      "descricao": "Refrigerante 2 litros",
      "ncm": "22021000",
      "unidade": "UN",
      "perfil_tributario_id": 1,
      "quantidade": "1",
      "preco_unitario": "14.00"
    }
  ],
  "pagamentos": [{ "codigo_sefaz": "17", "valor": "14.00" }]
}
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `caixa_id` | inteiro | não | Define a série e a largura do cupom |
| `emitente_id` | inteiro | não | O do caixa, ou o único ativo |
| `serie` | inteiro | não | A do caixa, ou a primeira ativa |
| `itens` | lista | sim | Ver abaixo |
| `pagamentos` | lista | sim | `valor` e `forma_pagamento_id` **ou** `codigo_sefaz`; opcionais: `descricao` (obrigatória no código `99`) e `cartao` |
| `consumidor` | objeto | não | `{documento?, nome?, email?}` |
| `cliente_id` | inteiro | não | |
| `desconto`, `acrescimo` | texto | não | Da nota inteira |
| `presenca` | texto | não | `presencial` (padrão), `entrega`, `internet`, `teleatendimento`, `fora_estabelecimento` ou `outros` |
| `informacoes` | texto | não | Informações complementares |
| `cupom`, `colunas`, `colunas_condensado` | | não | Como na [venda](vendas.md) |

Cada item é um produto cadastrado (`produto_id` ou `produto_codigo`) **ou** os dados dele:

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `codigo`, `descricao`, `ncm`, `unidade` | texto | sem produto cadastrado | |
| `perfil_tributario_id` | inteiro | sem produto cadastrado | Ou `tributacao`, com os impostos explícitos |
| `preco_unitario` | texto | sem produto cadastrado | |
| `quantidade` | texto | não | `"1"` |
| `cfop` | inteiro | não | O do perfil |
| `gtin`, `cest`, `informacoes` | texto | não | |
| `origem` | inteiro | não | `0` |
| `desconto`, `acrescimo` | texto | não | |

Resposta: `nota` e `cupom`, como na venda.

## NF-e

### POST /v1/nfe

Venda para empresa, devolução e outras operações. O destinatário é um cliente cadastrado com endereço, ou vem no pedido.

```http
POST /v1/nfe
Idempotency-Key: pedido-779

{
  "cliente_id": 1,
  "itens": [{ "produto_id": 1, "quantidade": "2" }],
  "pagamentos": [{ "forma_pagamento_id": 3, "valor": "25.00" }]
}
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `cliente_id` ou `destinatario` | inteiro ou objeto | um dos dois | `destinatario`: `{documento, nome, indicador_ie?, ie?, im?, suframa?, email?, telefone?, endereco}`; `endereco` como no [cliente](cadastros.md) |
| `endereco_id` | inteiro | não | Endereço do cliente. O principal |
| `itens` | lista | sim | Como na NFC-e |
| `pagamentos` | lista | não | Sem nenhum: "sem pagamento" |
| `natureza` | texto | não | `VENDA` |
| `operacao` | texto | não | `saida` (padrão) ou `entrada` |
| `finalidade` | texto | não | `normal` (padrão), `devolucao`, `complementar` ou `ajuste` |
| `referencias` | lista | devolução | Chaves das notas originais |
| `consumidor_final` | booleano | não | `true` se o destinatário não é contribuinte do ICMS |
| `desconto`, `acrescimo`, `frete`, `seguro` | texto | não | Rateados nos itens |
| `presenca`, `informacoes`, `serie`, `caixa_id`, `emitente_id` | | não | Como na NFC-e |
| `informacoes_fisco` | texto | não | |
| `data_saida` | texto | não | |
| `transporte`, `cobranca`, `retirada`, `entrega`, `intermediador` | objeto | não | |

Resposta `201`: `nota`. O PDF sai em `GET /v1/notas/{id}/danfe`.

**Devolução:** `"finalidade": "devolucao"`, a chave original em `referencias` e, em cada item, o `cfop` e a tributação da devolução.

## NFS-e

### POST /v1/nfse

Nota de serviço do Padrão Nacional. A série é criada com `"modelo": "nfse"`.

```http
POST /v1/nfse
Idempotency-Key: pedido-780

{
  "servico_id": 1,
  "valor": "150.00",
  "tomador": { "documento": "529.982.247-25", "nome": "Fulano de Tal" }
}
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `servico_id` | inteiro | sim | Serviço cadastrado |
| `cliente_id` ou `tomador` | inteiro ou objeto | não | `tomador`: `{documento, nome, im?, email?, telefone?, endereco?}`. O `endereco` precisa de `cep` |
| `valor`, `descricao`, `iss_aliquota`, `iss_retido` | | não | Os do serviço |
| `competencia` | texto | não | Hoje (`2026-12-09`) |
| `municipio_prestacao` | inteiro | não | Código do IBGE. O do emitente |
| `desconto_incondicionado`, `desconto_condicionado` | texto | não | |
| `tributacao_iss` | inteiro | não | `1`, tributável |
| `regime_especial` | inteiro | não | `0`, nenhum |
| `substituicao` | objeto | não | `{chave, motivo, descricao?}` da nota que esta substitui |
| `informacoes`, `serie`, `emitente_id` | | não | |

Resposta `201`: `nota`. A chave tem 50 dígitos, e o número da NFS-e vem em `motivo`. Ainda não há PDF nem contingência para a NFS-e.

## Consultar

| Rota | O que devolve |
|---|---|
| `GET /v1/notas` | Lista. Filtros: `modelo`, `situacao`, `serie`, `numero`, `venda_id`, `emitente_id`, `documento`, `de`, `ate` |
| `GET /v1/notas/{id}` | A nota |
| `GET /v1/notas/chave/{chave}` | A nota da chave |
| `GET /v1/notas/pendentes` | O que falta resolver: `contingencia`, `incertas`, `em_andamento`, `rejeitadas` |
| `GET /v1/notas/{id}/xml` | XML. `?tipo=autorizado` (padrão), `assinado` ou `retorno` |
| `GET /v1/notas/{id}/cupom` | Cupom da NFC-e. `?formato=linhas`, `dados` ou `pdf` |
| `GET /v1/notas/{id}/danfe` | PDF A4 da NF-e |
| `GET /v1/notas/{id}/historico` | Mudanças de situação |
| `GET /v1/notas/{id}/eventos` | Cancelamento e cartas de correção |
| `GET /v1/notas/{id}/payload` | Os dados usados na nota. É a base das `correcoes` |
| `POST /v1/notas/{id}/consultar` | Pergunta à SEFAZ e acerta a situação → `{nota, sefaz: {situacao, cstat, motivo}}` |

## Corrigir uma nota rejeitada

### POST /v1/notas/{id}/reemitir

Reenvia com o mesmo número. Duas formas:

```json
{ "remontar": true }
```

Refaz a nota a partir da venda, com o cadastro de hoje. É o caminho quando o erro estava no produto ou no cliente: corrija o cadastro e remonte.

```json
{ "correcoes": { "destinatario": { "nome": "Nome Certo LTDA" } } }
```

Muda só os campos informados, sobre o `GET /v1/notas/{id}/payload`.

Responde como a emissão.

### POST /v1/notas/{id}/descartar

Abandona a nota que nunca foi autorizada, libera a venda para outra e inutiliza o número.

### POST /v1/notas/{id}/transmitir

Tenta transmitir agora uma nota `assinada` ou em `contingencia`.

## Cancelar

### POST /v1/notas/{id}/cancelar

```http
POST /v1/notas/1/cancelar

{ "justificativa": "Cliente desistiu da compra" }
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `justificativa` | texto | sim | De 15 a 255 caracteres |
| `codigo` | inteiro | não | Só NFS-e: `1` erro na emissão, `2` serviço não prestado, `9` outros (padrão) |

Resposta `200`:

```json
{
  "nota": { "id": 1, "situacao": "cancelada" },
  "evento": { "id": 1, "tipo": "110111", "situacao": "registrado", "protocolo": "141260000000002" }
}
```

| Status | Motivo |
|---|---|
| `202` | A nota ainda não foi transmitida: será transmitida e cancelada em seguida |
| `409` | Fora do prazo (padrão: 30 minutos na NFC-e, 24 horas na NF-e) ou situação que não permite |
| `422` | A SEFAZ recusou |
| `503` | A SEFAZ não respondeu. Pode repetir |

Fora do prazo, o caminho é emitir uma NF-e de devolução.

### POST /v1/notas/{id}/cancelar-substituicao

NFC-e trocada por outra já autorizada: `{"chave_substituta": "…", "justificativa": "…"}`. A API faz isso sozinha quando emite em contingência; raramente é preciso chamar.

## Carta de correção

### POST /v1/notas/{id}/carta-correcao

Só NF-e: `{"texto": "…"}`, de 15 a 1000 caracteres. Não corrige valores, impostos nem destinatário. Até 20 por nota.

## Inutilizar números

### POST /v1/inutilizacoes

Para números pulados. Os das notas descartadas são inutilizados sozinhos.

```http
POST /v1/inutilizacoes

{
  "modelo": "nfce",
  "serie": 1,
  "numero_inicial": 50,
  "numero_final": 52,
  "justificativa": "Numeração pulada por engano"
}
```

Todos obrigatórios; `emitente_id`, opcional. Resposta `201` homologada, `202` sem resposta (a API tenta de novo) ou `422` recusada. `409` se algum número tem nota válida.

Consultas: `GET /v1/inutilizacoes`, `GET /v1/inutilizacoes/{id}`, `GET /v1/inutilizacoes/{id}/xml`.

## Eventos

`GET /v1/eventos` (filtros `tipo`, `situacao`, `de`, `ate`), `GET /v1/eventos/{id}` e `GET /v1/eventos/{id}/xml`. Tipos: `110111` cancelamento, `110112` cancelamento por substituição, `110110` carta de correção, `101101` cancelamento de NFS-e.
