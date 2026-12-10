# DFe-API — Plano do Servidor Fiscal Local (Rust)

> **Parte 2 de 2.** A biblioteca fiscal está em [`../../DFe-Lib/docs/plano.md`](../../DFe-Lib/docs/plano.md).
>
> Documentos desta parte:
> - [`plano.md`](plano.md): arquitetura, configuração, segurança, fluxos, workers, etapas e decisões (este arquivo)
> - [`banco.md`](banco.md): esquema SQLite (melhoria do `notavarejo` + tabelas que a Lib pede)
> - [`endpoints.md`](endpoints.md): todos os endpoints (desenho, sem implementação)
> - [`storage.md`](storage.md): compressão e dimensionamento dos XMLs (medidos)
> - [`decisoes-em-aberto.md`](decisoes-em-aberto.md): decisões pendentes (A10 em diante). Quando uma for decidida, vai para o §11 com o mesmo número

> **Nota regulatória (2026):** SAT (SP) e MF-e (CE) foram encerrados em jan/2026. A **NFC-e (65)** é o padrão nacional e tem **contingência off-line nativa (`tpEmis = 9`)**: assina localmente, entrega o cupom com QR Code e transmite depois.

---

## 1. Objetivo

Binário `dfe-api`, acompanhado do **banco inicial** (§7.10), rodando em `127.0.0.1` na máquina do caixa ou no servidor local do restaurante:

- expõe a DFe-Lib para o PDV/ERP via **HTTP local autenticado por token**;
- mantém **cadastros, vendas, numeração, notas, eventos, XMLs** em **SQLite**, com os XMLs comprimidos em gzip (§7.12);
- sobe com as **tabelas de referência já importadas** (IBGE, webservices, IBPT, cClassTrib, alíquotas, **NCM**…): a primeira execução não importa nada;
- implementa o **`Provedor`** da Lib (IBGE, webservices, IBPT, cClassTrib, alíquotas IBS/CBS) sobre o SQLite, com **cache em memória de tamanho limitado** (§7.11), porque a Lib consulta quase sempre os mesmos dados;
- opera **100% independente da nuvem**, com fila de contingência e retransmissão automática;
- entrega ao PDV o **cupom NFC-e em linhas já formatadas** (JSON com alinhamento, estilo e tipo de linha, na largura da impressora do caixa), o cupom em **dados** (JSON) e em **PDF** (e-mail), e o **DANFE NF-e em PDF**. **Não imprime e não gera ESC/POS**: o PDV só traduz as linhas para a impressora, fora destes projetos.

### Divisão de responsabilidades

| Assunto | DFe-Lib | DFe-API | Fora (PDV/renderizador) |
|---|---|---|---|
| Entidades, cálculo, XML, assinatura, **XSD**, transmissão | ✔ | — | — |
| IBGE, URLs, IBPT, cClassTrib, alíquotas | pede (trait) | **guarda e responde** (SQLite + cache) | — |
| Tabela NCM | — (validação antes de emitir: A12) | guarda, valida no cadastro de produto, busca | — |
| Numeração série/número | — | ✔ (transacional) | — |
| Estados da nota, XMLs, eventos, histórico | — | ✔ | — |
| Detectar falha de comunicação | ✔ (classifica o erro) | decide a **política** de contingência | — |
| Retransmissão, reconciliação, prazos | — | ✔ (workers) | — |
| Cupom NFC-e | gera dados, linhas formatadas e PDF | entrega (resposta da emissão e `/cupom`), com a largura configurada no caixa | **traduz as linhas para ESC/POS e imprime** |
| DANFE NF-e | gera o PDF | serve o PDF | exibe/imprime |
| Certificado A1 | carrega e usa | guarda **cifrado**, alerta vencimento | — |
| Autenticação | — | token no header | envia o token |

---

## 2. Stack

| Área | Crates |
|---|---|
| HTTP | `axum`, `tokio`, `tower-http` (trace, limite de corpo, timeout, CORS) |
| Banco | `sqlx` (sqlite, migrate, macros), modo WAL |
| Cache | `moka` (`future::Cache`, limite em bytes) para o `Provedor` |
| Compressão | `flate2` (gzip nível 6, Rust puro) para XMLs e comunicações (A17) |
| Config e CLI | `dotenvy`, `clap` |
| Serialização | `serde`, `serde_json`, `rust_decimal` (valores como **string** no JSON) |
| Logs | `tracing`, `tracing-subscriber`, `tracing-appender` (rotação diária em `storage/logs`) |
| Segurança | `subtle` (comparação em tempo constante), `aes-gcm` (segredos em repouso), `rand` |
| Utilidades | `uuid`, `zip` (exportação) |
| Serviço Windows | `windows-service` |
| Fiscal | `dfe = { path = "../DFe-Lib", features = ["nfce", "nfe", "danfe-pdf"] }` (traz a libxml2 para o XSD) |

---

## 3. Estrutura de pastas

