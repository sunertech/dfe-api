# DFe-API — Banco de dados (SQLite)

> Parte do [plano da API](plano.md). Arquivo padrão: `storage/db/banco.db` (`DFE_BANCO` no `.env`), copiado do **banco inicial** na primeira execução (plano §7.10).
> Base: `terceiros/notavarejo/notavarejo.sql` (MySQL, 22 tabelas), redesenhado para SQLite, multi-emitente, IBS/CBS e para servir o `Provedor` da DFe-Lib.

---

## 1. Convenções

| Item | Regra |
|---|---|
| PRAGMAs | `journal_mode=WAL`, `synchronous=FULL` (A10), `foreign_keys=ON`, `busy_timeout=5000`; `auto_vacuum=INCREMENTAL` vem definido no banco inicial |
| Nomes | tabelas no plural, `snake_case`; PK `id INTEGER PRIMARY KEY`; FK `<entidade>_id` |
| Valores decimais | **`INTEGER` com 4 casas implícitas** (valor × 10.000), para dinheiro, quantidade, preço e percentuais. Ex.: R$ 12,50 → `125000`; 0,9% → `9000`. Tipo Rust `Escala4` ⇄ `Decimal` (decisão A2) |
| Booleanos | `INTEGER` 0/1 com `CHECK` (no lugar de `enum('Y','N')`) |
| Enumerações | `TEXT` com `CHECK (… IN (…))` |
| Datas/horas | `TEXT` RFC 3339 em **UTC** (`2026-12-09T13:15:00Z`), ordenáveis; datas puras `AAAA-MM-DD` |
| JSON | `TEXT` com `CHECK (json_valid(col))` |
| XML | `BLOB` gzip nível 6 na tabela `xmls` (decisões A1 e A17; números em [`storage.md`](storage.md)) |
| Segredos | `BLOB` cifrado AES-256-GCM (nonce + texto cifrado) |
| Exclusão | cadastros referenciados usam `arquivado_em` (soft delete); documentos fiscais **nunca** são apagados |
| Migrações | `sqlx migrate`, embutidas no binário; ordem: referência → emissor → cadastros → vendas → fiscal → operação |

---

## 2. Comparativo com o notavarejo

| notavarejo | DFe-API | Melhoria |
|---|---|---|
| `estados` (id autoincremento, nome, uf) | `ufs` (PK = código IBGE) | Código IBGE real; autorizadores NF-e/NFC-e e SVC; fuso |
| `cidades` (id autoincremento) | `municipios` (PK = código IBGE) | O XML exige o código IBGE, que faltava; busca sem acento |
| — | `paises` | Código BACEN para endereços |
| `tributacoes.ncm` (texto livre) | `ncms` (tabela oficial do Siscomex) | NCM validado contra a tabela vigente; busca pela descrição completa |
| `emitentes` singleton `enum('1')`, caminhos de chave em texto, CSC em claro | `emitentes` + `certificados` + `series` | Multi-emitente, segredos cifrados, histórico de certificados, séries por modelo/ambiente |
| `caixas` singleton (série, numeroinicial) | `caixas` (vários) → `series` | Vários PDVs; numeração transacional em `series` |
| `empresas`, `sistema` (licença, guid, versaodb) | `configuracoes` (chave/valor JSON) | Genérico; sem licenciamento; versão do banco = `_sqlx_migrations` |
| `impressoras` singleton (colunas, avanço, codepage…) | **removida**; só a largura do cupom foi para `caixas` | A API não imprime nem gera ESC/POS: entrega o cupom em linhas formatadas na largura do caixa e o PDV traduz para a impressora |
| `clientes.cpf` guardando CPF **e** CNPJ, sem indicador de IE; `localizacoes` 1:1 | `clientes` (tipo + documento + indicador IE) + `enderecos` 1:N | NF-e exige `indIEDest`; vários endereços; CNPJ alfanumérico |
| `produtos` + `tributacoes`(ncm, cest, origem, operação, imposto) + `impostos`/`operacoes`/`origens`/`regimes` | `produtos` (NCM, CEST, origem, GTIN) + `perfis_tributarios` + `cfops` | NCM pertence ao produto; perfil reaproveitável com CFOP, CSTs, alíquotas e **IBS/CBS/IS**; códigos fixos (origem, CRT) viram `enum` da Lib |
| `unidades` | `unidades` (+ casas decimais) | Produto fracionável |
| `formas` (`enum` tipo) | `formas_pagamento` (`tPag`, bandeira, integração) | Mapeia direto para `detPag` |
| `pedidos`, `itens` (`quantidade double`), `pagamentos` | `vendas`, `venda_itens`, `venda_pagamentos` | Valores exatos; `referencia_externa` (idempotência com o PDV); snapshot da descrição |
| `notas` (mistura nota e inutilização; tipo/acao/estado; caminhos de XML) | `notas`, `nota_itens`, `inutilizacoes`, `eventos_fiscais`, `contingencias`, `xmls` | Uma responsabilidade por tabela; máquina de estados explícita; XML no banco; substituição (110112) |
| `eventos` (na verdade, histórico de estados) | `notas_historico` | Nome correto; "evento" passa a ser evento fiscal |
| — | `tarefas`, `idempotencias`, `comunicacoes`, `sefaz_status`, `alertas` | Fila persistente, idempotência, diagnóstico SEFAZ, alertas ao operador |
| — | `webservices`, `ibpt`, `cclass_trib`, `aliquotas_ibscbs`, `servicos_nacionais`, `tabelas_versoes` | Dados que a Lib pede via `Provedor` (no `dfe` eram JSON embutidos) |

---

## 3. Referência (alimenta o `Provedor` da Lib) — `0001_referencia.sql`

