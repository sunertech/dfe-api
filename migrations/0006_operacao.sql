-- §8 Operação: ver docs/banco.md.

CREATE TABLE configuracoes (
    chave                TEXT PRIMARY KEY,
    valor                TEXT NOT NULL CHECK (json_valid(valor)),
    segredo              INTEGER NOT NULL DEFAULT 0 CHECK (segredo IN (0, 1)),   -- valor cifrado; nunca devolvido
    atualizado_em        TEXT NOT NULL
);
-- Chaves iniciais: fuso_horario, contingencia_automatica, timeout_nfce_ms, timeout_nfe_ms,
-- intervalo_sincronizacao_s, intervalo_monitor_s, prazo_contingencia_h,
-- cupom {detalhar_itens, mensagem_contribuinte}, cupom_formato_resposta ('linhas' | 'dados' | 'nenhum'; padrão 'linhas'),
-- responsavel_tecnico {cnpj, contato, email, telefone, csrt_id}, responsavel_tecnico_csrt (segredo),
-- backup {horario, manter}, retencao_comunicacoes_dias, limite_identificacao_nfce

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
