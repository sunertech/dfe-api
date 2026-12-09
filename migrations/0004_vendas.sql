-- §6 Vendas: ver docs/banco.md.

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
