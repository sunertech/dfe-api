# DFe-API — Plano do Servidor Fiscal Local (Rust)

> **Parte 2 de 2.** A biblioteca fiscal está em [`../../DFe-Lib/docs/plano.md`](../../DFe-Lib/docs/plano.md).
>
> Documentos desta parte:
> - [`plano.md`](plano.md): arquitetura, configuração, segurança, fluxos, workers, etapas e decisões (este arquivo)
> - [`banco.md`](banco.md): esquema SQLite (melhoria do `notavarejo` + tabelas que a Lib pede)
> - [`endpoints.md`](endpoints.md): todos os endpoints (desenho, sem implementação)

> **Nota regulatória (2026):** SAT (SP) e MF-e (CE) foram encerrados em jan/2026. A **NFC-e (65)** é o padrão nacional e tem **contingência off-line nativa (`tpEmis = 9`)**: assina localmente, entrega o cupom com QR Code e transmite depois.

---

## 1. Objetivo

Binário único (`dfe-api`) rodando em `127.0.0.1` na máquina do caixa ou no servidor local do restaurante:

- expõe a DFe-Lib para o PDV/ERP via **HTTP local autenticado por token**;
- mantém **cadastros, vendas, numeração, notas, eventos, XMLs** em **SQLite**;
- implementa o **`Provedor`** da Lib (IBGE, webservices, IBPT, cClassTrib, alíquotas IBS/CBS) sobre o SQLite;
- opera **100% independente da nuvem**, com fila de contingência e retransmissão automática;
- entrega ao PDV o **cupom NFC-e em linhas já formatadas** (JSON com alinhamento, estilo e tipo de linha, na largura da impressora do caixa), o cupom em **dados** (JSON) e em **PDF** (e-mail), e o **DANFE NF-e em PDF**. **Não imprime e não gera ESC/POS**: o PDV só traduz as linhas para a impressora, fora destes projetos.

### Divisão de responsabilidades