```sql
CREATE TABLE ufs (
    codigo            INTEGER PRIMARY KEY,                 -- IBGE (35 = SP)
    sigla             TEXT NOT NULL UNIQUE CHECK (length(sigla) = 2),
    nome              TEXT NOT NULL UNIQUE,
    fuso_horario      TEXT NOT NULL,                       -- IANA, ex.: America/Sao_Paulo
    autorizador_nfe   TEXT NOT NULL,                       -- órgão: 'SP', 'SVRS', 'SVAN'…
    autorizador_nfce  TEXT NOT NULL,
    svc               TEXT NOT NULL CHECK (svc IN ('SVC-AN', 'SVC-RS'))
);

CREATE TABLE municipios (
    codigo       INTEGER PRIMARY KEY,                      -- IBGE, 7 dígitos
    uf_codigo    INTEGER NOT NULL REFERENCES ufs (codigo),
    nome         TEXT NOT NULL,
    nome_busca   TEXT NOT NULL,                            -- minúsculo, sem acento
    UNIQUE (uf_codigo, nome_busca)
);

CREATE TABLE paises (
    codigo       INTEGER PRIMARY KEY,                      -- BACEN (1058 = Brasil)
    nome         TEXT NOT NULL,
    sigla_iso    TEXT
);

CREATE TABLE cfops (
    codigo       INTEGER PRIMARY KEY,                      -- 5102, 6102…
    descricao    TEXT NOT NULL
);

CREATE TABLE ncms (                                         -- Siscomex (JSON oficial); só os códigos de 8 dígitos
    codigo             TEXT NOT NULL CHECK (length(codigo) = 8),  -- só dígitos ('01012100')
    descricao          TEXT NOT NULL,                      -- texto do próprio nível, sem os traços nem o ':' final ('Reprodutores de raça pura')
    descricao_completa TEXT NOT NULL,                      -- capítulo > posição > subposições > item, montada na importação:
                                                           -- 'Animais vivos. > Cavalos, asininos e muares, vivos. > Cavalos > Reprodutores de raça pura'
    descricao_busca    TEXT NOT NULL,                      -- descricao_completa minúscula, sem acento
    vigencia_inicio    TEXT NOT NULL,                      -- AAAA-MM-DD (Data_Inicio)
    vigencia_fim       TEXT,                               -- NULL quando Data_Fim = 31/12/9999
    ato                TEXT,                               -- ato de início: 'Res Gecex 272/2021'
    PRIMARY KEY (codigo, vigencia_inicio)
) WITHOUT ROWID;

CREATE TABLE webservices (
    id             INTEGER PRIMARY KEY,
    orgao          TEXT NOT NULL                           -- UF ('SP'), 'SVRS', 'SVAN', 'SVC-AN', 'SVC-RS', 'AN', 'SEFIN', 'ADN'
                     CHECK (length(orgao) = 2 OR orgao IN ('SVRS', 'SVAN', 'SVC-AN', 'SVC-RS', 'SEFIN', 'ADN')),
    modelo         TEXT NOT NULL CHECK (modelo IN ('nfe', 'nfce', 'nfse')),
    ambiente       TEXT NOT NULL CHECK (ambiente IN ('producao', 'homologacao')),
    servico        TEXT NOT NULL CHECK (servico IN (       -- enum Servico da Lib, como o serde serializa (snake_case)
                     'autorizacao', 'retorno_autorizacao', 'consulta_protocolo', 'status_servico',
                     'recepcao_evento', 'inutilizacao', 'recepcao_epec', 'status_servico_epec',
                     'consulta_cadastro', 'distribuicao_dfe', 'url_qr_code', 'url_consulta_chave',
                     'nfse_emissao', 'nfse_consulta', 'nfse_eventos', 'nfse_danfse', 'nfse_parametros_municipais')),
    versao         TEXT NOT NULL,
    url            TEXT NOT NULL,
    operacao_soap  TEXT,                                   -- ex.: NFeAutorizacao4 (NULL para REST e URLs de consulta)
    UNIQUE (orgao, modelo, ambiente, servico)
);

CREATE TABLE ibpt (                                         -- Lei 12.741/2012
    uf              TEXT NOT NULL,
    codigo          TEXT NOT NULL,                         -- NCM (8) ou NBS
    ex              TEXT NOT NULL DEFAULT '',
    tipo            INTEGER NOT NULL CHECK (tipo IN (0, 1, 2)), -- 0 NCM, 1 NBS, 2 LC 116
    descricao       TEXT NOT NULL,
    nacional        INTEGER NOT NULL,                      -- % escala 4
    importado       INTEGER NOT NULL,
    estadual        INTEGER NOT NULL,
    municipal       INTEGER NOT NULL,
    vigencia_inicio TEXT NOT NULL,
    vigencia_fim    TEXT NOT NULL,
    versao          TEXT NOT NULL,
    fonte           TEXT NOT NULL,
    PRIMARY KEY (uf, codigo, ex, tipo)
) WITHOUT ROWID;

CREATE TABLE cclass_trib (                                  -- tabela oficial de classificação tributária IBS/CBS
    cst                TEXT NOT NULL CHECK (length(cst) = 3),
    codigo             TEXT NOT NULL CHECK (length(codigo) = 6),
    descricao          TEXT NOT NULL,                      -- 'Nome cClassTrib' (curto, para listas e busca)
    descricao_completa TEXT NOT NULL,                      -- 'Descrição cClassTrib' (texto legal, com o artigo da LC 214/2025)
    tipo_aliquota      TEXT NOT NULL CHECK (tipo_aliquota IN (
                         'padrao', 'fixa', 'sem_aliquota', 'uniforme_setorial', 'uniforme_nacional')),
    reducao_ibs        INTEGER NOT NULL DEFAULT 0,         -- pRedIBS, % escala 4
    reducao_cbs        INTEGER NOT NULL DEFAULT 0,         -- pRedCBS
    indicadores        TEXT NOT NULL CHECK (json_valid(indicadores)),  -- GruposExigidos da Lib: {"tributacao_regular":true,"credito_presumido":false,"estorno_credito":false,"monofasia":false}
    documentos         TEXT NOT NULL CHECK (json_valid(documentos)),   -- onde vale, de ["nfe","nfce","nfse"]; [] = em nenhum deles
    vigencia_inicio    TEXT NOT NULL,
    vigencia_fim       TEXT,
    PRIMARY KEY (codigo, vigencia_inicio)
);
CREATE INDEX cclass_trib_cst ON cclass_trib (cst);

CREATE TABLE aliquotas_ibscbs (
    id              INTEGER PRIMARY KEY,
    tributo         TEXT NOT NULL CHECK (tributo IN ('cbs', 'ibs_uf', 'ibs_mun')),
    ente_codigo     INTEGER,                               -- NULL = todos; UF (2 díg.) ou município (7 díg.) IBGE
    aliquota        INTEGER NOT NULL,                      -- % escala 4 (2026: cbs 9000 = 0,9%; ibs_uf 1000 = 0,1%; ibs_mun 0)
    vigencia_inicio TEXT NOT NULL,
    vigencia_fim    TEXT,
    UNIQUE (tributo, ente_codigo, vigencia_inicio)
);

CREATE TABLE servicos_nacionais (                           -- NFS-e: lista nacional de serviços
    codigo          TEXT PRIMARY KEY CHECK (length(codigo) = 6),  -- cTribNac: item, subitem e desdobramento ('010101')
    descricao       TEXT NOT NULL,
    item_lc116      TEXT,                                  -- subitem da lista da LC 116 ('01.01')
    nbs             TEXT                                   -- NBS (9 dígitos), quando houver correlação
);

CREATE TABLE tabelas_versoes (
    tabela          TEXT PRIMARY KEY,                      -- 'ibpt', 'cclass_trib', 'webservices', 'municipios'…
    versao          TEXT NOT NULL,
    fonte           TEXT,
    registros       INTEGER NOT NULL,
    importado_em    TEXT NOT NULL
);
```