```
DFe-API/
├── Cargo.toml                      # bin `dfe-api`; depende de dfe = { path = "../DFe-Lib" }
├── .env.example                    # versionado; o .env real não
├── .gitignore                      # .env, storage/
├── README.md
├── docs/
│   ├── plano.md
│   ├── banco.md
│   ├── endpoints.md
│   ├── storage.md
│   └── decisoes-em-aberto.md
├── migrations/                     # sqlx migrate, embutidas no binário
│   ├── 0001_referencia.sql         # ufs, municipios, paises, cfops, ncms, webservices, ibpt, cclass_trib, aliquotas_ibscbs…
│   ├── 0002_emissor.sql            # emitentes, certificados, series, caixas, autorizados_xml
│   ├── 0003_cadastros.sql          # clientes, enderecos, unidades, perfis_tributarios, produtos, formas_pagamento, servicos
│   ├── 0004_vendas.sql             # vendas, venda_itens, venda_pagamentos
│   ├── 0005_fiscal.sql             # contingencias, notas, nota_itens, notas_historico, eventos_fiscais, inutilizacoes, xmls
│   └── 0006_operacao.sql           # configuracoes, tarefas, idempotencias, comunicacoes, sefaz_status, alertas
├── dados/                          # fonte versionada do banco inicial (`preparar-banco`, §7.10); não vai no pacote de instalação
│   ├── ORIGEM.md                   # fonte, formato e situação de cada arquivo; pendências
│   ├── tabelas.csv                 # manifesto: tabela, arquivo, versão e fonte
│   ├── ufs.csv                     # IBGE + autorizadores (sped-nfe) + SVC
│   ├── municipios.csv              # IBGE (5.571)
│   ├── paises.csv                  # BACEN
│   ├── cfops.csv                   # CONFAZ, Ajuste SINIEF 03/22
│   ├── ncm.json                    # JSON oficial do Siscomex (Tabela_NCM_Vigente_AAAAMMDD.json)
│   ├── webservices.csv             # sped-nfe (NF-e/NFC-e, QR Code e consulta por UF) + Sefin Nacional
│   ├── aliquotas_ibscbs.csv        # 2026: CBS 0,9% / IBS 0,1%
│   ├── cclass_trib.csv             # planilha oficial do cClassTrib (SVRS/Conformidade Fácil)
│   ├── servicos_nacionais.csv      # cTribNac da NFS-e (lista anexa à LC 116, portal da NFS-e)
│   ├── ibpt/                       # CSV oficial por UF (De Olho no Imposto)
│   └── ferramentas/gerar_dados.py  # gera os CSVs a partir das fontes (só biblioteca padrão; --so escolhe as tabelas)
├── src/
│   ├── main.rs                     # CLI (clap): servir | migrar | preparar-banco | atualizar-referencia <arquivo.db>
│   │                               #      | gerar-token | gerar-chave | importar <tabela> <arquivo>
│   │                               #      | conferir-banco <arquivo.db> | instalar-servico | desinstalar-servico
│   ├── lib.rs                      # módulos da aplicação (os testes de integração usam a biblioteca)
│   ├── servidor.rs                 # banco + rotas + workers, da subida à parada
│   ├── servico.rs                  # serviço do Windows: instalação, acessos e execução
│   ├── config.rs                   # lê e valida o .env
│   ├── logs.rs                     # console + arquivo diário em DFE_LOGS (mantém 90 dias)
│   ├── texto.rs                    # UTF-8/Windows-1252, normalização para busca, datas
│   ├── estado.rs                   # AppState: pool, Contexto da Lib por emitente, canais dos workers, canal SSE
│   ├── erro.rs                     # ErroApi → application/problem+json
│   ├── seguranca/
│   │   ├── mod.rs
│   │   ├── token.rs                # middleware Authorization: Bearer
│   │   ├── host.rs                 # valida o Host (anti DNS-rebinding; mais de um Host → 403)
│   │   └── cripto.rs               # AES-256-GCM para certificado, senha, CSC, CSRT
│   ├── db/
│   │   ├── mod.rs                  # pool, PRAGMAs, migrações
│   │   ├── tipos.rs                # enumerações guardadas como texto
│   │   ├── inicial.rs              # gera o banco inicial, copia na 1ª execução, atualiza por pacote
│   │   ├── compressao.rs           # gzip com limite de tamanho na leitura
│   │   ├── referencia/             # importação das tabelas de referência (formatos, transação, tabelas_versoes)
│   │   ├── escala.rs               # Escala4 (INTEGER) ⇄ Decimal
│   │   └── repositorio/            # um arquivo por agregado: emitentes, clientes, produtos, perfis, caixas, vendas, notas…
│   │                               #   cadastro.rs = CRUD genérico; validacao.rs = junta os erros de campo
│   ├── provedor/                   # implementação dos traits da Lib
│   │   ├── mod.rs                  # ProvedorSqlite
│   │   ├── cache.rs                # cache em memória com limite em bytes (§7.11)
│   │   ├── localidades.rs
│   │   ├── webservices.rs
│   │   └── tributarias.rs
│   ├── tempo.rs                    # UTC no banco, fuso configurado nas respostas
│   ├── dominio/                    # regras da API (orquestração)
│   │   ├── configuracoes.rs        # parâmetros de negócio (tabela `configuracoes`)
│   │   ├── tributacao.rs           # perfil tributário → tributação da Lib
│   │   ├── simulacao.rs            # simulação dos tributos de um perfil
│   │   ├── numeracao.rs            # reserva transacional de série/número
│   │   ├── montagem.rs             # venda/payload + cadastros + perfil tributário → entidade Nota da Lib
│   │   ├── contexto.rs             # Contexto da Lib por emitente (em memória) + registro das comunicações
│   │   ├── avulsa.rs               # emissão sem venda (catálogo do PDV)
│   │   ├── nfe.rs                  # NF-e avulsa ou da venda
│   │   ├── nfse.rs                 # NFS-e: emissão, reconciliação e cancelamento
│   │   ├── reemissao.rs            # corrigir e reemitir, ou descartar, a nota rejeitada
│   │   ├── emissao.rs              # verificar → reservar → preparar → assinar → VALIDAR (XSD) → PERSISTIR → transmitir
│   │   ├── contingencia.rs         # política de entrada/saída
│   │   ├── reconciliacao.rs        # notas incertas, duplicidade, substituição (110112)
│   │   ├── eventos.rs              # envio de eventos e efeito deles na nota
│   │   ├── cancelamento.rs         # nota e venda
│   │   ├── inutilizacao.rs         # manual + lacunas
│   │   ├── alertas.rs, notificacoes.rs   # alertas e notificações em tempo real
│   │   ├── documentos.rs           # cupom NFC-e (dados/linhas/PDF), DANFE NF-e (PDF) e comprovante não fiscal (Formatador da Lib)
│   │   ├── backup.rs               # cópia íntegra do banco (VACUUM INTO)
│   │   ├── relatorios.rs           # faturamento e tributos do período
│   │   └── exportacao.rs           # ZIP de XMLs para o contador
│   ├── worker/
│   │   ├── mod.rs                  # agendador tokio + desligamento gracioso
│   │   ├── fila.rs                 # executa a tabela `tarefas`
│   │   ├── sincronizador.rs        # transmite notas em contingência
│   │   ├── reconciliador.rs        # resolve notas incertas
│   │   ├── monitor_sefaz.rs        # status do serviço / saída de contingência
│   │   └── manutencao.rs           # backup, limpeza, alertas
│   └── rotas/
│       ├── mod.rs                  # Router /v1 + middlewares
│       ├── extrair.rs              # corpo JSON, query, id e paginação com erro em problem+json
│       ├── referencia.rs           # consultas às tabelas de referência (/v1/ncms, /v1/municipios…)
│       ├── sistema.rs
│       ├── notificacoes.rs         # SSE /v1/notificacoes e alertas
│       ├── sefaz.rs
│       ├── emitentes.rs            # emitentes, CSC, certificados, séries, autXML
│       ├── cadastros.rs            # rotas CRUD genéricas
│       ├── comercial.rs            # clientes, produtos, unidades, formas, perfis, serviços, caixas
│       ├── tabelas.rs
│       ├── vendas.rs
│       ├── emissao.rs              # rotas que emitem: finalizar venda, NFC-e avulsa, reemitir
│       ├── idempotencia.rs         # Idempotency-Key
│       ├── notas.rs
│       ├── inutilizacoes.rs
│       ├── eventos.rs
│       ├── tarefas.rs
│       └── relatorios.rs
├── scripts/gerar-release.ps1       # executável release + cópias do banco em target/
├── tests/
│   ├── comum/                      # app com SQLite temporário; sefaz.rs = ClienteHttp falso (SEFAZ simulada)
│   ├── autenticacao.rs
│   ├── banco_inicial.rs            # 1ª execução, migrações por cima, atualização por pacote
│   ├── importacao.rs               # cada formato, erros por linha, transação, dados reais de dados/
│   ├── provedor.rs                 # consultas contra o banco inicial + cache
│   ├── consultas.rs                # rotas das tabelas de referência
│   ├── emitentes.rs, cadastros.rs, configuracoes.rs
│   ├── vendas.rs
│   ├── emissao.rs                  # inclui o cupom em linhas na resposta e a numeração concorrente
│   ├── reemissao.rs, nfe.rs, nfse.rs
│   ├── servico.rs, servidor.rs     # serviço do Windows; o servidor com porta aberta
│   ├── notificacoes.rs, cancelamento.rs, inutilizacao.rs, relatorios.rs, manutencao.rs
│   ├── sincronizacao.rs            # transmissão das pendentes, monitor da SEFAZ, retomada depois de queda
│   ├── contingencia.rs
│   └── reconciliacao.rs
└── storage/                        # criado em runtime (fora do git); raiz configurável
    ├── db/banco.db                 # copiado do banco inicial na 1ª execução; + banco.db-wal / banco.db-shm
    ├── backups/
    ├── logs/
    └── exportacoes/                # ZIPs temporários
```

