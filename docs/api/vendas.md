# Vendas e cupom

Há dois jeitos de vender. Os dois chegam na mesma nota.

| Jeito | Quando usar | Chamadas |
|---|---|---|
| De uma vez | O PDV só avisa no fim | `POST /v1/vendas` com `"finalizar": true` |
| Aos poucos | Comanda ou mesa aberta | `POST /v1/vendas`, depois itens e pagamentos, depois `/finalizar` |

Quem tem o próprio cadastro de produtos e não quer registrar a venda aqui usa a [emissão avulsa](notas.md).

## De uma vez

### POST /v1/vendas

```http
POST /v1/vendas
Idempotency-Key: comanda-123-1

{
  "caixa_id": 1,
  "referencia_externa": "COMANDA-123",
  "consumidor": { "documento": "529.982.247-25" },
  "itens": [
    { "produto_id": 1, "quantidade": "2" },
    { "produto_codigo": "20", "quantidade": "0.350" }
  ],
  "pagamentos": [
    { "forma_pagamento_id": 1, "valor": "20.00" },
    { "forma_pagamento_id": 2, "valor": "30.00", "cartao": { "bandeira": "visa", "autorizacao": "123456" } }
  ],
  "finalizar": true,
  "emitir": "nfce"
}
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `caixa_id` | inteiro | sim | |
| `itens` | lista | para finalizar | Ver abaixo |
| `pagamentos` | lista | para finalizar | A soma precisa cobrir o total. O excesso vira troco |
| `finalizar` | booleano | não | `false`. Fecha a venda e emite nesta chamada |
| `emitir` | texto | não | `nfce` (padrão), `nfe` ou `nenhum` |
| `cupom` | texto | não | `linhas` (padrão), `dados` ou `nenhum` |
| `colunas`, `colunas_condensado` | inteiro | não | Largura do cupom, no lugar da do caixa |
| `referencia_externa` | texto | não | Número da comanda ou do pedido. Repetir devolve a nota já emitida |
| `consumidor` | objeto | não | `{documento?, nome?, email?}`: CPF na nota, sem cadastro |
| `cliente_id` | inteiro | não | Cliente cadastrado. Obrigatório na NF-e, se não houver `destinatario` |
| `desconto`, `acrescimo` | texto | não | Da venda inteira, rateados nos itens |
| `observacao` | texto | não | |
| `destinatario`, `endereco_id` | | não | Só com `"emitir": "nfe"`, ver [NF-e](notas.md) |

Cada item:

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `produto_id` ou `produto_codigo` | inteiro ou texto | um dos dois | `produto_codigo` aceita o código interno ou o de barras |
| `quantidade` | texto | não | `"1"` |
| `preco_unitario` | texto | não | O do cadastro |
| `desconto`, `acrescimo` | texto | não | Em reais |
| `observacao` | texto | não | |

Cada pagamento: `forma_pagamento_id` e `valor`, obrigatórios, e `cartao` (`{bandeira?, autorizacao?, credenciadora_cnpj?}`), para cartão e PIX.

Resposta `201`, com `nota`, `venda` e `cupom`:

```json
{
  "nota": {
    "id": 1, "venda_id": 1, "caixa_id": 1, "emitente_id": 1,
    "modelo": "nfce", "ambiente": "homologacao", "serie": 1, "numero": 1,
    "chave": "41261206157250000116650010000000011830847068",
    "situacao": "autorizada", "tipo_emissao": "normal",
    "cstat": 100, "motivo": "Autorizado o uso da NF-e", "protocolo": "141260000000001",
    "data_emissao": "2026-12-09T10:00:00-03:00", "data_autorizacao": "2026-12-09T10:00:01-03:00",
    "valor_total": "45.97", "valor_tributos": "0",
    "qrcode": "http://www.fazenda.pr.gov.br/nfce/qrcode?p=4126…",
    "url_consulta": "http://www.fazenda.pr.gov.br/nfce/consulta"
  },
  "venda": {
    "id": 1, "estado": "finalizada", "referencia_externa": "COMANDA-123",
    "subtotal": "45.97", "desconto": "0", "acrescimo": "0", "total": "45.97", "pago": "50", "troco": "4.03"
  },
  "cupom": { "versao": "1", "colunas": 48, "colunas_condensado": 64, "vias": [] }
}
```

Em contingência a resposta também é `201`, com `"situacao": "contingencia"` e mais este campo:

```json
{
  "contingencia": {
    "desde": "2026-12-09T10:00:00-03:00",
    "motivo": "Falha de comunicação com a SEFAZ: sem conexão",
    "prazo_ate": "2026-12-10T10:00:00-03:00"
  }
}
```

Com `"emitir": "nenhum"`, a resposta é `200` e traz só a `venda`.

Se os dados estiverem errados (`400`), nada fica gravado: nem a venda, nem o número.

## Aos poucos

| Rota | Corpo | O que faz |
|---|---|---|
| `POST /v1/vendas` | `{caixa_id}` | Abre a venda (`estado: "aberta"`) |
| `POST /v1/vendas/{id}/itens` | Um item | Acrescenta |
| `PATCH /v1/vendas/{id}/itens/{item_id}` | `{quantidade?, preco_unitario?, desconto?, acrescimo?, observacao?}` | Altera |
| `DELETE /v1/vendas/{id}/itens/{item_id}` | | Cancela o item |
| `POST /v1/vendas/{id}/pagamentos` | Um pagamento | Acrescenta |
| `DELETE /v1/vendas/{id}/pagamentos/{pagamento_id}` | | Estorna |
| `PATCH /v1/vendas/{id}` | `{cliente_id?, consumidor?, observacao?, desconto?, acrescimo?}` | Altera a venda |
| `GET /v1/vendas/{id}/comprovante` | | Conferência, **sem valor fiscal**, em linhas (`?formato=pdf` para PDF) |
| `POST /v1/vendas/{id}/finalizar` | `{emitir?, cupom?, colunas?, destinatario?, endereco_id?}` | Fecha e emite. Responde como a venda de uma vez |

Só a venda `aberta` aceita mudanças. Uma venda fechada com `"emitir": "nenhum"` pode ganhar a nota depois, com `/finalizar`.

## Consultar e cancelar

| Rota | O que faz |
|---|---|
| `GET /v1/vendas` | Filtros: `estado` (`aberta`, `finalizada`, `cancelada`), `caixa_id`, `de`, `ate`, `referencia_externa` |
| `GET /v1/vendas/{id}` | Com itens, pagamentos e notas |
| `POST /v1/vendas/{id}/cancelar` | `{"motivo": "…"}`. Cancela a venda e a nota. Com nota, o motivo tem de 15 a 255 caracteres e vai para a SEFAZ |

O cancelamento responde `200`; `202` se a nota ainda precisa ser transmitida antes; `422` se a SEFAZ recusar (a venda fica como estava).

## O cupom

Por padrão, a emissão devolve o cupom em **linhas prontas**. O PDV percorre `cupom.vias[].linhas[]` e manda cada uma para a impressora:

```json
{
  "versao": "1", "colunas": 48, "colunas_condensado": 64,
  "vias": [{
    "via": "consumidor",
    "linhas": [
      { "tipo": "texto", "texto": "Restaurante de Teste LTDA", "alinhamento": "centro", "estilo": ["negrito"] },
      { "tipo": "separador", "caractere": "-" },
      { "tipo": "texto", "texto": "Total R$                                   25,00", "alinhamento": "esquerda" },
      { "tipo": "qrcode", "conteudo": "http://www.fazenda.pr.gov.br/nfce/qrcode?p=…", "alinhamento": "centro", "correcao": "M" },
      { "tipo": "corte" }
    ]
  }]
}
```

| `tipo` | O que fazer |
|---|---|
| `texto` | Imprimir `texto`, que já vem na largura certa. `alinhamento`: `esquerda`, `centro` ou `direita`. `estilo` (opcional): `negrito`, `italico`, `sublinhado`, `condensado`, `largura_dupla`, `altura_dupla`. Ignore `partes`, que repete o conteúdo separado |
| `separador` | Repetir `caractere` na largura toda |
| `qrcode` | Imprimir o QR Code de `conteudo` |
| `codigo_barras` | Imprimir o código de barras de `conteudo` |
| `branco` | Pular uma linha |
| `corte` | Cortar o papel |

Em contingência podem vir duas vias: imprima as duas.

**Reimprimir:** `GET /v1/notas/{id}/cupom`. `?formato=linhas` (padrão), `dados` (o conteúdo sem leiaute) ou `pdf` (80 mm, para e-mail).