---

## 4. Emissor — `0002_emissor.sql`

```sql
CREATE TABLE emitentes (
    id                   INTEGER PRIMARY KEY,
    documento            TEXT NOT NULL UNIQUE,             -- CNPJ (aceita alfanumérico) ou CPF (NFC-e, onde a UF permite)
    razao_social         TEXT NOT NULL,
    fantasia             TEXT,
    ie                   TEXT NOT NULL,
    iest                 TEXT,
    im                   TEXT,
    cnae                 TEXT,
    regime               TEXT NOT NULL CHECK (regime IN ('simples', 'simples_excesso', 'normal', 'mei')),  -- CRT 1..4
    logradouro           TEXT NOT NULL,
    numero               TEXT NOT NULL,
    complemento          TEXT,
    bairro               TEXT NOT NULL,
    municipio_codigo     INTEGER NOT NULL REFERENCES municipios (codigo),
    cep                  TEXT NOT NULL,
    telefone             TEXT,
    email                TEXT,
    ambiente             TEXT NOT NULL DEFAULT 'homologacao' CHECK (ambiente IN ('producao', 'homologacao')),
    qrcode_versao        INTEGER NOT NULL DEFAULT 2 CHECK (qrcode_versao IN (2, 3)),
    csc_id_producao      TEXT,
    csc_producao         BLOB,                              -- cifrado
    csc_id_homologacao   TEXT,
    csc_homologacao      BLOB,                              -- cifrado
    ativo                INTEGER NOT NULL DEFAULT 1 CHECK (ativo IN (0, 1)),
    criado_em            TEXT NOT NULL,
    atualizado_em        TEXT NOT NULL
);

CREATE TABLE certificados (
    id                   INTEGER PRIMARY KEY,
    emitente_id          INTEGER NOT NULL REFERENCES emitentes (id),
    conteudo             BLOB NOT NULL,                     -- .pfx cifrado
    senha                BLOB NOT NULL,                     -- cifrada
    titular              TEXT NOT NULL,
    documento            TEXT NOT NULL,                     -- CNPJ/CPF do titular (deve bater com o emitente)
    emissor              TEXT NOT NULL,
    numero_serie         TEXT NOT NULL,
    impressao_digital    TEXT NOT NULL UNIQUE,              -- SHA-256 do certificado
    valido_de            TEXT NOT NULL,
    valido_ate           TEXT NOT NULL,
    ativo                INTEGER NOT NULL DEFAULT 0 CHECK (ativo IN (0, 1)),
    criado_em            TEXT NOT NULL
);
CREATE UNIQUE INDEX certificados_um_ativo ON certificados (emitente_id) WHERE ativo = 1;

CREATE TABLE series (
    id                   INTEGER PRIMARY KEY,
    emitente_id          INTEGER NOT NULL REFERENCES emitentes (id),
    modelo               TEXT NOT NULL CHECK (modelo IN ('nfe', 'nfce', 'nfse')),
    ambiente             TEXT NOT NULL CHECK (ambiente IN ('producao', 'homologacao')),
    serie                INTEGER NOT NULL CHECK (serie BETWEEN 0 AND 99999),   -- NF-e/NFC-e: 0..999 (validado na API)
    proximo_numero       INTEGER NOT NULL DEFAULT 1 CHECK (proximo_numero BETWEEN 1 AND 999999999),
    ativo                INTEGER NOT NULL DEFAULT 1 CHECK (ativo IN (0, 1)),
    UNIQUE (emitente_id, modelo, ambiente, serie)
);

CREATE TABLE caixas (                                     -- PDVs; a impressão é responsabilidade de cada PDV
    id                   INTEGER PRIMARY KEY,
    emitente_id          INTEGER NOT NULL REFERENCES emitentes (id),
    descricao            TEXT NOT NULL UNIQUE,
    serie_nfce_id        INTEGER REFERENCES series (id),
    serie_nfe_id         INTEGER REFERENCES series (id),
    cupom_colunas        INTEGER NOT NULL DEFAULT 48 CHECK (cupom_colunas BETWEEN 24 AND 80),          -- fonte normal (80 mm ≈ 48; 58 mm ≈ 32)
    cupom_colunas_condensado INTEGER CHECK (cupom_colunas_condensado IS NULL OR cupom_colunas_condensado > cupom_colunas), -- 80 mm ≈ 64; NULL = sem condensado
    ativo                INTEGER NOT NULL DEFAULT 1 CHECK (ativo IN (0, 1))
);

CREATE TABLE autorizados_xml (                             -- autXML (ex.: contador)
    emitente_id          INTEGER NOT NULL REFERENCES emitentes (id),
    documento            TEXT NOT NULL,
    descricao            TEXT,
    PRIMARY KEY (emitente_id, documento)
);
```