---

## 4. Configuração (`.env`)

O `.env` é procurado **no diretório do executável** (o serviço não depende do diretório atual). Caminhos relativos são resolvidos a partir dele. Alterações no `.env` exigem **reiniciar o serviço**.

| Variável | Padrão | Descrição |
|---|---|---|
| `DFE_HOST` | `127.0.0.1` | Interface de escuta. Valor ≠ loopback gera aviso no log |
| `DFE_PORTA` | `8750` | Porta HTTP |
| `DFE_TOKEN` | **obrigatório** | Token de acesso, ≥ 32 caracteres (`dfe-api gerar-token`). Sem ele o servidor **não sobe** |
| `DFE_CHAVE_MESTRA` | **obrigatório** | 32 bytes em base64 (`dfe-api gerar-chave`) para cifrar certificado, senhas, CSC e CSRT |
| `DFE_STORAGE` | `storage` | Raiz de armazenamento |
| `DFE_BANCO` | `storage/db/banco.db` | Arquivo SQLite |
| `DFE_BANCO_INICIAL` | `banco-inicial.db` | Banco inicial (ao lado do executável, ver A11), copiado para `DFE_BANCO` quando ele não existe (§7.10) |
| `DFE_CACHE_MB` | `16` | Limite de memória do cache do `Provedor` (§7.11) |
| `DFE_BACKUPS` | `storage/backups` | |
| `DFE_LOGS` | `storage/logs` | |
| `DFE_LOG_NIVEL` | `info` | `trace`…`error` |
| `DFE_HOSTS_PERMITIDOS` | `localhost,127.0.0.1,[::1]` | Valores aceitos no header `Host` |
| `DFE_CORS_ORIGENS` | *(vazio = CORS desligado)* | Origens permitidas (ex.: PDV web/Electron) |
| `DFE_LIMITE_CORPO_KB` | `1024` | Limite do corpo da requisição (upload de certificado e tabelas usa limite próprio) |

Parâmetros de **negócio** (timeouts SEFAZ, intervalos dos workers, contingência automática, prazos, opções do cupom…) ficam na tabela `configuracoes` e mudam via `PATCH /v1/configuracoes`, sem reiniciar.

