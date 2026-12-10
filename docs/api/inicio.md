# Começo rápido

A DFe-API emite NFC-e, NF-e e NFS-e para o PDV. Ela roda na máquina da loja e cuida do que vem depois da venda: calcula os tributos, numera, assina, transmite e entra em contingência quando a SEFAZ não responde.

## Regras que valem para toda chamada

1. **Endereço:** `http://127.0.0.1:8750` (a porta é a `DFE_PORTA` do `.env`).
2. **Token:** toda chamada leva `Authorization: Bearer <DFE_TOKEN>`. A única exceção é `GET /v1/saude`.
3. **JSON:** envie `Content-Type: application/json`. Campo desconhecido é erro `400`, não é ignorado.
4. **Valores e quantidades são texto**, com ponto: `"12.50"`. O número `12.50`, sem aspas, é erro. A resposta pode vir sem os zeros do fim (`"12.5"`): converta antes de comparar.
5. **Documentos** (CPF, CNPJ, CEP) podem ir com ou sem máscara.
6. **Datas** saem no fuso da loja: `2026-12-09T10:15:00-03:00`. Períodos usam `?de=2026-12-01&ate=2026-12-31`, com o último dia incluído.
7. **Listas** vêm em páginas: `?pagina=1&por_pagina=50` (até 500) → `{"dados": [...], "pagina": 1, "por_pagina": 50, "total": 120}`.
8. **Emissão leva `Idempotency-Key`**, um texto único por pedido. Se a conexão cair, repita com a mesma chave e o mesmo corpo: a API devolve a mesma resposta, sem emitir duas vezes.
9. **Não calcule impostos.** Eles saem do perfil tributário do produto.
10. **A API não imprime.** Ela devolve o cupom em linhas prontas, e o PDV manda para a impressora.

## O que a resposta da emissão significa

| Status | Situação da nota | O que fazer |
|---|---|---|
| `201` | `autorizada` | Entregue o cupom |
| `201` | `contingencia` | Entregue o cupom. A nota vale, e a API transmite depois |
| `202` | `incerta`, `assinada` ou `transmitindo` | A SEFAZ ainda não respondeu. **Não emita outra.** Consulte `GET /v1/notas/{id}` até mudar |
| `400` | não existe nota | Corrija os campos de `erros` e repita. Nenhum número foi gasto |
| `422` | `rejeitada` ou `denegada` | A SEFAZ recusou. Corrija com `POST /v1/notas/{id}/reemitir` ou abandone com `/descartar` |

Um `202` repetido com a mesma `Idempotency-Key` devolve o mesmo `202`: para saber o resultado, consulte a nota.

## Situações da nota

| Situação | Significa |
|---|---|
| `criada`, `assinada`, `transmitindo` | Em andamento. Passa sozinha para outra |
| `autorizada` | Vale |
| `contingencia` | NFC-e emitida sem internet. Vale, e falta transmitir |
| `incerta` | Não se sabe se a SEFAZ recebeu. A API consulta e resolve sozinha |
| `rejeitada` | Recusada. Pode ser corrigida e reenviada com o mesmo número |
| `denegada` | Recusada em definitivo |
| `cancelada` | Cancelada na SEFAZ |
| `substituida` | Trocada por outra nota |
| `descartada` | Abandonada antes de valer. O número é inutilizado |
| `inutilizada` | Número inutilizado na SEFAZ |

## A primeira venda

Depois de [configurar a loja](configuracao.md), uma chamada cria a venda, emite a nota e devolve o cupom:

```http
POST /v1/vendas
Idempotency-Key: 6b1e2c8a-1d2f-4c51-9a77-1f0a5b7c9e10

{
  "caixa_id": 1,
  "itens": [{ "produto_id": 1, "quantidade": "2" }],
  "pagamentos": [{ "forma_pagamento_id": 1, "valor": "30.00" }],
  "finalizar": true
}
```

Resposta `201` (resumida):

```json
{
  "nota": {
    "id": 1,
    "situacao": "autorizada",
    "numero": 1,
    "chave": "41261206157250000116650010000000011830847068",
    "protocolo": "141260000000001",
    "valor_total": "25"
  },
  "venda": { "id": 1, "estado": "finalizada", "total": "25", "pago": "30", "troco": "5" },
  "cupom": { "versao": "1", "colunas": 48, "vias": [{ "via": "consumidor", "linhas": [] }] }
}
```

A mesma chamada em PowerShell:

```powershell
$venda = '{"caixa_id":1,"itens":[{"produto_id":1,"quantidade":"2"}],"pagamentos":[{"forma_pagamento_id":1,"valor":"30.00"}],"finalizar":true}'
Invoke-RestMethod http://127.0.0.1:8750/v1/vendas -Method Post -Body $venda -ContentType application/json -Headers @{
    Authorization     = "Bearer $env:DFE_TOKEN"
    'Idempotency-Key' = [guid]::NewGuid()
}
```

Em JavaScript:

```js
const resposta = await fetch("http://127.0.0.1:8750/v1/vendas", {
  method: "POST",
  headers: {
    Authorization: `Bearer ${token}`,
    "Content-Type": "application/json",
    "Idempotency-Key": crypto.randomUUID(),
  },
  body: JSON.stringify({
    caixa_id: 1,
    itens: [{ produto_id: 1, quantidade: "2" }],
    pagamentos: [{ forma_pagamento_id: 1, valor: "30.00" }],
    finalizar: true,
  }),
});
```

Em PHP:

```php
$ch = curl_init('http://127.0.0.1:8750/v1/vendas');
curl_setopt_array($ch, [
    CURLOPT_RETURNTRANSFER => true,
    CURLOPT_HTTPHEADER => [
        "Authorization: Bearer $token",
        'Content-Type: application/json',
        'Idempotency-Key: ' . bin2hex(random_bytes(16)),
    ],
    CURLOPT_POSTFIELDS => json_encode([
        'caixa_id' => 1,
        'itens' => [['produto_id' => 1, 'quantidade' => '2']],
        'pagamentos' => [['forma_pagamento_id' => 1, 'valor' => '30.00']],
        'finalizar' => true,
    ]),
]);
$resposta = json_decode(curl_exec($ch), true);
$status = curl_getinfo($ch, CURLINFO_HTTP_CODE);
```

## Funcionando?

| Rota | Para quê |
|---|---|
| `GET /v1/saude` | Sem token. `{"status":"ok"}` se a API está no ar |
| `GET /v1/sistema` | Versão, emitentes com a validade do certificado, contingências abertas, alertas e notas pendentes |