---

## 5. Cadastros — `0003_cadastros.sql`

```sql
CREATE TABLE clientes (
    id                   INTEGER PRIMARY KEY,
    tipo                 TEXT NOT NULL CHECK (tipo IN ('fisica', 'juridica', 'estrangeiro')),
    documento            TEXT UNIQUE,                       -- CPF/CNPJ só dígitos (CNPJ pode ser alfanumérico) ou id estrangeiro
    nome                 TEXT NOT NULL,
    fantasia             TEXT,
    indicador_ie         TEXT NOT NULL DEFAULT 'nao_contribuinte'
                           CHECK (indicador_ie IN ('contribuinte', 'isento', 'nao_contribuinte')),
    ie                   TEXT,
    im                   TEXT,
    suframa              TEXT,
    email                TEXT,
    telefone             TEXT,
    criado_em            TEXT NOT NULL,
    atualizado_em        TEXT NOT NULL,
    arquivado_em         TEXT
);
CREATE INDEX clientes_nome ON clientes (nome);

CREATE TABLE enderecos (
    id                   INTEGER PRIMARY KEY,
    cliente_id           INTEGER NOT NULL REFERENCES clientes (id) ON DELETE CASCADE,
    principal            INTEGER NOT NULL DEFAULT 0 CHECK (principal IN (0, 1)),
    cep                  TEXT,
    logradouro           TEXT NOT NULL,
    numero               TEXT NOT NULL,
    complemento          TEXT,
    bairro               TEXT NOT NULL,
    municipio_codigo     INTEGER NOT NULL REFERENCES municipios (codigo),
    pais_codigo          INTEGER NOT NULL DEFAULT 1058 REFERENCES paises (codigo)
);
CREATE UNIQUE INDEX enderecos_um_principal ON enderecos (cliente_id) WHERE principal = 1;

CREATE TABLE unidades (
    id                   INTEGER PRIMARY KEY,
    sigla                TEXT NOT NULL UNIQUE,
    descricao            TEXT,
    casas_decimais       INTEGER NOT NULL DEFAULT 0 CHECK (casas_decimais BETWEEN 0 AND 4)
);

CREATE TABLE perfis_tributarios (                          -- regras reaproveitáveis por vários produtos
    id                   INTEGER PRIMARY KEY,
    nome                 TEXT NOT NULL UNIQUE,
    cfop_interno         INTEGER NOT NULL REFERENCES cfops (codigo),
    cfop_interestadual   INTEGER REFERENCES cfops (codigo),
    -- ICMS: CST (regime normal) ou CSOSN (Simples); a Lib converte para a situação genérica
    icms_codigo          TEXT NOT NULL,
    icms_aliquota        INTEGER,                           -- no CSOSN 101, 201 e 900: alíquota do crédito (pCredSN)
    icms_reducao_base    INTEGER,
    icms_fcp_aliquota    INTEGER,
    icms_st_mva          INTEGER,
    icms_st_aliquota     INTEGER,
    icms_beneficio       TEXT,                              -- cBenef
    -- PIS/COFINS (até 2026)
    pis_cst              TEXT NOT NULL,
    pis_aliquota         INTEGER,
    cofins_cst           TEXT NOT NULL,
    cofins_aliquota      INTEGER,
    -- IPI (NF-e)
    ipi_cst              TEXT,
    ipi_enquadramento    TEXT,
    ipi_aliquota         INTEGER,
    -- IBS/CBS: alíquotas vêm de aliquotas_ibscbs; reduções de cclass_trib
    ibscbs_cst           TEXT,                              -- NULL = grupo dispensado (conforme vigência/regime)
    ibscbs_cclass_trib   TEXT,
    ibscbs_aliquotas     TEXT CHECK (ibscbs_aliquotas IS NULL OR json_valid(ibscbs_aliquotas)), -- sobrescrita opcional {cbs, ibs_uf, ibs_mun}
    -- Imposto Seletivo (2027+)
    is_cst               TEXT,
    is_cclass_trib       TEXT,
    is_aliquota          INTEGER,
    is_aliquota_especifica TEXT CHECK (is_aliquota_especifica IS NULL OR json_valid(is_aliquota_especifica)), -- {valor, unidade}
    extras               TEXT CHECK (extras IS NULL OR json_valid(extras)), -- {icms_diferimento, icms_st_reducao_base, ibscbs_simples {aliquota_ibs, aliquota_cbs}}
    criado_em            TEXT NOT NULL,
    atualizado_em        TEXT NOT NULL,
    arquivado_em         TEXT,
    CHECK ((ibscbs_cst IS NULL) = (ibscbs_cclass_trib IS NULL))
);

CREATE TABLE produtos (
    id                   INTEGER PRIMARY KEY,
    codigo               TEXT NOT NULL UNIQUE,
    gtin                 TEXT,
    descricao            TEXT NOT NULL,
    unidade_id           INTEGER NOT NULL REFERENCES unidades (id),
    preco                INTEGER NOT NULL,                  -- escala 4
    ncm                  TEXT NOT NULL CHECK (length(ncm) = 8),   -- validado contra `ncms` vigente na API (sem FK: NCM extinto não quebra produto antigo)
    cest                 TEXT,
    ex_tipi              TEXT,
    origem               INTEGER NOT NULL DEFAULT 0 CHECK (origem BETWEEN 0 AND 8),
    perfil_tributario_id INTEGER NOT NULL REFERENCES perfis_tributarios (id),
    imagem_url           TEXT,
    criado_em            TEXT NOT NULL,
    atualizado_em        TEXT NOT NULL,
    arquivado_em         TEXT
);
CREATE INDEX produtos_gtin ON produtos (gtin);
CREATE INDEX produtos_descricao ON produtos (descricao);

CREATE TABLE formas_pagamento (
    id                   INTEGER PRIMARY KEY,
    descricao            TEXT NOT NULL UNIQUE,
    codigo_sefaz         TEXT NOT NULL,                     -- tPag: 01, 03, 04, 17 (PIX dinâmico), 20 (PIX estático), 99…
    integrado            INTEGER NOT NULL DEFAULT 0 CHECK (integrado IN (0, 1)),   -- TEF/POS integrado
    credenciadora_cnpj   TEXT,
    bandeira             TEXT,                              -- tBand
    ativo                INTEGER NOT NULL DEFAULT 1 CHECK (ativo IN (0, 1))
);

CREATE TABLE servicos (                                    -- NFS-e
    id                         INTEGER PRIMARY KEY,
    codigo                     TEXT NOT NULL UNIQUE,
    descricao                  TEXT NOT NULL,
    codigo_tributacao_nacional TEXT NOT NULL REFERENCES servicos_nacionais (codigo),
    codigo_tributacao_municipal TEXT,
    nbs                        TEXT,
    preco                      INTEGER NOT NULL,
    iss_aliquota               INTEGER,
    iss_retido                 INTEGER NOT NULL DEFAULT 0 CHECK (iss_retido IN (0, 1)),
    ibscbs_cst                 TEXT,
    ibscbs_cclass_trib         TEXT,
    criado_em                  TEXT NOT NULL,
    atualizado_em              TEXT NOT NULL,
    arquivado_em               TEXT
);
```