---

## 5. Segurança

1. **Só loopback por padrão** (`127.0.0.1`).
2. **Token obrigatório** em todas as rotas (exceto `GET /v1/saude`, que só responde `{"status":"ok"}`): `Authorization: Bearer <DFE_TOKEN>`.
   - Comparação em tempo constante (`subtle`); resposta `401` genérica; o token **nunca** vai para log.
   - Rotação: trocar no `.env` e reiniciar o serviço.
3. **Validação do `Host`** contra `DFE_HOSTS_PERMITIDOS`, contra DNS-rebinding (página web maliciosa apontando para 127.0.0.1).
4. **CORS desligado** por padrão; quando ligado, só as origens listadas.
5. **Segredos em repouso cifrados** (AES-256-GCM com `DFE_CHAVE_MESTRA`): `.pfx` (BLOB no banco), senha do certificado, CSC, CSRT. Campos **somente escrita**: a API nunca os devolve.
   - Perder a `DFE_CHAVE_MESTRA` exige reenviar o certificado e o CSC. O backup do banco sozinho não expõe segredos.
6. **Limites:** tamanho de corpo (`DFE_LIMITE_CORPO_KB`), 120 s por requisição e 16 emissões simultâneas (as demais esperam a vez).
7. **Logs sem dados sensíveis:** sem token, senha, CSC nem XML completo no log de aplicação (XML só nas tabelas próprias).
8. **Arquivo `.env` e pasta `storage/`** com ACL restrita ao sistema, aos administradores e à conta do serviço, que só lê o `.env` (feita pelo `instalar-servico`, §8.1).

---

## 6. Modelo de estados da nota

```
                ┌──────────────── reemitir (corrigida) ───────────────┐
                ▼                                                     │
criada ──▶ assinada ──▶ transmitindo ──┬──▶ autorizada ──┬──▶ cancelada            (110111)
   │       (XSD ok)                    │                  └──▶ substituida         (110112, NFC-e)
   │                                   ├──▶ rejeitada ─────┬──▶ (reemitir) ───────┘
   └── falha no XSD ──▶ rejeitada      │                    └──▶ descartada ──▶ inutilizada
       (local, sem cStat)              ├──▶ denegada                               (número consumido)
                                       ├──▶ contingencia ──▶ transmitindo ──▶ autorizada | rejeitada
                                       └──▶ incerta ──▶ (reconciliação) ──▶ autorizada | substituida | inutilizada
```

- Toda transição grava uma linha em `notas_historico` (de, para, cStat, motivo).
- **`assinada` só existe com XSD válido e é persistida antes de transmitir.** Se o processo cair no meio, o worker retoma a partir do XML salvo; nada se perde.
- Falha no XSD indica **bug no leiaute ou dado fora do padrão que escapou das regras**: a nota fica `rejeitada` localmente (sem cStat, `motivo` com o erro do XSD), gera alerta crítico e pode ser corrigida (`/reemitir`) ou descartada (`/descartar` → inutilização).

---

## 7. Fluxos principais

### 7.1 Emissão de NFC-e (PDV finaliza venda)

1. Valida o payload (400 com lista de campos) e verifica o `Idempotency-Key` (ver [endpoints](endpoints.md)).
2. Monta a entidade e chama **`ctx.verificar(&nota)`** (regras + Provedor, sem número). Erro → `400`, **nenhum número consumido**. NCM inexistente ou fora de vigência também é barrado aqui (onde: A12).
3. **Transação curta:** reserva o número (`UPDATE series SET proximo_numero = proximo_numero + 1 … RETURNING`), cria a nota `criada` com o **snapshot** (`payload` JSON da entidade da Lib). Commit.
4. Lib: `preparar` → `gerar_xml` → `assinar` → **`validar` (XSD obrigatório)**. Grava o XML validado e passa para `assinada`. Commit.
5. Se houver **contingência ativa** para o emitente/modelo, pula para 7.2 sem tentar a SEFAZ.
6. `autorizar` com timeout curto (`timeout_nfce_ms`, padrão 5 s):
   - `Autorizada` → grava `procNFe`, `autorizada`.
   - `Rejeitada` → `rejeitada` (422 para o PDV, com cStat/motivo; pode corrigir e `reemitir` com o mesmo número).
   - `Denegada` → `denegada` (número consumido).
   - `Duplicidade` → tarefa `reconciliar` (consulta pela chave).
   - `Err(e)` de comunicação (menos SOAP Fault e consumo indevido) e contingência automática ligada → 7.2.
7. Responde `201` com a situação final (`autorizada` ou `contingencia`) e o **`cupom` em linhas formatadas** na largura do caixa (`caixas.cupom_colunas` / `cupom_colunas_condensado`), pronto para o PDV imprimir. `cupom: "dados"` troca para o JSON de dados; `cupom: "nenhum"` omite.

### 7.2 Entrada em contingência off-line (NFC-e)

| Erro de comunicação | A nota original… | Ação |
|---|---|---|
| **Não chegou** (`Conexao`, `Tls`) | não existe na SEFAZ | **Mesmo número**: `contingencia_offline` (nova chave por causa do `tpEmis`), reassina, **valida no XSD**, grava como `contingencia` |
| **Talvez tenha chegado** (`Timeout`, 5xx, resposta inválida) | pode ter sido autorizada | Original → `incerta`; **reserva número novo** para a substituta em contingência (`substituta_id`); a reconciliação resolve depois |

Em ambos os casos: abre (ou reaproveita) o registro em `contingencias` (início, motivo ≥ 15 caracteres), gera o cupom (linhas) com as mensagens de contingência e as vias exigidas e devolve `201` com `situacao: "contingencia"`. **O caixa não fica parado.**

