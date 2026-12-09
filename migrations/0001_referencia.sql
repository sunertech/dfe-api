-- §3 Referência (alimenta o Provedor da Lib): ver docs/banco.md.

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