---

## 6. Vendas — `0004_vendas.sql`

```sql
CREATE TABLE vendas (
    id                   INTEGER PRIMARY KEY,
    caixa_id             INTEGER NOT NULL REFERENCES caixas (id),
    cliente_id           INTEGER REFERENCES clientes (id),
    consumidor_documento TEXT,                              -- CPF/CNPJ na nota sem cadastro
    consumidor_nome      TEXT,
    consumidor_email     TEXT,
    estado               TEXT NOT NULL DEFAULT 'aberta' CHECK (estado IN ('aberta', 'finalizada', 'cancelada')),
    subtotal             INTEGER NOT NULL DEFAULT 0,        -- escala 4
    desconto             INTEGER NOT NULL DEFAULT 0,
    acrescimo            INTEGER NOT NULL DEFAULT 0,        -- vira vOutro rateado
    total                INTEGER NOT NULL DEFAULT 0,
    pago                 INTEGER NOT NULL DEFAULT 0,
    troco                INTEGER NOT NULL DEFAULT 0,
    referencia_externa   TEXT UNIQUE,                       -- id da comanda/pedido no PDV
    observacao           TEXT,
    motivo_cancelamento  TEXT,
    criado_em            TEXT NOT NULL,
    finalizado_em        TEXT,
    cancelado_em         TEXT
);
CREATE INDEX vendas_criado_em ON vendas (criado_em);
CREATE INDEX vendas_estado ON vendas (estado);

CREATE TABLE venda_itens (
    id                   INTEGER PRIMARY KEY,
    venda_id             INTEGER NOT NULL REFERENCES vendas (id) ON DELETE CASCADE,
    produto_id           INTEGER NOT NULL REFERENCES produtos (id),
    sequencia            INTEGER NOT NULL,
    descricao            TEXT NOT NULL,                     -- snapshot
    quantidade           INTEGER NOT NULL,                  -- escala 4
    preco_unitario       INTEGER NOT NULL,
    desconto             INTEGER NOT NULL DEFAULT 0,
    acrescimo            INTEGER NOT NULL DEFAULT 0,
    total                INTEGER NOT NULL,
    observacao           TEXT,
    cancelado            INTEGER NOT NULL DEFAULT 0 CHECK (cancelado IN (0, 1)),
    criado_em            TEXT NOT NULL,
    UNIQUE (venda_id, sequencia)
);

CREATE TABLE venda_pagamentos (
    id                   INTEGER PRIMARY KEY,
    venda_id             INTEGER NOT NULL REFERENCES vendas (id) ON DELETE CASCADE,
    forma_pagamento_id   INTEGER NOT NULL REFERENCES formas_pagamento (id),
    valor                INTEGER NOT NULL,
    autorizacao          TEXT,                              -- NSU/autorização TEF ou txid PIX
    bandeira             TEXT,
    credenciadora_cnpj   TEXT,
    estado               TEXT NOT NULL DEFAULT 'pago' CHECK (estado IN ('pago', 'cancelado')),
    criado_em            TEXT NOT NULL
);
```

---

## 7. Fiscal — `0005_fiscal.sql`