### 7.3 Sincronizador (worker)

- A cada `intervalo_sincronizacao_s` (padrão 30 s), **só quando há notas em `contingencia`**, transmite as mais antigas primeiro, uma a uma (NFC-e síncrona).
- Resultado `Autorizada` → `autorizada` + notificação SSE `nota.autorizada`. `Rejeitada` → `rejeitada` + **alerta crítico** (o consumidor já levou o cupom: a correção é manual, mantendo número e chave e alterando só o que o MOC permite). `Duplicidade` → reconciliar.
- Alerta de **prazo**: `prazo_contingencia_h` (padrão 24 h, configurável por UF); avisos a 50% e 80% do prazo.

### 7.4 Reconciliador (worker)

Para cada nota `incerta`, consulta pela chave (`consultar_situacao`):

| Retorno | Tem substituta? | Ação |
|---|---|---|
| Autorizada | sim | Espera a substituta ser autorizada → evento **110112 (cancelamento por substituição)** na original → `substituida` |
| Autorizada | não | `autorizada` (só faltava o protocolo) → notificação SSE `nota.autorizada` |
| Inexistente (217) | sim | Espera 5 min (a SEFAZ pode estar atrasada), consulta de novo e **inutiliza** o número da original → `inutilizada` |
| Inexistente (217) | não | Retransmite o mesmo XML validado |
| Falha de comunicação | — | Mantém `incerta`, backoff exponencial (30 s a 1 h); alerta `nota_incerta` na 5ª tentativa |

A consulta, o 110112 e a inutilização são tarefas da fila (§8), visíveis em `/v1/tarefas`. O reconciliador só cria as que faltam. Se a SEFAZ recusar o 110112 ou a inutilização, a tarefa fica `falhou`, com alerta crítico: alguém precisa decidir.

Duplicidade com **outra** chave (539) não se resolve consultando: a nota fica `rejeitada`, com alerta crítico `numero_duplicado`.

### 7.5 NF-e (55)

- Preferir autorização **síncrona**; se a UF responder com recibo → tarefa `consultar_recibo`.
- **Sem troca automática para SVC com nota incerta:** primeiro consulta. A SVC (AN/RS) é ativada pelo monitor (a SEFAZ da UF respondeu 108 ou 109, serviço paralisado) ou manualmente. Falha de conexão não ativa: pode ser a internet da loja.
- No v1, eventos de NF-e = **cancelamento + CC-e**; os demais eventos RTC entram sob demanda.
- DANFE A4 em PDF via `GET /v1/notas/{id}/danfe`.

### 7.6 Cancelamento

`POST /v1/notas/{id}/cancelar` → só para `autorizada`. Se a nota ainda está em `contingencia`, cria tarefas encadeadas: **transmitir → cancelar**. Prazo de cancelamento por UF/modelo validado antes de enviar.

### 7.7 Inutilização

- Manual (`POST /v1/inutilizacoes`) para faixas.
- Automática (configurável) para notas `descartada` e para os números das originais `incerta` inexistentes.
- `GET /v1/series/{id}/lacunas` lista números reservados e não resolvidos.

### 7.8 Cupom e DANFE

- **NFC-e:** o cupom em **linhas formatadas** vai na resposta da emissão. `GET /v1/notas/{id}/cupom?formato=linhas|dados|pdf` devolve de novo (reimpressão) ou em PDF 80 mm (e-mail). É sempre gerado a partir do **XML salvo** (autorizado ou em contingência), nunca do payload, para refletir exatamente o documento fiscal.
- **Largura:** cada caixa guarda `cupom_colunas` (80 mm ≈ 48, 58 mm ≈ 32) e `cupom_colunas_condensado` (80 mm ≈ 64, ou nulo); a requisição pode sobrescrever com `colunas`/`colunas_condensado`.
- **Comprovante não fiscal** (pré-conta): mesmas linhas formatadas, montadas pela API com o `Formatador` da Lib.
- **NF-e:** `GET /v1/notas/{id}/danfe` → PDF.
- **NFS-e:** o DANFSe ainda não é gerado (`409`): o ADN deixou de fornecer o PDF, que agora cabe ao emissor (A22).
- A API **não imprime**: não há cadastro de impressoras nem comunicação com dispositivos.

### 7.9 Notificações (SSE)

`GET /v1/notificacoes` mantém um stream com `nota.<situação>` (`nota.autorizada`, `nota.rejeitada`, `nota.contingencia`…), `contingencia.aberta`, `contingencia.encerrada` e `alerta.criado`. Serve, por exemplo, para o PDV saber quando uma nota emitida em contingência foi autorizada. Quem não está conectado na hora perde a notificação: ao conectar, o PDV consulta `/v1/notas/pendentes` e `/v1/alertas`.

### 7.10 Banco inicial

A aplicação é distribuída com um SQLite **já preparado**, com todas as tabelas de referência importadas. A instalação nova não importa nada.

**Geração** (na hora de gerar a versão): `dfe-api preparar-banco --dados dados/ --saida banco-inicial.db`

1. Cria o banco com `auto_vacuum = INCREMENTAL` (só pode ser definido antes de criar as tabelas).
2. Aplica todas as migrações.
3. Importa todas as tabelas de referência de `dados/`, inclusive o NCM, com o mesmo código do `/v1/tabelas/{t}/importar`.
4. Grava `tabelas_versoes` e roda `ANALYZE` + `VACUUM`.

O arquivo só tem dados de referência: nenhum emitente, segredo ou venda. Fica num arquivo único (journal `DELETE`), registra a geração em `configuracoes.banco_inicial` e as tabelas vêm do manifesto `dados/tabelas.csv`. Com os dados de 09/12/2026: 65 MB (o IBPT das 27 UFs é quase tudo), gerado em cerca de 2 s.

