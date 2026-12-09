-- §5 Cadastros: ver docs/banco.md.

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
    icms_aliquota        INTEGER,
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
    extras               TEXT CHECK (extras IS NULL OR json_valid(extras)),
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
