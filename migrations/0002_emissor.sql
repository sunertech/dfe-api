-- §4 Emissor: ver docs/banco.md.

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