**Primeira execução** (`servir`, `migrar`, `importar` e `atualizar-referencia` passam pelo mesmo caminho):

- Se `DFE_BANCO` não existe, confere o banco inicial (`PRAGMA quick_check` e migrações conhecidas com o mesmo checksum), copia para um arquivo temporário, força a gravação em disco e renomeia (cópia atômica). Depois, o `sqlx migrate` aplica só as migrações mais novas que o banco inicial.
- Se o banco inicial tiver uma migração que o binário não conhece (ou com checksum diferente), o serviço não sobe.
- Um banco existente **nunca** é sobrescrito. Se ele foi criado com outra versão das migrações, o serviço não sobe, e a mensagem diz qual arquivo é e como resolver.
- `dfe-api conferir-banco <arquivo.db>` faz a mesma conferência sem subir o serviço (código de saída 2 = outra versão).
- Sem banco e sem banco inicial, o serviço não sobe e diz qual arquivo falta.

**Atualização da referência numa instalação existente:** o mesmo arquivo serve de pacote.

- `dfe-api atualizar-referencia <arquivo.db>` ou `POST /v1/tabelas/atualizar`.
- Confere o pacote como o banco inicial e o anexa. Para cada tabela com versão diferente em `tabelas_versoes` (e as mesmas colunas), troca o conteúdo pelo do pacote.
- Tudo numa transação, com `PRAGMA defer_foreign_keys = ON`: se sumir um município que ainda é usado, a atualização inteira é desfeita.
- No fim, limpa o cache do `Provedor` (§7.11).

A importação de **uma** tabela a partir do arquivo oficial (CSV/JSON) continua para o IBPT (semestral) e o NCM (a cada resolução Gecex). Importar o NCM gera o alerta `ncm_invalido` para produtos ativos com NCM fora de vigência.

### 7.11 Cache do Provedor

A Lib consulta o `Provedor` a cada nota e item, quase sempre com as mesmas chaves (os mesmos NCMs do cardápio, o mesmo município, os mesmos endpoints). O `ProvedorSqlite` responde de um cache em memória antes de ir ao SQLite.

- **Crate:** `moka` (`future::Cache`, descarte TinyLFU). Um cache único, com limite em **bytes** (peso calculado por entrada), definido por `DFE_CACHE_MB` (padrão 16).
- **Chaves sem data:** `Uf`, `Municipio{codigo}`, `BuscaMunicipio{uf, nome_busca}`, `Pais`, `Endpoint{orgao, modelo, ambiente, servico}`, `Ibpt{uf, codigo, ex}`, `ClassTrib{codigo}`, `Aliquotas{municipio}`, `Ncm{codigo}`.
  - O valor guarda **todas as vigências** da chave, e o filtro pela data da nota é feito em memória.
  - Assim, a mesma entrada atende a venda de hoje e a retransmissão de uma contingência de ontem, sem expirar por data.
- **Ausência também vai para o cache** (ex.: NCM sem IBPT). Erros (`Indisponivel`, banco ocupado) não vão.
- **Sem expiração por tempo:** a referência só muda por importação ou atualização (§7.10), e ambas limpam o cache inteiro depois do commit.
- **Pré-aquecimento** em segundo plano, ao subir e depois de importar, sem atrasar a subida:
  - as UFs;
  - os endpoints do ambiente de cada emitente ativo;
  - as alíquotas do município de cada emitente;
  - o NCM e o IBPT dos produtos ativos.
- **Diagnóstico:** `GET /v1/sistema` mostra `cache: {entradas, bytes, limite_bytes, acertos, faltas}`.

### 7.12 Armazenamento dos XMLs

- XMLs (`xmls.conteudo`) e corpos de comunicação (`comunicacoes.requisicao/resposta`) são gravados em **gzip nível 6** (`flate2`, `Compression::default()`), decisão A17.
  - **Por que gzip:** é universal, e qualquer sistema (PHP, Delphi, Java, `gunzip`) lê o blob direto do banco. Sem dicionário, o zstd comprime o mesmo (~54%, medido em [`storage.md`](storage.md)), e o dicionário por emitente, que era a vantagem dele, foi descartado.
  - **Por que nível 6:** o nível 9 ganha só 0,3 ponto percentual e é mais lento.
  - **Formato gzip** (não zlib nem DEFLATE puro): abre com `gunzip`, e o CRC32 do próprio gzip confere a integridade.
- A leitura descomprime com a coluna `tamanho` como limite de memória: um blob corrompido ou maior que o gravado falha sem estourar a memória.
- O `sha256` é do XML descomprimido e é conferido na exportação.
- Em aberto: descarte do `assinado` depois da autorização (A13), arquivo morto anual (A14), snapshot comprimido (A15) e cópia em nuvem (A16).

### 7.13 NFS-e Nacional

- O *snapshot* da nota é a DPS, e o número da nota é o da DPS. O número da NFS-e e a chave (50 dígitos) são dados pela Sefin e só existem depois da autorização: `motivo` = "NFS-e nº N" e `protocolo` = número do DFSe.
- **Não há contingência.** A DPS que não chegou fica `assinada`, e o sincronizador envia de novo o mesmo XML. Sem resposta (timeout, HTTP 5xx ou resposta inválida), fica `incerta`.
- O reconciliador consulta pela identificação da DPS (`GET /dps/{id}`), que não depende da chave. Achou: baixa a NFS-e e autoriza. Não achou: envia a mesma DPS de novo. Reenviar não duplica a nota, porque a Sefin recusa DPS repetida (E0014), e essa recusa leva de volta à consulta.
- Rejeitada: `/reemitir` com `correcoes` sobre a DPS, no mesmo número.
- Cancelamento pelo evento 101101. Para trocar uma nota, emite-se outra com `substituicao`, e a antiga fica `substituida`.

