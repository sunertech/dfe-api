//! F1: importação das tabelas de referência (`docs/banco.md` §10, `dados/ORIGEM.md`).

use std::path::{Path, PathBuf};

use dfe_api::db::referencia::{
    self, Arquivo, ErroImportacao, Opcoes, Tabela, limpar_descricao_ncm,
};
use dfe_api::db::{self};
use dfe_api::texto::{decodificar, normalizar_busca};
use sqlx::SqlitePool;

fn recursos() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recursos/dados")
}

fn arquivo(caminho: &Path) -> Arquivo {
    Arquivo {
        nome: caminho.file_name().unwrap().to_string_lossy().into(),
        conteudo: std::fs::read(caminho).unwrap(),
    }
}

fn fixture(nome: &str) -> Arquivo {
    arquivo(&recursos().join(nome))
}

fn texto(nome: &str, conteudo: &str) -> Arquivo {
    Arquivo {
        nome: nome.into(),
        conteudo: conteudo.as_bytes().to_vec(),
    }
}

async fn banco() -> (tempfile::TempDir, SqlitePool) {
    let dir = tempfile::tempdir().unwrap();
    let pool = db::criar(&dir.path().join("banco.db")).await.unwrap();
    db::migrar(&pool).await.unwrap();
    (dir, pool)
}

async fn contar(pool: &SqlitePool, tabela: &'static str) -> i64 {
    sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
        "SELECT COUNT(*) FROM {tabela}"
    )))
    .fetch_one(pool)
    .await
    .unwrap()
}

async fn importar(pool: &SqlitePool, tabela: Tabela, arquivos: &[Arquivo]) -> referencia::Resumo {
    referencia::importar(pool, tabela, arquivos, &Opcoes::default())
        .await
        .unwrap_or_else(|e| panic!("{}: {e:?}", tabela.nome()))
}

async fn importar_fixtures(pool: &SqlitePool) {
    importar(pool, Tabela::Ufs, &[fixture("ufs.csv")]).await;
    importar(pool, Tabela::Municipios, &[fixture("municipios.csv")]).await;
    importar(pool, Tabela::Paises, &[fixture("paises.csv")]).await;
    importar(pool, Tabela::Cfops, &[fixture("cfops.csv")]).await;
}

fn problemas(erro: ErroImportacao) -> Vec<(String, String)> {
    match erro {
        ErroImportacao::Conteudo(p) => p.into_iter().map(|p| (p.local, p.mensagem)).collect(),
        outro => panic!("esperava erro de conteúdo, veio {outro:?}"),
    }
}

#[test]
fn texto_normalizado_para_busca() {
    assert_eq!(normalizar_busca("  São  Paulo "), "sao paulo");
    assert_eq!(normalizar_busca("Paranavaí"), "paranavai");
    assert_eq!(normalizar_busca("ÁGUAS, AÇÚCAR"), "aguas, acucar");
    assert_eq!(
        normalizar_busca("Alta Floresta D'Oeste"),
        "alta floresta d'oeste"
    );
    assert_eq!(decodificar(b"\xEF\xBB\xBFabc"), "abc");
    assert_eq!(decodificar(b"caf\xe9 \x85"), "café …");
    assert_eq!(limpar_descricao_ncm("-- Cavalos:"), "Cavalos");
    assert_eq!(limpar_descricao_ncm("Animais vivos."), "Animais vivos.");
}

#[test]
fn nomes_das_tabelas() {
    for t in Tabela::TODAS {
        assert_eq!(Tabela::de_nome(t.nome()), Some(t));
    }
    assert_eq!(Tabela::de_nome("produtos"), None);
}

