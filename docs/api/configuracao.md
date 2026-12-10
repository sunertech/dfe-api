# Configurar a loja

O que precisa existir antes da primeira nota, na ordem. Cada passo usa o `id` que o anterior devolveu.

| # | Passo | Rota |
|---|---|---|
| 1 | Emitente (a empresa) | `POST /v1/emitentes` |
| 2 | Certificado digital A1 | `POST /v1/emitentes/{id}/certificados` |
| 3 | CSC da NFC-e | `PUT /v1/emitentes/{id}/csc` |
| 4 | Série e numeração | `POST /v1/emitentes/{id}/series` |
| 5 | Caixa (PDV) | `POST /v1/caixas` |
| 6 | Forma de pagamento | `POST /v1/formas-pagamento` |
| 7 | Unidade, perfil tributário e produto | ver [Cadastros](cadastros.md) |

## 1. Emitente

### POST /v1/emitentes

```http
POST /v1/emitentes

{
  "documento": "06.157.250/0001-16",
  "razao_social": "Restaurante de Teste LTDA",
  "fantasia": "Teste Grill",
  "ie": "9000000067",
  "regime": "simples",
  "logradouro": "Rua das Flores",
  "numero": "100",
  "bairro": "Centro",
  "municipio": "Paranavaí",
  "cep": "87701-000"
}
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `documento` | texto | sim | CNPJ, ou CPF onde a UF aceita |
| `razao_social` | texto | sim | Até 60 caracteres |
| `fantasia` | texto | não | Até 60 caracteres |
| `ie` | texto | sim | Inscrição estadual, ou `ISENTO` |
| `regime` | texto | sim | `simples`, `simples_excesso`, `normal` ou `mei` |
| `logradouro`, `numero`, `bairro` | texto | sim | Até 60 caracteres cada |
| `complemento` | texto | não | |
| `municipio` | texto | sim | Nome do município, com ou sem acento |
| `uf` | texto | não | A do CEP |
| `cep` | texto | sim | 8 dígitos |
| `ambiente` | texto | não | `homologacao` (padrão, sem valor fiscal) ou `producao` |
| `qrcode_versao` | inteiro | não | `2` (padrão) ou `3` |
| `iest`, `im`, `cnae`, `telefone`, `email` | texto | não | |
| `ativo` | booleano | não | `true` |

Resposta `201`: o emitente, com `id`, `municipio`, `uf`, `municipio_codigo` (do IBGE) e `csc_configurado`.

**Passar para produção:** `PATCH /v1/emitentes/{id}` com `{"ambiente": "producao"}`. O CSC e as séries são de cada ambiente: cadastre os de produção antes.

Outras rotas: `GET /v1/emitentes`, `GET /v1/emitentes/{id}`, `PATCH /v1/emitentes/{id}`.

## 2. Certificado

### POST /v1/emitentes/{id}/certificados

Envio em `multipart/form-data`, com `arquivo` (o `.pfx`) e `senha`:

```sh
curl -H "Authorization: Bearer $TOKEN" -F arquivo=@certificado.pfx -F senha=minhasenha \
     http://127.0.0.1:8750/v1/emitentes/1/certificados
```

Resposta `201`: titular, validade e `ativo`. A API confere a senha, se o CNPJ é o do emitente (a filial pode usar o da matriz) e a validade. O arquivo e a senha ficam cifrados e nunca são devolvidos. Só certificado A1.

Outras rotas: `GET /v1/emitentes/{id}/certificados`, `POST /v1/certificados/{id}/ativar`, `DELETE /v1/certificados/{id}` (só inativo).

## 3. CSC

### PUT /v1/emitentes/{id}/csc

O código de segurança da NFC-e, obtido no site da SEFAZ. Só para NFC-e.

```http
PUT /v1/emitentes/1/csc

{ "ambiente": "homologacao", "id": "1", "csc": "GPB0JBWLUR6HWFTVEAS6RJ69GPCROFPBBB8G" }
```

Resposta `204`, sem corpo.

## 4. Séries

### POST /v1/emitentes/{id}/series

```http
POST /v1/emitentes/1/series