```sql
CREATE TABLE contingencias (
    id                   INTEGER PRIMARY KEY,
    emitente_id          INTEGER NOT NULL REFERENCES emitentes (id),
    modelo               TEXT NOT NULL CHECK (modelo IN ('nfe', 'nfce')),
    tipo                 TEXT NOT NULL CHECK (tipo IN ('offline', 'svc_an', 'svc_rs')),
    motivo               TEXT NOT NULL CHECK (length(motivo) BETWEEN 15 AND 256),   -- xJust
    automatica           INTEGER NOT NULL CHECK (automatica IN (0, 1)),
    inicio               TEXT NOT NULL,                     -- dhCont
    fim                  TEXT
);
CREATE UNIQUE INDEX contingencias_uma_aberta ON contingencias (emitente_id, modelo) WHERE fim IS NULL;

CREATE TABLE notas (
    id                   INTEGER PRIMARY KEY,
    emitente_id          INTEGER NOT NULL REFERENCES emitentes (id),
    venda_id             INTEGER REFERENCES vendas (id),
    caixa_id             INTEGER REFERENCES caixas (id),
    modelo               TEXT NOT NULL CHECK (modelo IN ('nfe', 'nfce', 'nfse')),
    ambiente             TEXT NOT NULL CHECK (ambiente IN ('producao', 'homologacao')),
    serie                INTEGER NOT NULL,
    numero               INTEGER NOT NULL,
    chave                TEXT UNIQUE,                       -- 44 posições (NF-e/NFC-e) ou chave NFS-e
    tipo_emissao         TEXT NOT NULL DEFAULT 'normal' CHECK (tipo_emissao IN ('normal', 'offline', 'svc_an', 'svc_rs')),
    contingencia_id      INTEGER REFERENCES contingencias (id),
    situacao             TEXT NOT NULL CHECK (situacao IN (
                           'criada', 'assinada', 'transmitindo', 'autorizada', 'rejeitada', 'denegada',
                           'contingencia', 'incerta', 'cancelada', 'substituida', 'descartada', 'inutilizada')),
    substituta_id        INTEGER REFERENCES notas (id),     -- nota em contingência que substitui esta (110112)
    cstat                INTEGER,                           -- NULL em rejeição local (falha no XSD)
    motivo               TEXT,                              -- xMotivo da SEFAZ ou mensagem do XSD
    protocolo            TEXT,
    recibo               TEXT,
    data_emissao         TEXT NOT NULL,                     -- UTC; o XML tem o offset local
    data_autorizacao     TEXT,
    destinatario_documento TEXT,
    destinatario_nome    TEXT,
    valor_total          INTEGER NOT NULL,                  -- vNF
    valor_tributos       INTEGER,                           -- vTotTrib (aproximado)
    valor_ibs            INTEGER,
    valor_cbs            INTEGER,
    valor_is             INTEGER,
    qrcode               TEXT,
    url_consulta         TEXT,
    payload              TEXT NOT NULL CHECK (json_valid(payload)),   -- snapshot da entidade Nota (Lib)
    idempotencia_chave   TEXT,
    criado_em            TEXT NOT NULL,
    atualizado_em        TEXT NOT NULL,
    UNIQUE (emitente_id, modelo, ambiente, serie, numero)
);
CREATE INDEX notas_situacao ON notas (situacao);
CREATE INDEX notas_data_emissao ON notas (data_emissao);
CREATE INDEX notas_venda ON notas (venda_id);

CREATE TABLE nota_itens (                                  -- resumo por item p/ relatórios e apuração (o XML é a fonte de verdade)
    nota_id              INTEGER NOT NULL REFERENCES notas (id) ON DELETE CASCADE,
    numero               INTEGER NOT NULL,                  -- nItem
    produto_id           INTEGER REFERENCES produtos (id),
    codigo               TEXT NOT NULL,
    descricao            TEXT NOT NULL,
    ncm                  TEXT,
    cfop                 INTEGER,
    quantidade           INTEGER NOT NULL,
    valor_total          INTEGER NOT NULL,
    icms_codigo          TEXT,
    valor_icms           INTEGER,
    pis_cst              TEXT,
    valor_pis            INTEGER,
    cofins_cst           TEXT,
    valor_cofins         INTEGER,
    ibscbs_cst           TEXT,
    cclass_trib          TEXT,
    base_ibscbs          INTEGER,
    valor_ibs_uf         INTEGER,
    valor_ibs_mun        INTEGER,
    valor_cbs            INTEGER,
    valor_is             INTEGER,
    PRIMARY KEY (nota_id, numero)
) WITHOUT ROWID;

CREATE TABLE notas_historico (
    id                   INTEGER PRIMARY KEY,
    nota_id              INTEGER NOT NULL REFERENCES notas (id) ON DELETE CASCADE,
    de                   TEXT,
    para                 TEXT NOT NULL,
    cstat                INTEGER,
    motivo               TEXT,
    detalhe              TEXT,                              -- erro de comunicação, origem (worker/rota)
    criado_em            TEXT NOT NULL
);
CREATE INDEX notas_historico_nota ON notas_historico (nota_id);

CREATE TABLE eventos_fiscais (
    id                   INTEGER PRIMARY KEY,
    nota_id              INTEGER NOT NULL REFERENCES notas (id),
    tipo                 TEXT NOT NULL,                     -- tpEvento: 110111, 110112, 110110, eventos RTC…
    sequencia            INTEGER NOT NULL DEFAULT 1,
    dados                TEXT NOT NULL CHECK (json_valid(dados)),   -- justificativa, texto da CC-e, chave substituta…
    situacao             TEXT NOT NULL DEFAULT 'pendente'
                           CHECK (situacao IN ('pendente', 'registrado', 'rejeitado', 'erro')),
    cstat                INTEGER,
    motivo               TEXT,
    protocolo            TEXT,
    data_evento          TEXT NOT NULL,
    data_registro        TEXT,
    criado_em            TEXT NOT NULL,
    UNIQUE (nota_id, tipo, sequencia)
);

CREATE TABLE inutilizacoes (
    id                   INTEGER PRIMARY KEY,
    emitente_id          INTEGER NOT NULL REFERENCES emitentes (id),
    modelo               TEXT NOT NULL CHECK (modelo IN ('nfe', 'nfce')),
    ambiente             TEXT NOT NULL CHECK (ambiente IN ('producao', 'homologacao')),
    serie                INTEGER NOT NULL,
    numero_inicial       INTEGER NOT NULL,
    numero_final         INTEGER NOT NULL CHECK (numero_final >= numero_inicial),
    justificativa        TEXT NOT NULL CHECK (length(justificativa) BETWEEN 15 AND 255),
    situacao             TEXT NOT NULL DEFAULT 'pendente'
                           CHECK (situacao IN ('pendente', 'homologada', 'rejeitada', 'erro')),
    cstat                INTEGER,
    motivo               TEXT,
    protocolo            TEXT,
    data_registro        TEXT,
    criado_em            TEXT NOT NULL
);

CREATE TABLE xmls (
    id                   INTEGER PRIMARY KEY,
    nota_id              INTEGER REFERENCES notas (id),
    evento_id            INTEGER REFERENCES eventos_fiscais (id),
    inutilizacao_id      INTEGER REFERENCES inutilizacoes (id),
    tipo                 TEXT NOT NULL CHECK (tipo IN (
                           'assinado', 'autorizado', 'retorno', 'evento', 'evento_processado',
                           'inutilizacao_processada', 'dps', 'nfse')),
    conteudo             BLOB NOT NULL,                     -- gzip nível 6 (storage.md)
    sha256               TEXT NOT NULL,                     -- do XML descomprimido
    tamanho              INTEGER NOT NULL,                  -- bytes descomprimidos; limite de memória na leitura
    criado_em            TEXT NOT NULL,
    CHECK ((nota_id IS NOT NULL) + (evento_id IS NOT NULL) + (inutilizacao_id IS NOT NULL) = 1)
);
CREATE INDEX xmls_nota ON xmls (nota_id, tipo);
```