| Assunto | DFe-Lib | DFe-API | Fora (PDV/renderizador) |
|---|---|---|---|
| Entidades, cálculo, XML, assinatura, **XSD**, transmissão | ✔ | — | — |
| IBGE, URLs, IBPT, cClassTrib, alíquotas | pede (trait) | **guarda e responde** (SQLite) | — |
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
| Config | `dotenvy` |
| Serialização | `serde`, `serde_json`, `rust_decimal` (valores como **string** no JSON) |
| Logs | `tracing`, `tracing-subscriber`, `tracing-appender` (rotação diária em `storage/logs`) |
| Segurança | `subtle` (comparação em tempo constante), `aes-gcm` (segredos em repouso), `rand` |
| Utilidades | `uuid`, `zip` (exportação), `flate2` (XML comprimido) |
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
│   └── endpoints.md
├── migrations/                     # sqlx migrate, embutidas no binário
│   ├── 0001_referencia.sql         # ufs, municipios, paises, cfops, webservices, ibpt, cclass_trib, aliquotas_ibscbs…
│   ├── 0002_emissor.sql            # emitentes, certificados, series, caixas, autorizados_xml
│   ├── 0003_cadastros.sql          # clientes, enderecos, unidades, perfis_tributarios, produtos, formas_pagamento, servicos
│   ├── 0004_vendas.sql             # vendas, venda_itens, venda_pagamentos
│   ├── 0005_fiscal.sql             # contingencias, notas, nota_itens, notas_historico, eventos_fiscais, inutilizacoes, xmls
│   └── 0006_operacao.sql           # configuracoes, tarefas, idempotencias, comunicacoes, sefaz_status, alertas
├── dados/                          # cargas iniciais versionadas (importadas na 1ª execução e via /v1/tabelas/{t}/importar)
│   ├── ufs.csv
│   ├── municipios.csv              # IBGE
│   ├── paises.csv                  # BACEN
│   ├── cfops.csv
│   ├── webservices.csv             # Portal NF-e / Sefin Nacional (mesma origem do servicos.json do dfe)
│   ├── cclass_trib.csv             # tabela oficial cClassTrib (RTC)
│   ├── aliquotas_ibscbs.csv        # 2026: CBS 0,9% / IBS 0,1%
│   ├── servicos_nacionais.csv      # lista nacional de serviços (NFS-e)
│   └── ibpt/                       # CSV oficial por UF (De Olho no Imposto)
├── src/
│   ├── main.rs                     # CLI: servir | migrar | gerar-token | gerar-chave | importar <tabela> <arquivo> | instalar-servico
│   ├── config.rs                   # lê e valida o .env
│   ├── estado.rs                   # AppState: pool, Contexto da Lib por emitente, canais dos workers, canal SSE
│   ├── erro.rs                     # ErroApi → application/problem+json
│   ├── seguranca/
│   │   ├── mod.rs
│   │   ├── token.rs                # middleware Authorization: Bearer
│   │   ├── host.rs                 # valida o Host (anti DNS-rebinding)
│   │   └── cripto.rs               # AES-256-GCM para certificado, senha, CSC, CSRT
│   ├── db/
│   │   ├── mod.rs                  # pool, PRAGMAs, migrações, seed
│   │   ├── escala.rs               # Escala4 (INTEGER) ⇄ Decimal
│   │   └── repositorio/            # um arquivo por agregado: emitentes, series, produtos, vendas, notas, eventos…
│   ├── provedor/                   # implementação dos traits da Lib
│   │   ├── mod.rs                  # ProvedorSqlite
│   │   ├── localidades.rs
│   │   ├── webservices.rs
│   │   └── tributarias.rs
│   ├── dominio/                    # regras da API (orquestração)
│   │   ├── numeracao.rs            # reserva transacional de série/número
│   │   ├── montagem.rs             # venda/payload + cadastros + perfil tributário → entidade Nota da Lib
│   │   ├── emissao.rs              # verificar → reservar → preparar → assinar → VALIDAR (XSD) → PERSISTIR → transmitir
│   │   ├── contingencia.rs         # política de entrada/saída
│   │   ├── reconciliacao.rs        # notas incertas, duplicidade, substituição (110112)
│   │   ├── eventos.rs              # cancelamento, CC-e
│   │   ├── inutilizacao.rs         # manual + lacunas
│   │   ├── documentos.rs           # cupom NFC-e (dados/linhas/PDF), DANFE NF-e (PDF) e comprovante não fiscal (Formatador da Lib)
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
│       ├── sistema.rs              # inclui SSE /v1/notificacoes
│       ├── sefaz.rs
│       ├── emitentes.rs
│       ├── caixas.rs
│       ├── cadastros/              # clientes.rs, produtos.rs, unidades.rs, formas_pagamento.rs, perfis_tributarios.rs, servicos.rs
│       ├── tabelas.rs
│       ├── vendas.rs
│       ├── notas.rs
│       ├── inutilizacoes.rs
│       ├── eventos.rs
│       ├── tarefas.rs
│       └── relatorios.rs
├── tests/
│   ├── comum/mod.rs                # app com SQLite temporário + ClienteHttp falso (SEFAZ simulada)
│   ├── autenticacao.rs
│   ├── emissao.rs                  # inclui o cupom em linhas na resposta
│   ├── contingencia.rs
│   ├── reconciliacao.rs
│   └── numeracao.rs                # concorrência: N PDVs emitindo na mesma série
└── storage/                        # criado em runtime (fora do git); raiz configurável
    ├── db/banco.db                 # + banco.db-wal / banco.db-shm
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
6. **Limites:** tamanho de corpo, timeout por requisição e limite de concorrência nas rotas de emissão.
7. **Logs sem dados sensíveis:** sem token, senha, CSC nem XML completo no log de aplicação (XML só nas tabelas próprias).
8. **Arquivo `.env` e pasta `storage/`** com ACL restrita ao usuário do serviço (feita pelo `instalar-servico`).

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
2. Monta a entidade e chama **`ctx.verificar(&nota)`** (regras + Provedor, sem número). Erro → `400`, **nenhum número consumido**.
3. **Transação curta:** reserva o número (`UPDATE series SET proximo_numero = proximo_numero + 1 … RETURNING`), cria a nota `criada` com o **snapshot** (`payload` JSON da entidade da Lib). Commit.
4. Lib: `preparar` → `gerar_xml` → `assinar` → **`validar` (XSD obrigatório)**. Grava o XML validado e passa para `assinada`. Commit.
5. Se houver **contingência ativa** para o emitente/modelo, pula para 7.2 sem tentar a SEFAZ.
6. `autorizar` com timeout curto (`timeout_nfce_ms`, padrão 5 s):
   - `Autorizada` → grava `procNFe`, `autorizada`.
   - `Rejeitada` → `rejeitada` (422 para o PDV, com cStat/motivo; pode corrigir e `reemitir` com o mesmo número).
   - `Denegada` → `denegada` (número consumido).
   - `Duplicidade` → tarefa `reconciliar` (consulta pela chave).
   - `Err(e)` com `e.permite_contingencia()` e contingência automática ligada → 7.2.