---

## 8. Workers

| Worker | Intervalo padrão | Função |
|---|---|---|
| `fila` | contínuo (notificação + varredura a cada 1 s) | Executa `tarefas` com backoff exponencial (transmitir, consultar recibo, reconciliar, cancelar, substituir, inutilizar, eventos, backup) |
| `sincronizador` | 30 s (só com contingência pendente) | Transmite notas em `contingencia`, alerta prazo |
| `reconciliador` | 60 s | Resolve notas `incerta` (§7.4) |
| `monitor_sefaz` | 5 min normal / 60 s em contingência | Status do serviço por UF/modelo; **sai da contingência** após N sucessos seguidos; respeita intervalo mínimo (evita cStat 656, consumo indevido) |
| `manutencao` | diário (horário configurável; se o computador estava desligado, assim que ele liga) | Backup (`VACUUM INTO`), limpeza (`comunicacoes`, `idempotencias`, logs) seguida de `PRAGMA incremental_vacuum`, alerta de certificado a ≤ 30 dias do vencimento, alerta de lacunas de numeração, alerta `ncm_invalido` depois de importar o NCM |

Desligamento gracioso: termina a tarefa em andamento e grava o estado antes de sair.

### 8.1 Serviço do Windows

`dfe-api instalar-servico`, num terminal de administrador, instala o serviço `dfe-api` e o inicia (`--nao-iniciar` só instala). Repetir o comando atualiza a instalação.

- **Início:** automático, com a máquina.
- **Falha:** o Windows reinicia o serviço depois de 5 s, 30 s e, daí em diante, 60 s. Vale para o processo que cai e para o que para por erro.
- **Conta:** `NT SERVICE\dfe-api`, conta virtual sem senha e sem privilégios de administrador.
- **Acessos:** `.env` e `storage/` deixam de herdar os da pasta de cima e ficam só com o sistema, os administradores (tudo) e o serviço (ler o `.env`, alterar o `storage/`). O `DFE_STORAGE` precisa ser uma pasta só do dfe-api: raiz de disco ou pasta que contenha o executável, o Windows ou o perfil do usuário é recusada. Banco, backups e logs configurados fora do `storage/` só ganham o acesso do serviço, com um aviso.
- **Parada:** `sc stop dfe-api` ou o desligamento da máquina fazem o desligamento gracioso.
- **Conferência:** antes de registrar o serviço, confere o `.env`, a pasta `storage/` e se o banco (ou o banco inicial) serve para o executável. Se algo não serve, recusa sem instalar.
- **Remoção:** `dfe-api desinstalar-servico` para e remove o serviço; o `.env` e os dados ficam.

---

## 9. Etapas de implementação

✅ = concluída (testes passando e binário release gerado).

| # | Situação | Etapa | Depende da Lib | Pronto quando |
|---|---|---|---|---|
| F0 | ✅ | Fundação: config, segurança (token/Host/CORS), erros, logs, `/v1/saude`, `/v1/sistema` | — | Sobe só com `.env` válido; 401 sem token; testes de autenticação |
| F1 | ✅ | Banco: migrações, `Escala4`, compressão gzip, `preparar-banco` (com NCM), cópia na 1ª execução, importação por tabela, atualização por pacote | — | `preparar-banco` gera o banco inicial a partir de `dados/`; instalação nova sobe copiando-o, sem importar nada; `/v1/tabelas` lista versões |
| F2 | ✅ | `ProvedorSqlite` com cache | E2 (traits) | Testes do Provedor contra o banco inicial (UF, município, endpoint, cClassTrib, alíquotas, NCM) e do cache (§10) |
| F3 | ✅ | Emissor e cadastros: emitentes, certificados (cifrados), séries, caixas, clientes, produtos, perfis tributários, formas | — | CRUDs completos; upload de `.pfx` valida titular/validade |
| F4 | ✅ | Vendas + emissão NFC-e normal + cupom (linhas, dados, PDF) | E5, E6 (cupom) | Venda finalizada e autorizada em homologação com o cupom em linhas na resposta; numeração concorrente sem buracos nem duplicatas |
| F5 | ✅ | Contingência, sincronizador, reconciliador, monitor | E6 | Testes com SEFAZ simulada: não chegou / timeout / duplicidade / 217 / 110112 |
| F6 | ✅ | Notificações SSE e alertas | — | PDV de teste recebe `nota.autorizada` de nota que estava em contingência |
| F7 | ✅ | Eventos (cancelamento), inutilização, exportação, relatórios | E5 | Cancelamento, inutilização e ZIP do contador |
| F8 | ✅ | NF-e 55 (SVC, CC-e, DANFE PDF) | E7 | Venda a CNPJ e devolução autorizadas |
| F9 | ✅ | NFS-e Nacional | E8 | Emissão, reconciliação, substituição e cancelamento com a Sefin simulada; DPS autorizada na produção restrita (pendente, ver abaixo) |
| F10 | ✅ | Instalação como serviço do Windows (`instalar-servico`) | — | Inicia com a máquina; reinicia sozinho após falha; ACL de `.env` e `storage/` |
| F11 | ✅ | Documentação da API ([`docs/api/`](api/inicio.md)), versão para LLMs (`llms.txt` e `llms-full.txt`), README e release no GitHub | — | Os exemplos rodam; uma tag `v*` publica o `.zip` |

Fora do v1 (endpoint já desenhado): envio da nota por e-mail.

F4, F5, F7, F8 e F9 foram testadas com a SEFAZ e a Sefin **simuladas** (§10). Falta repetir em homologação (NFC-e e NF-e) e na produção restrita (NFS-e), com o certificado do emitente.