---

## 8. Operação — `0006_operacao.sql`

```sql
CREATE TABLE configuracoes (
    chave                TEXT PRIMARY KEY,
    valor                TEXT NOT NULL CHECK (json_valid(valor)),
    segredo              INTEGER NOT NULL DEFAULT 0 CHECK (segredo IN (0, 1)),   -- valor cifrado; nunca devolvido
    atualizado_em        TEXT NOT NULL
);
-- Só o que difere do padrão é gravado. Chaves e padrões (src/dominio/configuracoes.rs):
--   fuso_horario 'America/Sao_Paulo'            timeout_nfce_ms 5000, timeout_nfe_ms 60000, timeout_consulta_ms 30000
--   contingencia_automatica true                prazo_contingencia_h 24, sucessos_para_sair_da_contingencia 2
--   intervalo_sincronizacao_s 30                intervalo_reconciliacao_s 60
--   intervalo_monitor_s 300                     intervalo_monitor_contingencia_s 60
--   prazo_cancelamento_nfce_min 30              prazo_cancelamento_nfe_h 24
--   inutilizacao_automatica true                limite_identificacao_nfce '10000'
--   cupom {detalhar_itens, via_estabelecimento_em_contingencia, mensagem_contribuinte}
--   cupom_formato_resposta 'linhas' ('linhas' | 'dados' | 'nenhum')
--   responsavel_tecnico {cnpj, contato, email, telefone, csrt_id}, responsavel_tecnico_csrt (segredo)
--   backup {horario '03:00', manter 7}          retencao_comunicacoes_dias 30
--   comunicacoes_corpo 'erros' ('erros' | 'todas' | 'nenhuma')   alerta_certificado_dias 30
-- 'banco_inicial' também fica aqui: {gerado_em, versao_api, migracao}

CREATE TABLE idempotencias (
    chave                TEXT PRIMARY KEY,                  -- header Idempotency-Key
    rota                 TEXT NOT NULL,
    hash_requisicao      TEXT NOT NULL,                     -- SHA-256 do corpo
    status_http          INTEGER,                           -- NULL enquanto processa
    resposta             TEXT,
    criado_em            TEXT NOT NULL
);

CREATE TABLE tarefas (
    id                   INTEGER PRIMARY KEY,
    tipo                 TEXT NOT NULL CHECK (tipo IN (
                           'transmitir', 'consultar_recibo', 'reconciliar', 'cancelar', 'substituir',
                           'evento', 'inutilizar', 'email', 'backup')),
    nota_id              INTEGER REFERENCES notas (id),
    evento_id            INTEGER REFERENCES eventos_fiscais (id),
    inutilizacao_id      INTEGER REFERENCES inutilizacoes (id),
    depende_de           INTEGER REFERENCES tarefas (id),   -- encadeamento (ex.: transmitir → cancelar)
    parametros           TEXT CHECK (parametros IS NULL OR json_valid(parametros)),
    estado               TEXT NOT NULL DEFAULT 'pendente'
                           CHECK (estado IN ('pendente', 'executando', 'concluida', 'falhou', 'cancelada')),
    prioridade           INTEGER NOT NULL DEFAULT 0,
    tentativas           INTEGER NOT NULL DEFAULT 0,
    max_tentativas       INTEGER NOT NULL DEFAULT 20,
    executar_apos        TEXT NOT NULL,
    ultimo_erro          TEXT,
    criado_em            TEXT NOT NULL,
    atualizado_em        TEXT NOT NULL
);
CREATE INDEX tarefas_fila ON tarefas (estado, executar_apos, prioridade);

CREATE TABLE comunicacoes (                                -- log de cada chamada à SEFAZ / Sefin (retenção configurável)
    id                   INTEGER PRIMARY KEY,
    emitente_id          INTEGER REFERENCES emitentes (id),
    nota_id              INTEGER REFERENCES notas (id),
    orgao                TEXT NOT NULL,
    modelo               TEXT NOT NULL,
    ambiente             TEXT NOT NULL,
    servico              TEXT NOT NULL,
    url                  TEXT NOT NULL,
    inicio               TEXT NOT NULL,
    duracao_ms           INTEGER,
    http_status          INTEGER,
    cstat                INTEGER,
    motivo               TEXT,
    erro                 TEXT,                              -- conexao, tls, timeout…
    requisicao           BLOB,                              -- gzip (opcional)
    resposta             BLOB                               -- gzip (opcional)
);
CREATE INDEX comunicacoes_inicio ON comunicacoes (inicio);

CREATE TABLE sefaz_status (
    orgao                TEXT NOT NULL,
    modelo               TEXT NOT NULL,
    ambiente             TEXT NOT NULL,
    operando             INTEGER NOT NULL CHECK (operando IN (0, 1)),
    cstat                INTEGER,
    motivo               TEXT,
    tempo_medio_s        INTEGER,
    sucessos_seguidos    INTEGER NOT NULL DEFAULT 0,
    verificado_em        TEXT NOT NULL,
    PRIMARY KEY (orgao, modelo, ambiente)
) WITHOUT ROWID;

CREATE TABLE alertas (
    id                   INTEGER PRIMARY KEY,
    tipo                 TEXT NOT NULL,                     -- certificado_vencendo, prazo_contingencia, rejeicao_contingencia,
                                                           -- falha_xsd, lacuna_numeracao, nota_incerta…
    severidade           TEXT NOT NULL CHECK (severidade IN ('info', 'aviso', 'critico')),
    mensagem             TEXT NOT NULL,
    nota_id              INTEGER REFERENCES notas (id),
    dados                TEXT CHECK (dados IS NULL OR json_valid(dados)),
    criado_em            TEXT NOT NULL,
    resolvido_em         TEXT
);
CREATE INDEX alertas_abertos ON alertas (resolvido_em, severidade);
```