{ "modelo": "nfce", "serie": 1, "proximo_numero": 1 }
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `modelo` | texto | sim | `nfce`, `nfe` ou `nfse` |
| `serie` | inteiro | sim | 0 a 999 (NFS-e: até 99999) |
| `proximo_numero` | inteiro | não | `1`. Quem já emite por outro sistema informa o próximo número livre |
| `ambiente` | texto | não | O do emitente |

Resposta `201`:

```json
{ "id": 1, "emitente_id": 1, "modelo": "nfce", "ambiente": "homologacao", "serie": 1, "proximo_numero": 1, "ativo": true }
```

Outras rotas: `GET /v1/emitentes/{id}/series`, `PATCH /v1/series/{id}` (`proximo_numero`, nunca para um já usado, e `ativo`), `GET /v1/series/{id}/lacunas` (números pulados ou sem nota válida).

## 5. Caixa

### POST /v1/caixas

```http
POST /v1/caixas

{ "descricao": "Caixa 1", "serie_nfce_id": 1 }
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `descricao` | texto | sim | Até 60 caracteres |
| `emitente_id` | inteiro | não | O único ativo. Obrigatório se há mais de um |
| `serie_nfce_id`, `serie_nfe_id` | inteiro | não | Séries que o caixa usa |
| `cupom_colunas` | inteiro | não | Largura do cupom: `48` (80 mm, padrão) ou `32` (58 mm) |
| `cupom_colunas_condensado` | inteiro | não | Largura na fonte condensada (80 mm: `64`) |

Outras rotas: `GET /v1/caixas`, `GET`, `PATCH` e `DELETE /v1/caixas/{id}`.

## 6. Formas de pagamento

### POST /v1/formas-pagamento

```http
POST /v1/formas-pagamento

{ "descricao": "Dinheiro", "codigo_sefaz": "01" }
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `descricao` | texto | sim | Única |
| `codigo_sefaz` | texto | sim | `01` dinheiro, `03` crédito, `04` débito, `10` vale-alimentação, `11` vale-refeição, `17` PIX dinâmico, `20` PIX estático, `99` outros |
| `integrado` | booleano | não | `true` se o TEF é integrado ao sistema |
| `credenciadora_cnpj` | texto | não | CNPJ da maquininha |
| `bandeira` | texto | não | `visa`, `mastercard`, `elo`… |

Outras rotas: `GET /v1/formas-pagamento`, `GET`, `PATCH` e `DELETE /v1/formas-pagamento/{id}`.

## Contador e outros autorizados a baixar o XML

`GET` e `PUT /v1/emitentes/{id}/autorizados-xml`. O `PUT` troca a lista inteira.

## Parâmetros

`GET /v1/configuracoes` mostra todos. `PATCH /v1/configuracoes` muda os informados, sem reiniciar; `null` volta ao padrão.

| Parâmetro | Padrão | Descrição |
|---|---|---|
| `fuso_horario` | `America/Sao_Paulo` | Fuso das respostas e dos relatórios |
| `contingencia_automatica` | `true` | Emitir off-line sozinha quando a SEFAZ não responde |
| `prazo_contingencia_h` | `24` | Prazo para transmitir as notas off-line |
| `timeout_nfce_ms` | `5000` | Espera pela SEFAZ antes da contingência |
| `timeout_nfe_ms` | `60000` | Espera pela SEFAZ na NF-e |
| `prazo_cancelamento_nfce_min` | `30` | Prazo de cancelamento da NFC-e |
| `prazo_cancelamento_nfe_h` | `24` | Prazo de cancelamento da NF-e |
| `inutilizacao_automatica` | `true` | Inutilizar sozinha o número das notas descartadas |
| `limite_identificacao_nfce` | `10000` | Valor a partir do qual a NFC-e exige CPF ou CNPJ (`0` = nunca) |
| `cupom_formato_resposta` | `linhas` | Cupom na emissão: `linhas`, `dados` ou `nenhum` |
| `cupom.mensagem_contribuinte` | — | Mensagem no rodapé de toda nota |
| `backup.horario`, `backup.manter` | `03:00`, `7` | Backup diário |
| `responsavel_tecnico` | — | `{cnpj, contato, email, telefone, csrt_id?}` da empresa do sistema |
| `alerta_certificado_dias` | `30` | Aviso antes do vencimento do certificado |