#[tokio::test]
async fn tabelas_simples_e_versoes() {
    let (_dir, pool) = banco().await;
    importar_fixtures(&pool).await;
    assert_eq!(contar(&pool, "ufs").await, 4);
    assert_eq!(contar(&pool, "municipios").await, 7);
    assert_eq!(contar(&pool, "paises").await, 4);
    assert_eq!(contar(&pool, "cfops").await, 6);

    let busca: String =
        sqlx::query_scalar("SELECT nome_busca FROM municipios WHERE codigo = 3550308")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(busca, "sao paulo");
    let sem_iso: Option<String> =
        sqlx::query_scalar("SELECT sigla_iso FROM paises WHERE codigo = 1058")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(sem_iso.as_deref(), Some("BR"));

    let versoes = referencia::versoes(&pool).await.unwrap();
    let ufs = versoes.iter().find(|v| v.tabela == "ufs").unwrap();
    assert_eq!(ufs.registros, 4);
    // Sem versão informada: 12 dígitos do SHA-256 do conteúdo.
    assert_eq!(ufs.versao.len(), 12);
    assert!(ufs.versao.bytes().all(|b| b.is_ascii_hexdigit()));
    assert_eq!(ufs.fonte.as_deref(), Some("importação manual"));
    assert!(ufs.importado_em.ends_with('Z'));
}

#[tokio::test]
async fn versao_e_fonte_informadas() {
    let (_dir, pool) = banco().await;
    let opcoes = Opcoes {
        versao: Some("2026-12-09".into()),
        fonte: Some("IBGE".into()),
        uf: None,
    };
    let r = referencia::importar(&pool, Tabela::Ufs, &[fixture("ufs.csv")], &opcoes)
        .await
        .unwrap();
    assert_eq!(
        (r.versao.as_str(), r.fonte.as_str()),
        ("2026-12-09", "IBGE")
    );
    assert_eq!((r.importados, r.registros), (4, 4));
}