---

## 10. Testes

- **Integração HTTP** com SQLite temporário e `ClienteHttp` falso (SEFAZ simulada com cenários: autoriza, rejeita, timeout, conexão recusada, duplicidade, 217, 656).
- **Concorrência de numeração:** N tarefas emitindo na mesma série → números contíguos e únicos.
- **Queda no meio:** matar o processo entre `assinada` e `autorizada` → ao subir, o worker retoma.
- **Cupom:** resposta de emissão (normal e contingência) valida contra o JSON Schema de linhas publicado pela Lib; `/cupom?formato=pdf` devolve `application/pdf` válido.
- **Banco inicial:** sobe a partir dele; aplica só as migrações mais novas; não sobrescreve banco existente; recusa banco inicial mais novo que o binário; atualização por pacote desfaz tudo se um município usado sumir.
- **Cache:** acerto na segunda consulta; limite em bytes respeitado; limpeza ao importar; mesma entrada atende datas diferentes; erro do banco não fica no cache.
- **Compressão:** comprime e descomprime mantendo o mesmo `sha256`; blob corrompido falha sem estourar memória.
- **NCM:** importação do JSON do Siscomex guarda só os códigos de 8 dígitos, com a descrição completa; produto com NCM inválido é recusado.
- **Homologação real** (`--ignored`) com certificado de teste do usuário.

---

## 11. Decisões

Tomadas. As pendentes estão em [`decisoes-em-aberto.md`](decisoes-em-aberto.md) (A10 em diante).

- SQLite em WAL com **`synchronous=FULL`** (fiscal: o XML assinado precisa sobreviver a queda de energia). O `storage.md` sugeria `NORMAL`; confirmação em A10.
- **Banco inicial preparado:** a aplicação é distribuída com as tabelas de referência já importadas; a primeira execução não importa nada (§7.10).
- **Tabela NCM oficial** (Siscomex), só com os códigos de 8 dígitos e a descrição completa; valida o cadastro de produto.
- **Cache do `Provedor`** em memória, com limite em bytes e limpeza a cada importação (§7.11).
- Datas operacionais em **UTC** (`...Z`, ordenáveis como texto); a data fiscal com fuso fica no XML/snapshot.
- Valores no JSON como **string decimal** (`"12.50"`), nunca número de ponto flutuante.
- Toda emissão aceita **`Idempotency-Key`**; vendas também por `referencia_externa`.
- Nota guarda o **snapshot** da entidade usada para gerar o XML: mudanças posteriores no cadastro não afetam reemissão nem auditoria.
- **Contingência NFC-e:** mesmo número quando a nota comprovadamente não chegou; **número novo + 110112/inutilização** quando a situação é incerta (§7.2).
- **XSD obrigatório** antes de persistir/transmitir (inclusive em contingência); `verificar` antes de reservar número.
- **Sem impressão e sem ESC/POS na API:** cupom NFC-e em linhas formatadas (padrão), dados ou PDF 80 mm; DANFE NF-e em PDF.
- **A1** XML na tabela `xmls` (BLOB gzip, §7.12): transição de estado e XML na mesma transação; backup único.
- **A2** Valores no SQLite como `INTEGER` com 4 casas implícitas (×10.000).
- **A3** Esquema multi-emitente desde o início, por dois casos: **troca de CNPJ** (a nota é do CNPJ que a emitiu, então o documento de um emitente com notas não muda: cadastra-se outro) e **dois CNPJs na mesma máquina** (matriz e filial). Com um só emitente ativo, o `emitente_id` é sempre opcional.
- **A4** Certificado `.pfx` como BLOB cifrado no banco.
- **A5** `GET /v1/saude` público, só `{"status":"ok"}`.
- **A6** `.env` não é recarregado em execução: mudou, reinicia o serviço.
- **A7** E-mail da nota fora do v1 (endpoint desenhado).
- **A8** NFS-e depois da NFC-e/NF-e (fase F9).
- **A9** Notificações em tempo real via SSE (`GET /v1/notificacoes`).
- **A17** Compressão **gzip nível 6, sem dicionário**: universal, legível por qualquer sistema direto do banco. O zstd só compensaria com dicionário por emitente (~90% contra ~54%, medição no [`storage.md`](storage.md)), que foi descartado.
- **A18** URLs de QR Code e de consulta da NFC-e **por UF**: a DFe-Lib pede `UrlQrCode` e `UrlConsultaChave` com `Orgao::Uf(uf)` do emitente, nunca com o autorizador (as UFs atendidas pela SVRS têm URLs próprias). O banco guarda essas URLs com órgão = sigla da UF. Corrigido na Lib (commit `ab564ad`).
- **A19** Modelos do cClassTrib **exatos**: `ClassificacaoTributaria::modelos` vazio quer dizer "não vale em NF-e nem NFC-e" (antes era "vale em todos"). Na planilha oficial, 53 dos 142 códigos não valem nesses modelos. O `ProvedorSqlite` converte `cclass_trib.documentos` na lista exata. Corrigido na Lib (commit `ee8a4ee`).
- **A20** cClassTrib com **duas descrições**: `descricao` = nome curto da planilha (listas e busca) e `descricao_completa` = texto legal com o artigo da LC 214/2025, como no NCM.
- **A23** Município **pelo nome** nos cadastros (emitente, cliente, destinatário e tomador): o pedido traz `municipio`, e o código IBGE, que o XML exige, é achado pela API. A UF, necessária porque 240 nomes se repetem entre estados, sai do CEP ou do campo opcional `uf`. `municipio_codigo` não é aceito na entrada. `GET /v1/municipios` fica só para autocompletar.
