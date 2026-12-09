-- §7 Fiscal: ver docs/banco.md.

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
