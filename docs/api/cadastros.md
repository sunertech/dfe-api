# Cadastros

Clientes, produtos, unidades, formas de pagamento, perfis tributários, serviços e caixas funcionam do mesmo jeito:

| Rota | O que faz |
|---|---|
| `GET /v1/{recurso}` | Lista. `?busca=` procura sem acento nem maiúscula; `?arquivados=true` inclui os arquivados |
| `POST /v1/{recurso}` | Cria → `201` |
| `GET /v1/{recurso}/{id}` | Mostra |
| `PATCH /v1/{recurso}/{id}` | Altera só o que veio. `null` limpa o campo |
| `DELETE /v1/{recurso}/{id}` | Remove → `{"situacao": "removido"}`. Se já foi usado em venda ou nota: `arquivado` ou `desativado` |

Recursos: `clientes`, `produtos`, `unidades`, `formas-pagamento`, `perfis-tributarios`, `servicos`, `caixas`.

Formas de pagamento e caixas estão em [Configurar a loja](configuracao.md).

## Unidades

### POST /v1/unidades

```http
POST /v1/unidades

{ "sigla": "UN" }
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `sigla` | texto | sim | Até 6 caracteres |
| `descricao` | texto | não | |
| `casas_decimais` | inteiro | não | Casas da quantidade, de 0 (padrão) a 4. Venda por quilo: `3` |

## Perfis tributários

As regras de imposto, compartilhadas por vários produtos. Quem define os códigos é o contador.

### POST /v1/perfis-tributarios

Exemplo para revenda no Simples Nacional:

```http
POST /v1/perfis-tributarios

{
  "nome": "Revenda",
  "cfop_interno": 5102,
  "cfop_interestadual": 6102,
  "icms_codigo": "102",
  "pis_cst": "49",
  "cofins_cst": "49"
}
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `nome` | texto | sim | Único, até 60 caracteres |
| `cfop_interno` | inteiro | sim | Venda dentro do estado (começa em 5) |
| `cfop_interestadual` | inteiro | não | Venda para outro estado (começa em 6) |
| `icms_codigo` | texto | sim | CSOSN de 3 dígitos (Simples) ou CST de 2 dígitos (regime normal) |
| `icms_aliquota`, `icms_reducao_base`, `icms_fcp_aliquota` | texto | conforme o código | Percentuais |
| `icms_st_mva`, `icms_st_aliquota` | texto | conforme o código | Substituição tributária |
| `icms_beneficio` | texto | não | Código de benefício fiscal (cBenef) |
| `pis_cst`, `cofins_cst` | texto | sim | CST de 2 dígitos |
| `pis_aliquota`, `cofins_aliquota` | texto | conforme o CST | Percentual, ou valor por unidade no CST 03 |
| `ipi_cst`, `ipi_enquadramento`, `ipi_aliquota` | texto | não | Só NF-e |
| `ibscbs_cst`, `ibscbs_cclass_trib` | texto | não | IBS/CBS. Códigos em `GET /v1/cclass-trib?documento=nfce` |
| `ibscbs_aliquotas` | objeto | não | `{cbs?, ibs_uf?, ibs_mun?}`, para trocar as da tabela |
| `is_cst`, `is_cclass_trib`, `is_aliquota` | texto | não | Imposto Seletivo |
| `is_aliquota_especifica` | objeto | não | `{valor, unidade}` |
| `extras` | objeto | não | `{icms_diferimento?, icms_st_reducao_base?, ibscbs_simples?}` |

### POST /v1/perfis-tributarios/{id}/simular

Mostra os impostos de uma venda, sem emitir.

```http
POST /v1/perfis-tributarios/1/simular

{ "valor": "100" }
```

Campos: `valor` (obrigatório), `quantidade`, `uf_destino`, `data`, `ncm`, `origem`, `emitente_id`. Resposta: `cfop`, `icms_codigo`, `item` (cada imposto) e `totais`.

## Produtos

### POST /v1/produtos

