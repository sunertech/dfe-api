# Erros

Todo erro vem em `application/problem+json`:

```json
{
  "type": "https://dfe-api.local/erros/validacao",
  "title": "Dados inválidos",
  "status": 400,
  "detail": "3 campos com problema",
  "erros": [
    { "campo": "preco", "mensagem": "não pode ser negativo" },
    { "campo": "ncm", "mensagem": "NCM inválido (\"1\"): 8 ou 2 dígitos" },
    { "campo": "unidade_id", "mensagem": "9 não existe" }
  ]
}
```

Mostre `detail` a quem usa o PDV. Num `400`, mostre também `erros`: `campo` é o caminho no JSON enviado (`itens[0].ncm`).

Quando a SEFAZ recusa (`422`), vêm também a nota e o código dela:

```json
{
  "type": "https://dfe-api.local/erros/rejeicao-sefaz",
  "title": "Rejeição da SEFAZ",
  "status": 422,
  "detail": "Informado NCM inexistente",
  "cstat": 778,
  "motivo": "Informado NCM inexistente",
  "nota_id": 2
}
```

| Status | Final do `type` | Motivo | O que fazer |
|---|---|---|---|
| `400` | `validacao` | Dados errados ou incompletos | Corrigir os campos de `erros` e repetir |
| `401` | `nao-autorizado` | Token ausente ou errado | Conferir o `DFE_TOKEN` |
| `403` | `host-nao-permitido` | Endereço fora de `DFE_HOSTS_PERMITIDOS` | Chamar por `127.0.0.1` ou `localhost`, ou liberar no `.env` |
| `404` | `nao-encontrado` | Registro ou rota inexistente | |
| `408` | — | Passou de 120 segundos | A emissão continua. Repetir com a mesma `Idempotency-Key` |
| `409` | `conflito` | A situação não permite, ou já existe | Ler `detail` |
| `409` | `em-andamento` | Outro pedido igual está rodando | Esperar o `Retry-After` e repetir |
| `413` | `corpo-grande` | Pedido grande demais | |
| `422` | `rejeicao-sefaz` | A SEFAZ recusou | `POST /v1/notas/{nota_id}/reemitir` ou `/descartar` |
| `422` | `validacao-xsd` | O XML saiu fora do padrão | Avisar o suporte |
| `429` | `cedo-demais` | Status da SEFAZ consultado há pouco | Esperar o `Retry-After` |
| `500` | `interno` | Falha da API | Ver o log em `storage/logs` |
| `503` | `indisponivel` | Sem emitente, sem certificado válido, ou SEFAZ sem resposta num cancelamento | Ler `detail` |

## Dúvidas comuns

| Mensagem | Causa |
|---|---|
| `expected a string` num valor | O valor foi enviado como número. Use texto: `"12.50"` |
| `unknown field` | Nome de campo errado. Todo campo desconhecido é recusado |
| `a soma dos pagamentos (…) é menor que o total (…)` | Falta pagamento |
| `o NCM … não existe` | O NCM não está na tabela vigente. Procure em `GET /v1/ncms?busca=` |
| `nenhum emitente cadastrado` | Falta [configurar a loja](configuracao.md) |
| `Idempotency-Key já usada com outro pedido` | A mesma chave foi enviada com outro corpo. Use uma chave por pedido |