7. Responde `201` com a situação final (`autorizada` ou `contingencia`) e o **`cupom` em linhas formatadas** na largura do caixa (`caixas.cupom_colunas` / `cupom_colunas_condensado`), pronto para o PDV imprimir. `cupom: "dados"` troca para o JSON de dados; `cupom: "nenhum"` omite.

### 7.2 Entrada em contingência off-line (NFC-e)

| Erro de comunicação | A nota original… | Ação |
|---|---|---|
| **Não chegou** (`Conexao`, `Tls`) | não existe na SEFAZ | **Mesmo número**: `contingencia_offline` (nova chave por causa do `tpEmis`), reassina, **valida no XSD**, grava como `contingencia` |
| **Talvez tenha chegado** (`Timeout`, 5xx) | pode ter sido autorizada | Original → `incerta`; **reserva número novo** para a substituta em contingência (`substituta_id`); a reconciliação resolve depois |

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
| Inexistente (217) | sim | **Inutiliza** o número da original → `inutilizada` |
| Inexistente (217) | não | Retransmite o mesmo XML validado |
| Falha de comunicação | — | Mantém `incerta`, backoff exponencial |

### 7.5 NF-e (55)

- Preferir autorização **síncrona**; se a UF responder com recibo → tarefa `consultar_recibo`.
- **Sem troca automática para SVC com nota incerta:** primeiro consulta. A SVC (AN/RS) é ativada pelo monitor (UF fora do ar) ou manualmente.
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
- **NFS-e:** `GET /v1/notas/{id}/danfe` → DANFSe obtido do ADN.
- A API **não imprime**: não há cadastro de impressoras nem comunicação com dispositivos.

### 7.9 Notificações (SSE)

`GET /v1/notificacoes` mantém um stream com `nota.autorizada`, `nota.rejeitada`, `nota.incerta`, `contingencia.aberta`, `contingencia.encerrada` e `alerta.criado`. Serve, por exemplo, para o PDV saber quando uma nota emitida em contingência foi autorizada.

---

## 8. Workers

| Worker | Intervalo padrão | Função |
|---|---|---|
| `fila` | contínuo (notificação + varredura a cada 1 s) | Executa `tarefas` com backoff exponencial (transmitir, consultar recibo, reconciliar, cancelar, substituir, inutilizar, eventos, backup) |
| `sincronizador` | 30 s (só com contingência pendente) | Transmite notas em `contingencia`, alerta prazo |
| `reconciliador` | 60 s | Resolve notas `incerta` (§7.4) |
| `monitor_sefaz` | 5 min normal / 60 s em contingência | Status do serviço por UF/modelo; **sai da contingência** após N sucessos seguidos; respeita intervalo mínimo (evita cStat 656, consumo indevido) |
| `manutencao` | diário (horário configurável) | Backup (`VACUUM INTO`), limpeza (`comunicacoes`, `idempotencias`, logs), alerta de certificado a ≤ 30 dias do vencimento, alerta de lacunas de numeração |

Desligamento gracioso: termina a tarefa em andamento e grava o estado antes de sair.

---

## 9. Etapas de implementação