```http
POST /v1/produtos

{
  "codigo": "10",
  "gtin": "7891234567895",
  "descricao": "Refrigerante Lata 350ml",
  "unidade_id": 1,
  "preco": "12.50",
  "ncm": "22021000",
  "perfil_tributario_id": 1
}
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `codigo` | texto | sim | Código interno, único |
| `gtin` | texto | não | Código de barras, com dígito verificador válido |
| `descricao` | texto | sim | Até 120 caracteres |
| `unidade_id` | inteiro | sim | |
| `preco` | texto | sim | Preço de venda |
| `ncm` | texto | sim | 8 dígitos, vigente. Procure em `GET /v1/ncms?busca=` |
| `perfil_tributario_id` | inteiro | sim | |
| `cest` | texto | não | Substituição tributária |
| `ex_tipi` | texto | não | |
| `origem` | inteiro | não | `0` (nacional, padrão) a `8` |
| `imagem_url` | texto | não | |

`GET /v1/produtos/codigo/{codigo}` procura pelo código interno ou pelo código de barras.

## Clientes

### POST /v1/clientes

```http
POST /v1/clientes

{ "tipo": "juridica", "documento": "58.716.523/0001-19", "nome": "Cliente Empresa LTDA" }
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `tipo` | texto | sim | `fisica`, `juridica` ou `estrangeiro` |
| `documento` | texto | pessoa jurídica | CPF, CNPJ ou documento do estrangeiro |
| `nome` | texto | sim | Até 60 caracteres |
| `indicador_ie` | texto | não | `nao_contribuinte` (padrão), `contribuinte` ou `isento` |
| `ie` | texto | contribuinte | Inscrição estadual |
| `fantasia`, `im`, `suframa`, `email`, `telefone` | texto | não | |

`GET /v1/clientes/documento/{documento}` procura por CPF ou CNPJ.

### POST /v1/clientes/{id}/enderecos

Obrigatório para emitir NF-e ao cliente.

```http
POST /v1/clientes/1/enderecos

{
  "principal": true,
  "cep": "87701-000",
  "logradouro": "Rua D",
  "numero": "5",
  "bairro": "Centro",
  "municipio": "Paranavaí"
}
```

Campos: `logradouro`, `numero`, `bairro` e `municipio` (o nome, com ou sem acento) são obrigatórios; `uf`, `complemento`, `cep`, `principal` e `pais_codigo` (padrão `1058`, Brasil) são opcionais. Sem `uf`, vale a do CEP; sem os dois, a API só pede a `uf` quando o nome existe em mais de um estado. A resposta traz também o `municipio_codigo` (do IBGE).

Outras rotas: `GET /v1/clientes/{id}/enderecos`, `PATCH` e `DELETE /v1/clientes/{id}/enderecos/{endereco_id}`.

## Serviços (NFS-e)

### POST /v1/servicos

```http
POST /v1/servicos

{
  "codigo": "BUFE",
  "descricao": "Organização de festa e recepção",
  "codigo_tributacao_nacional": "171101",
  "preco": "150.00",
  "iss_aliquota": "3"
}
```

| Campo | Tipo | Obrigatório | Descrição |
|---|---|---|---|
| `codigo` | texto | sim | Código interno, único |
| `descricao` | texto | sim | Até 1000 caracteres; sai na nota |
| `codigo_tributacao_nacional` | texto | sim | 6 dígitos. Procure em `GET /v1/servicos-nacionais?busca=` |
| `preco` | texto | sim | |
| `iss_aliquota` | texto | não | De 0 a 5 |
| `iss_retido` | booleano | não | `false`. O tomador retém o ISS? |
| `codigo_tributacao_municipal`, `nbs`, `ibscbs_cst`, `ibscbs_cclass_trib` | texto | não | |

## Tabelas oficiais

Já vêm preenchidas; só consulta.

| Rota | Filtros |
|---|---|
| `GET /v1/municipios` (para autocompletar; os cadastros pedem só o nome) | `uf`, `busca` |
| `GET /v1/ufs`, `GET /v1/paises`, `GET /v1/cfops` | `busca` |
| `GET /v1/ncms` | `busca`, `data` |
| `GET /v1/ncms/{codigo}` | |
| `GET /v1/ibpt/{ncm}` | `uf` (obrigatório), `ex` |
| `GET /v1/cclass-trib` | `cst`, `documento` (`nfce`, `nfe`, `nfse`), `data`, `busca` |
| `GET /v1/aliquotas-ibscbs` | `municipio` (obrigatório), `data` |
| `GET /v1/servicos-nacionais` | `busca` |
| `GET /v1/webservices` | `orgao`, `modelo`, `ambiente` |
| `GET /v1/tabelas` | Versão de cada tabela |

Atualizar: `POST /v1/tabelas/{tabela}/importar` (`multipart`, campo `arquivo`), útil para o IBPT, que muda a cada poucos meses. `POST /v1/tabelas/atualizar` recebe um banco de referência inteiro.