---

## 9. Mapa `Provedor` (Lib) → tabelas

| Método da Lib | Tabela(s) | Chave do cache | Observação |
|---|---|---|---|
| `Localidades::uf` | `ufs` | `Uf` | código, autorizadores, SVC |
| `Localidades::municipio` | `municipios` | `Municipio{codigo}` | |
| `Localidades::buscar_municipio` | `municipios` | `BuscaMunicipio{uf, nome_busca}` | busca por `nome_busca`, sem espaço, hífen e apóstrofo |
| `Localidades::pais` | `paises` | `Pais` | |
| `Webservices::endpoint` | `webservices` (+ `ufs` para resolver o órgão) | `Endpoint{orgao, modelo, ambiente, servico}` | `ConsultaEndpoint` → `UNIQUE` da tabela |
| `TabelasTributarias::tributos_aproximados` | `ibpt` | `Ibpt{uf, codigo, ex}` | vigência filtrada em memória; exceção da TIPI sem linha própria usa a do NCM |
| `TabelasTributarias::classificacao` | `cclass_trib` | `ClassTrib{codigo}` | vigência pela `data_emissao`, filtrada em memória; devolve o CST da tabela (a Lib aponta a divergência); `indicadores` → `exige` (mesmos nomes); `documentos` → `modelos` só com `nfe`/`nfce`, lista exata (`[]` = nenhum, A19) |
| `TabelasTributarias::aliquotas_ibs_cbs` | `aliquotas_ibscbs` | `Aliquotas{municipio}` | prioridade: município > UF > `NULL` (todos), por vigência |
| *(A12)* validação do NCM | `ncms` | `Ncm{codigo}` | vigência filtrada em memória |

O valor de cada chave guarda **todas as vigências**; a data da nota é aplicada em memória, então a chave não muda com o dia (plano §7.11).

O que **não** vai para o Provedor (a API resolve antes de montar a entidade): perfil tributário do produto, CFOP interno/interestadual, forma de pagamento → `tPag`, série/número.

---

## 10. Carga inicial e atualização

As tabelas abaixo chegam **prontas no banco inicial** (gerado por `dfe-api preparar-banco` a partir de `dados/`, plano §7.10). Depois disso mudam de dois jeitos:

- **pacote:** um banco inicial mais novo, aplicado com `atualizar-referencia` / `POST /v1/tabelas/atualizar` (só as tabelas com versão diferente);
- **importação de uma tabela** a partir do arquivo oficial: `/v1/tabelas/{tabela}/importar`.

| Tabela | Fonte | Atualização |
|---|---|---|
| `ufs`, `municipios` | IBGE | rara (pacote ou `/v1/tabelas/municipios/importar`) |
| `paises` | BACEN | rara |
| `cfops` | Ajuste SINIEF | rara |
| `ncms` | Siscomex (JSON oficial `Tabela_NCM_Vigente_AAAAMMDD.json`) | a cada resolução Gecex (importação); gera alerta `ncm_invalido` para produtos ativos fora de vigência |
| `webservices` | Portal Nacional da NF-e / Sefin Nacional | por NT (importação) |
| `ibpt` | IBPT / De Olho no Imposto (CSV por UF) | semestral (importação) |
| `cclass_trib` | Planilha oficial cClassTrib (SVRS/Conformidade Fácil) | por NT (importação) |
| `aliquotas_ibscbs` | LC 214/2025 + resoluções dos entes | anual, com vigência |
| `servicos_nacionais` | Portal NFS-e Nacional (lista anexa à LC 116, cTribNac) | rara |

Cada importação ou pacote atualiza `tabelas_versoes`, é **transacional** (tudo ou nada; o pacote usa `PRAGMA defer_foreign_keys = ON`) e limpa o cache do `Provedor`.

Importação do NCM: tira os pontos do `Codigo`, guarda só os códigos de 8 dígitos, monta `descricao_completa` pelos níveis acima (capítulo, posição, subposições), converte `dd/mm/aaaa` para `AAAA-MM-DD` e grava o `Ato` do arquivo em `tabelas_versoes.versao`. O arquivo de 09/12/2026 tem 15.157 registros, dos quais 10.516 são de 8 dígitos.

---

## 11. Backup e retenção

- `VACUUM INTO 'storage/backups/banco-AAAAMMDD-HHMM.db'` diário (worker `manutencao`), mantendo N cópias.
- **Retenção fiscal:** XMLs autorizados, eventos e inutilizações **nunca** são apagados pela limpeza (guarda legal ≥ 5 anos; exportação para o contador via `/v1/exportacoes/xml`).
- Limpeza periódica só de `comunicacoes`, `idempotencias` e tarefas concluídas antigas, seguida de `PRAGMA incremental_vacuum` para devolver o espaço.
- Dimensionamento medido em [`storage.md`](storage.md). Em aberto: arquivo morto anual (A14) e cópia em nuvem (A16).