| # | Etapa | Depende da Lib | Pronto quando |
|---|---|---|---|
| F0 | Fundação: config, segurança (token/Host/CORS), erros, logs, `/v1/saude`, `/v1/sistema` | — | Sobe só com `.env` válido; 401 sem token; testes de autenticação |
| F1 | Banco: migrações, `Escala4`, seed de `dados/`, importação de tabelas | — | Banco criado do zero em `storage/db/banco.db`; `/v1/tabelas` lista versões |
| F2 | `ProvedorSqlite` | E2 (traits) | Testes do Provedor contra o seed (UF, município, endpoint, cClassTrib, alíquotas) |
| F3 | Emissor e cadastros: emitentes, certificados (cifrados), séries, caixas, clientes, produtos, perfis tributários, formas | — | CRUDs completos; upload de `.pfx` valida titular/validade |
| F4 | Vendas + emissão NFC-e normal + cupom (linhas, dados, PDF) | E5, E6 (cupom) | Venda finalizada e autorizada em homologação com o cupom em linhas na resposta; numeração concorrente sem buracos nem duplicatas |
| F5 | Contingência, sincronizador, reconciliador, monitor | E6 | Testes com SEFAZ simulada: não chegou / timeout / duplicidade / 217 / 110112 |
| F6 | Notificações SSE e alertas | — | PDV de teste recebe `nota.autorizada` de nota que estava em contingência |
| F7 | Eventos (cancelamento), inutilização, exportação, relatórios | E5 | Cancelamento, inutilização e ZIP do contador |
| F8 | NF-e 55 (SVC, CC-e, DANFE PDF) | E7 | Venda a CNPJ e devolução autorizadas |
| F9 | NFS-e Nacional | E8 | DPS autorizada na produção restrita |
| F10 | Instalação como serviço do Windows (`instalar-servico`) | — | Inicia com a máquina; reinicia sozinho após falha; ACL de `.env` e `storage/` |

Fora do v1 (endpoint já desenhado): envio da nota por e-mail.

---

## 10. Testes

- **Integração HTTP** com SQLite temporário e `ClienteHttp` falso (SEFAZ simulada com cenários: autoriza, rejeita, timeout, conexão recusada, duplicidade, 217, 656).
- **Concorrência de numeração:** N tarefas emitindo na mesma série → números contíguos e únicos.
- **Queda no meio:** matar o processo entre `assinada` e `autorizada` → ao subir, o worker retoma.
- **Cupom:** resposta de emissão (normal e contingência) valida contra o JSON Schema de linhas publicado pela Lib; `/cupom?formato=pdf` devolve `application/pdf` válido.
- **Homologação real** (`--ignored`) com certificado de teste do usuário.

---

## 11. Decisões

Todas tomadas.

- SQLite em WAL com **`synchronous=FULL`** (fiscal: o XML assinado precisa sobreviver a queda de energia).
- Datas operacionais em **UTC** (`...Z`, ordenáveis como texto); a data fiscal com fuso fica no XML/snapshot.
- Valores no JSON como **string decimal** (`"12.50"`), nunca número de ponto flutuante.
- Toda emissão aceita **`Idempotency-Key`**; vendas também por `referencia_externa`.
- Nota guarda o **snapshot** da entidade usada para gerar o XML: mudanças posteriores no cadastro não afetam reemissão nem auditoria.
- **Contingência NFC-e:** mesmo número quando a nota comprovadamente não chegou; **número novo + 110112/inutilização** quando a situação é incerta (§7.2).
- **XSD obrigatório** antes de persistir/transmitir (inclusive em contingência); `verificar` antes de reservar número.
- **Sem impressão e sem ESC/POS na API:** cupom NFC-e em linhas formatadas (padrão), dados ou PDF 80 mm; DANFE NF-e em PDF.
- **A1** XML na tabela `xmls` (BLOB gzip): transição de estado e XML na mesma transação; backup único.
- **A2** Valores no SQLite como `INTEGER` com 4 casas implícitas (×10.000).
- **A3** Esquema multi-emitente desde o início.
- **A4** Certificado `.pfx` como BLOB cifrado no banco.
- **A5** `GET /v1/saude` público, só `{"status":"ok"}`.
- **A6** `.env` não é recarregado em execução: mudou, reinicia o serviço.
- **A7** E-mail da nota fora do v1 (endpoint desenhado).
- **A8** NFS-e depois da NFC-e/NF-e (fase F9).
- **A9** Notificações em tempo real via SSE (`GET /v1/notificacoes`).