#[tokio::test]
async fn demais_tabelas_do_formato_proprio() {
    let (_dir, pool) = banco().await;
    importar_fixtures(&pool).await;
    importar(&pool, Tabela::Webservices, &[fixture("webservices.csv")]).await;
    importar(&pool, Tabela::CclassTrib, &[fixture("cclass_trib.csv")]).await;
    importar(
        &pool,
        Tabela::AliquotasIbscbs,
        &[fixture("aliquotas_ibscbs.csv")],
    )
    .await;
    importar(
        &pool,
        Tabela::ServicosNacionais,
        &[fixture("servicos_nacionais.csv")],
    )
    .await;

    let qr: String = sqlx::query_scalar(
        "SELECT url FROM webservices WHERE orgao = 'AC' AND servico = 'url_qr_code'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert!(qr.contains("sefaznet.ac.gov.br"));
    let sem_soap: Option<String> = sqlx::query_scalar(
        "SELECT operacao_soap FROM webservices WHERE orgao = 'SEFIN' AND servico = 'nfse_emissao'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(sem_soap, None);

    let (red_ibs, documentos): (i64, String) =
        sqlx::query_as("SELECT reducao_ibs, documentos FROM cclass_trib WHERE codigo = '200999'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(red_ibs, 600_000); // 60% em escala 4
    assert_eq!(documentos, r#"["nfe","nfce"]"#);
    // Sem descrição completa, repete a curta; indicadores vazios viram objeto vazio.
    let (curta, completa, indicadores): (String, String, String) = sqlx::query_as(
        "SELECT descricao, descricao_completa, indicadores FROM cclass_trib WHERE codigo = '010001'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(completa, curta);
    assert_eq!(indicadores, "{}");
    let completa: String =
        sqlx::query_scalar("SELECT descricao_completa FROM cclass_trib WHERE codigo = '200999'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert!(completa.ends_with("de 2025."), "{completa}");

    let cbs: (i64, Option<i64>, Option<String>) = sqlx::query_as(
        "SELECT aliquota, ente_codigo, vigencia_fim FROM aliquotas_ibscbs WHERE tributo = 'cbs'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(cbs, (9_000, None, Some("2026-12-31".into())));
}

#[tokio::test]
async fn ncm_so_8_digitos_com_descricao_completa() {
    let (_dir, pool) = banco().await;
    let r = importar(&pool, Tabela::Ncms, &[fixture("ncm.json")]).await;
    assert_eq!(r.versao, "Resolução Gecex nº 926/2026");
    assert_eq!(r.fonte, "Siscomex (Vigente em 09/12/2026)");
    // 0101.21.00, 0101.29.00, 2202.10.00, 2202.99.00 e o extinto 2202.90.00.
    assert_eq!(r.registros, 5);

    let (descricao, completa, busca, fim, ato): (
        String,
        String,
        String,
        Option<String>,
        Option<String>,
    ) = sqlx::query_as(
        "SELECT descricao, descricao_completa, descricao_busca, vigencia_fim, ato FROM ncms WHERE codigo = '01012100'",
    )
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(descricao, "Reprodutores de raça pura");
    assert_eq!(
        completa,
        "Animais vivos. > Cavalos, asininos e muares, vivos. > Cavalos > Reprodutores de raça pura"
    );
    assert_eq!(busca, normalizar_busca(&completa));
    assert_eq!(fim, None);
    assert_eq!(ato.as_deref(), Some("Res Gecex 272/2021"));

    let extinto: (String, Option<String>) =
        sqlx::query_as("SELECT vigencia_inicio, vigencia_fim FROM ncms WHERE codigo = '22029000'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(extinto, ("2017-01-01".into(), Some("2022-03-31".into())));
}

#[tokio::test]
async fn ibpt_windows_1252_e_substituicao_so_da_uf() {
    let (_dir, pool) = banco().await;
    let r = importar(
        &pool,
        Tabela::Ibpt,
        &[fixture("ibpt/TabelaIBPTaxSP26.2.D.csv")],
    )
    .await;
    assert_eq!(r.versao, "26.2.D");
    assert_eq!(r.fonte, "IBPT/empresometro.com.br");
    assert_eq!(r.importados, 7);

    let (nacional, importado, estadual, inicio, fim): (i64, i64, i64, String, String) =
        sqlx::query_as(
            "SELECT nacional, importado, estadual, vigencia_inicio, vigencia_fim FROM ibpt
              WHERE uf = 'SP' AND codigo = '01012100'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!((nacional, importado, estadual), (134_500, 154_500, 180_000));
    assert_eq!(
        (inicio.as_str(), fim.as_str()),
        ("2026-11-17", "2026-12-20")
    );
    let reticencias: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM ibpt WHERE descricao LIKE '%…%'")
            .fetch_one(&pool)
            .await
            .unwrap();
    assert_eq!(reticencias, 1, "0x85 do Windows-1252 vira reticências");
    let com_ex: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ibpt WHERE ex = '01'")
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(com_ex, 1);

    // A mesma tabela como se fosse do PR (UF informada, nome sem UF): SP continua lá.
    let mut pr = fixture("ibpt/TabelaIBPTaxSP26.2.D.csv");
    pr.nome = "ibpt-parana.csv".into();
    let opcoes = Opcoes {
        uf: Some("pr".into()),
        ..Opcoes::default()
    };
    let r = referencia::importar(&pool, Tabela::Ibpt, &[pr], &opcoes)
        .await
        .unwrap();
    assert_eq!(r.registros, 14);
    // Reimportar SP só troca SP.
    let r = importar(
        &pool,
        Tabela::Ibpt,
        &[fixture("ibpt/TabelaIBPTaxSP26.2.D.csv")],
    )
    .await;
    assert_eq!(r.registros, 14);
}

#[tokio::test]
async fn ibpt_sem_uf_identificada_e_recusado() {
    let (_dir, pool) = banco().await;
    let mut sem_uf = fixture("ibpt/TabelaIBPTaxSP26.2.D.csv");
    sem_uf.nome = "tabela.csv".into();
    let erro = referencia::importar(&pool, Tabela::Ibpt, &[sem_uf], &Opcoes::default())
        .await
        .unwrap_err();
    assert!(problemas(erro)[0].1.contains("UF não identificada"));
}

#[tokio::test]
async fn conteudo_invalido_aponta_as_linhas_e_nao_altera_nada() {
    let (_dir, pool) = banco().await;
    importar(&pool, Tabela::Ufs, &[fixture("ufs.csv")]).await;
    let antes = referencia::versoes(&pool).await.unwrap();

    let ruim = texto(
        "ufs.csv",
        "codigo,sigla,nome,fuso_horario,autorizador_nfe,autorizador_nfce,svc\n\
         35,SP,São Paulo,America/Sao_Paulo,SP,SP,SVC-AN\n\
         41,PR,Paraná,America/Sao_Paulo,PR,PR,SVC-XX\n\
         99,Rs,,America/Sao_Paulo,RS,RS,SVC-AN\n\
         35,SP,São Paulo,America/Sao_Paulo,SP,SP,SVC-AN\n",
    );
    let erro = referencia::importar(&pool, Tabela::Ufs, &[ruim], &Opcoes::default())
        .await
        .unwrap_err();
    let p = problemas(erro);
    assert!(
        p.iter().any(|(l, m)| l == "ufs.csv:3" && m.contains("svc")),
        "{p:?}"
    );
    assert!(
        p.iter()
            .any(|(l, m)| l == "ufs.csv:4" && m.contains("codigo")),
        "{p:?}"
    );
    assert!(
        p.iter()
            .any(|(l, m)| l == "ufs.csv:4" && m.contains("sigla")),
        "{p:?}"
    );
    assert!(
        p.iter()
            .any(|(l, m)| l == "ufs.csv:4" && m.contains("nome")),
        "{p:?}"
    );
    assert!(p.iter().any(|(_, m)| m.contains("chave repetida")), "{p:?}");

    assert_eq!(contar(&pool, "ufs").await, 4);
    assert_eq!(referencia::versoes(&pool).await.unwrap(), antes);
}

#[tokio::test]
async fn cabecalho_sem_coluna_obrigatoria() {
    let (_dir, pool) = banco().await;
    let erro = referencia::importar(
        &pool,
        Tabela::Municipios,
        &[texto("m.csv", "codigo,nome\n3550308,São Paulo\n")],
        &Opcoes::default(),
    )
    .await
    .unwrap_err();
    let p = problemas(erro);
    assert_eq!(p[0].0, "m.csv");
    assert!(p[0].1.contains("uf_codigo"));
}

#[tokio::test]
async fn servico_fora_do_enum_da_lib_e_recusado() {
    let (_dir, pool) = banco().await;
    let erro = referencia::importar(
        &pool,
        Tabela::Webservices,
        &[texto(
            "ws.csv",
            "orgao,modelo,ambiente,servico,versao,url,operacao_soap\n\
             SP,nfce,producao,url_qrcode,200,https://x,\n",
        )],
        &Opcoes::default(),
    )
    .await
    .unwrap_err();
    assert!(problemas(erro)[0].1.starts_with("servico:"));
}

/// `tipo_aliquota`, `indicadores` e `documentos` do cClassTrib seguem o que a F2 entrega à Lib
/// (`GruposExigidos` e os modelos, A19); cada problema aponta a linha.
#[tokio::test]
async fn cclass_trib_fora_do_formato_e_recusado() {
    let (_dir, pool) = banco().await;
    let cabecalho = "cst,codigo,descricao,descricao_completa,tipo_aliquota,reducao_ibs,\
                     reducao_cbs,indicadores,documentos,vigencia_inicio,vigencia_fim\n";
    let linhas = [
        // 2: tipo de alíquota com o texto da planilha, não normalizado.
        r#"000,000001,a,,Padrão,0,0,{},[],2026-01-01,"#,
        // 3: grupo que não existe no GruposExigidos.
        r#"000,000002,a,,padrao,0,0,"{""gDif"":true}",[],2026-01-01,"#,
        // 4: indicador 1/0 em vez de booleano.
        r#"000,000003,a,,padrao,0,0,"{""monofasia"":1}",[],2026-01-01,"#,
        // 5: documento fora da lista.
        r#"000,000004,a,,padrao,0,0,{},"[""nfe"",""cte""]",2026-01-01,"#,
        // 6: documento repetido.
        r#"000,000005,a,,padrao,0,0,{},"[""nfe"",""nfe""]",2026-01-01,"#,
        // 7: documentos como objeto.
        r#"000,000006,a,,padrao,0,0,{},"{""nfe"":true}",2026-01-01,"#,
        // 8: código com 7 dígitos (como o 5100002 da planilha oficial).
        r#"510,5100002,a,,padrao,0,0,{},[],2026-01-01,"#,
    ];
    let csv = format!("{cabecalho}{}\n", linhas.join("\n"));
    let erro = referencia::importar(
        &pool,
        Tabela::CclassTrib,
        &[texto("c.csv", &csv)],
        &Opcoes::default(),
    )
    .await
    .unwrap_err();
    let p = problemas(erro);
    for (linha, coluna) in [
        (2, "tipo_aliquota"),
        (3, "indicadores"),
        (4, "indicadores"),
        (5, "documentos"),
        (6, "documentos"),
        (7, "documentos"),
        (8, "codigo"),
    ] {
        let local = format!("c.csv:{linha}");
        assert!(
            p.iter()
                .any(|(l, m)| *l == local && m.starts_with(&format!("{coluna}:"))),
            "{local} {coluna}: {p:?}"
        );
    }
    assert_eq!(p.len(), 7, "{p:?}");
    assert_eq!(contar(&pool, "cclass_trib").await, 0);
}

#[tokio::test]
async fn servico_nacional_fora_do_formato_e_recusado() {
    let (_dir, pool) = banco().await;
    let csv = "codigo,descricao,item_lc116,nbs\n\
               1.01,Código no formato da LC 116,01.01,\n\
               010101,Subitem sem zero,1.01,\n\
               010102,NBS curta,01.01,12345\n\
               010103,Correto,01.01,101011000\n";
    let erro = referencia::importar(
        &pool,
        Tabela::ServicosNacionais,
        &[texto("s.csv", csv)],
        &Opcoes::default(),
    )
    .await
    .unwrap_err();
    let p = problemas(erro);
    let esperado = [
        ("s.csv:2", "codigo:"),
        ("s.csv:3", "item_lc116:"),
        ("s.csv:4", "nbs:"),
    ];
    for (local, coluna) in esperado {
        assert!(
            p.iter().any(|(l, m)| l == local && m.starts_with(coluna)),
            "{local} {coluna}: {p:?}"
        );
    }
    assert_eq!(p.len(), esperado.len(), "{p:?}");
}

async fn emitente_em_sao_paulo(pool: &SqlitePool) {
    sqlx::query(
        "INSERT INTO emitentes (documento, razao_social, ie, regime, logradouro, numero, bairro,
                                municipio_codigo, cep, criado_em, atualizado_em)
         VALUES ('12345678000195', 'Restaurante', '123', 'simples', 'Rua A', '1', 'Centro',
                 3550308, '01000000', '2026-12-09T00:00:00Z', '2026-12-09T00:00:00Z')",
    )
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn reimportar_preserva_referencias_e_recusa_remover_codigo_em_uso() {
    let (_dir, pool) = banco().await;
    importar_fixtures(&pool).await;
    emitente_em_sao_paulo(&pool).await;

    // Mesmo conteúdo: apaga e regrava dentro da transação, sem quebrar a chave estrangeira.
    importar(&pool, Tabela::Municipios, &[fixture("municipios.csv")]).await;
    importar(&pool, Tabela::Ufs, &[fixture("ufs.csv")]).await;

    let sem_sao_paulo = texto(
        "municipios.csv",
        "codigo,uf_codigo,nome\n3554003,35,Tatuí\n4118402,41,Paranavaí\n",
    );
    let erro = referencia::importar(
        &pool,
        Tabela::Municipios,
        &[sem_sao_paulo],
        &Opcoes::default(),
    )
    .await
    .unwrap_err();
    assert!(matches!(erro, ErroImportacao::EmUso(_)), "{erro:?}");
    assert_eq!(contar(&pool, "municipios").await, 7);
    // O pool continua utilizável depois do commit recusado.
    importar(&pool, Tabela::Paises, &[fixture("paises.csv")]).await;
}

async fn produto_com_ncm(pool: &SqlitePool, codigo: &str, ncm: &str) {
    sqlx::query("INSERT OR IGNORE INTO unidades (id, sigla) VALUES (1, 'UN')")
        .execute(pool)
        .await
        .unwrap();
    sqlx::query(
        "INSERT OR IGNORE INTO perfis_tributarios (id, nome, cfop_interno, icms_codigo, pis_cst, cofins_cst, criado_em, atualizado_em)
         VALUES (1, 'Padrão', 5102, '102', '49', '49', '2026-12-09T00:00:00Z', '2026-12-09T00:00:00Z')",
    )
    .execute(pool)
    .await
    .unwrap();
    sqlx::query(
        "INSERT INTO produtos (codigo, descricao, unidade_id, preco, ncm, perfil_tributario_id, criado_em, atualizado_em)
         VALUES (?, 'Produto', 1, 100000, ?, 1, '2026-12-09T00:00:00Z', '2026-12-09T00:00:00Z')",
    )
    .bind(codigo)
    .bind(ncm)
    .execute(pool)
    .await
    .unwrap();
}

#[tokio::test]
async fn importar_ncm_alerta_produtos_com_ncm_invalido_sem_repetir() {
    let (_dir, pool) = banco().await;
    importar_fixtures(&pool).await;
    produto_com_ncm(&pool, "REFRI", "22021000").await;
    produto_com_ncm(&pool, "INEXISTENTE", "99999999").await;
    produto_com_ncm(&pool, "EXTINTO", "22029000").await;

    importar(&pool, Tabela::Ncms, &[fixture("ncm.json")]).await;
    importar(&pool, Tabela::Ncms, &[fixture("ncm.json")]).await;

    let alertas: Vec<String> = sqlx::query_scalar(
        "SELECT json_extract(dados, '$.ncm') FROM alertas WHERE tipo = 'ncm_invalido' ORDER BY 1",
    )
    .fetch_all(&pool)
    .await
    .unwrap();
    assert_eq!(alertas, ["22029000", "99999999"]);
}

/// Os arquivos reais de `dados/` (menos o IBPT completo, que fica no teste do banco inicial):
/// garante que o gerador e o importador concordam.
#[tokio::test]
async fn dados_reais_do_repositorio() {
    let dados = Path::new(env!("CARGO_MANIFEST_DIR")).join("dados");
    let (_dir, pool) = banco().await;
    let casos = [
        (Tabela::Ufs, "ufs.csv", 27),
        (Tabela::Municipios, "municipios.csv", 5571),
        (Tabela::Paises, "paises.csv", 248),
        (Tabela::Cfops, "cfops.csv", 609),
        (Tabela::Ncms, "ncm.json", 10516),
        (Tabela::Webservices, "webservices.csv", 419),
        (Tabela::AliquotasIbscbs, "aliquotas_ibscbs.csv", 3),
        (Tabela::CclassTrib, "cclass_trib.csv", 142),
        (Tabela::ServicosNacionais, "servicos_nacionais.csv", 335),
    ];
    for (tabela, nome, esperado) in casos {
        let r = importar(&pool, tabela, &[arquivo(&dados.join(nome))]).await;
        assert_eq!(r.registros, esperado, "{nome}");
    }
    let r = importar(
        &pool,
        Tabela::Ibpt,
        &[arquivo(&dados.join("ibpt/TabelaIBPTaxSP26.2.D.csv"))],
    )
    .await;
    assert_eq!(r.versao, "26.2.D");
    assert!(r.registros > 10_000);
}
