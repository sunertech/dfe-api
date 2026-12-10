# Relatórios, contador e backup

Todos os relatórios pedem `de` e `ate`; `emitente_id` é opcional.

| Rota | O que devolve |
|---|---|
| `GET /v1/exportacoes/xml` | **ZIP para o contador**: XMLs autorizados, eventos e inutilizações, em pastas por CNPJ. Filtro `modelo`. O `leia-me.txt` conta as notas e lista as que ainda não foram autorizadas |
| `GET /v1/relatorios/resumo` | Quantidade e valor por modelo e situação, e as contingências do período |
| `GET /v1/relatorios/faturamento` | Vendas autorizadas ou em contingência. `agrupar`: `dia`, `mes`, `forma_pagamento`, `produto` ou `caixa` |
| `GET /v1/relatorios/tributos` | Base e valor de cada imposto. `agrupar`: `cfop`, `icms`, `pis_cofins` ou `cclass_trib` |

```http
GET /v1/relatorios/faturamento?de=2026-12-01&ate=2026-12-31&agrupar=forma_pagamento
```

Resposta `200`:

```json
{
  "agrupar": "forma_pagamento",
  "grupos": [{ "grupo": "01", "descricao": "Dinheiro", "notas": 1, "valor": "12.5" }],
  "total": "12.5"
}
```

O valor em dinheiro já vem sem o troco. Venda fechada sem nota não entra.

## Backup

O backup roda sozinho todo dia às 3h, ou assim que o computador ligar. Ficam os 7 últimos.

| Rota | O que faz |
|---|---|
| `POST /v1/backups` | Faz um agora → `201` `{nome, bytes, criado_em}` |
| `GET /v1/backups` | Lista |
| `GET /v1/backups/{nome}` | Baixa o arquivo |

Guarde também a `DFE_CHAVE_MESTRA` do `.env`, em lugar seguro: sem ela, o certificado e o CSC do backup não abrem e precisam ser enviados de novo.
