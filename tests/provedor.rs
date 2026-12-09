//! F2: `ProvedorSqlite` contra o banco inicial e o cache (plano §7.11 e §10).

mod comum;

use std::path::Path;

use chrono::NaiveDate;
use comum::referencia::banco_referencia;
use dfe::comum::{Ambiente, ClassTrib, CodigoIbge, CstIbsCbs, Modelo, Ncm, Uf};
use dfe::provedor::{
    ConsultaEndpoint, ErroProvedor, Localidades, Orgao, Servico, TabelasTributarias, Webservices,
};
use dfe_api::provedor::{ProvedorSqlite, SituacaoNcm, orgao_do_texto, texto_do_orgao};
use sqlx::SqlitePool;

async fn provedor(dir: &Path) -> (ProvedorSqlite, SqlitePool) {
    let pool = banco_referencia(dir).await;
    (ProvedorSqlite::new(pool.clone(), 16), pool)
}

fn data(texto: &str) -> NaiveDate {
    NaiveDate::parse_from_str(texto, "%Y-%m-%d").unwrap()
}

fn hoje() -> NaiveDate {
    data("2026-12-09")
}

fn ibge(codigo: u32) -> CodigoIbge {
    CodigoIbge::new(codigo).unwrap()
}

fn ncm(codigo: &str) -> Ncm {
    Ncm::novo(codigo).unwrap()
}

// ───────────────────────────── consultas ─────────────────────────────

#[tokio::test]
async fn todas_as_ufs_tem_codigo_e_autorizadores() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _) = provedor(dir.path()).await;
    for uf in Uf::TODAS.iter().copied().filter(|u| *u != Uf::EX) {
        let info = p.uf(uf).await.unwrap();
        assert_eq!(info.uf, uf);
        assert!((11..=53).contains(&info.codigo), "{uf}");
        assert!(matches!(info.svc, Orgao::SvcAn | Orgao::SvcRs), "{uf}");
    }
    let sp = p.uf(Uf::SP).await.unwrap();
    assert_eq!(
        (sp.codigo, sp.autorizador_nfe, sp.svc),
        (35, Orgao::Uf(Uf::SP), Orgao::SvcAn)
    );
    let ac = p.uf(Uf::AC).await.unwrap();
    assert_eq!(ac.autorizador_nfce, Orgao::Svrs);
    assert!(matches!(
        p.uf(Uf::EX).await,
        Err(ErroProvedor::NaoEncontrado(_))
    ));
}

#[tokio::test]
async fn municipio_por_codigo_e_por_nome_sem_acento() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _) = provedor(dir.path()).await;
    let m = p.municipio(ibge(4118402)).await.unwrap();
    assert_eq!((m.nome.as_str(), m.uf), ("Paranavaí", Uf::PR));
    let m = p.buscar_municipio("  SAO   paulo ", Uf::SP).await.unwrap();
    assert_eq!(m.codigo, Some(ibge(3550308)));
    assert!(matches!(
        p.municipio(ibge(9999999)).await,
        Err(ErroProvedor::NaoEncontrado(_))
    ));
    assert!(
        p.buscar_municipio("São Paulo", Uf::PR).await.is_err(),
        "nome de outra UF"
    );
}

#[tokio::test]
async fn pais_pelo_codigo_bacen() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _) = provedor(dir.path()).await;
    assert!(
        p.pais(1058)
            .await
            .unwrap()
            .nome
            .eq_ignore_ascii_case("brasil")
    );
    assert!(p.pais(9999).await.is_err());
}

#[tokio::test]
async fn endpoints_do_autorizador_e_urls_da_uf() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _) = provedor(dir.path()).await;
    let consulta = |orgao, modelo, servico| ConsultaEndpoint {
        orgao,
        modelo,
        ambiente: Ambiente::Homologacao,
        servico,
    };
    let e = p
        .endpoint(&consulta(
            Orgao::Svrs,
            Some(Modelo::Nfce),
            Servico::Autorizacao,
        ))
        .await
        .unwrap();
    assert!(e.url.starts_with("https://"), "{}", e.url);
    assert_eq!(e.versao, "4.00");
    assert!(e.operacao_soap.is_some());
    // As URLs da NFC-e são de cada UF, também das atendidas pela SVRS (A18).
    let qr = p
        .endpoint(&consulta(
            Orgao::Uf(Uf::AC),
            Some(Modelo::Nfce),
            Servico::UrlQrCode,
        ))
        .await
        .unwrap();
    assert!(qr.url.contains("sefaznet.ac.gov.br"), "{}", qr.url);
    assert_eq!(qr.operacao_soap, None);
    assert!(matches!(
        p.endpoint(&consulta(
            Orgao::Svrs,
            Some(Modelo::Nfce),
            Servico::UrlQrCode
        ))
        .await,
        Err(ErroProvedor::NaoEncontrado(_))
    ));
    // NFS-e: sem modelo.
    let n = p
        .endpoint(&consulta(Orgao::SefinNacional, None, Servico::NfseEmissao))
        .await
        .unwrap();
    assert!(n.url.contains("nfse.gov.br"), "{}", n.url);
}

#[test]
fn orgaos_ida_e_volta() {
    for o in [
        Orgao::Uf(Uf::SP),
        Orgao::Svrs,
        Orgao::Svan,
        Orgao::SvcAn,
        Orgao::SvcRs,
        Orgao::AmbienteNacional,
        Orgao::SefinNacional,
        Orgao::AdnNfse,
    ] {
        assert_eq!(orgao_do_texto(texto_do_orgao(o)), Some(o));
    }
    assert_eq!(orgao_do_texto("XX"), None);
}

#[tokio::test]
async fn ibpt_da_uf_com_excecao_e_vigencia() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _) = provedor(dir.path()).await;
    let a = p
        .tributos_aproximados(&ncm("22021000"), None, Uf::SP, hoje())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(a.nacional.to_string(), "13.87");
    assert_eq!(a.estadual.to_string(), "18");
    assert_eq!(a.versao.as_deref(), Some("26.2.D"));
    // Exceção com linha própria, e exceção sem linha cai no NCM.
    assert!(
        p.tributos_aproximados(&ncm("22029900"), Some("01"), Uf::SP, hoje())
            .await
            .unwrap()
            .is_some()
    );
    assert!(
        p.tributos_aproximados(&ncm("22021000"), Some("99"), Uf::SP, hoje())
            .await
            .unwrap()
            .is_some()
    );
    // Sem dado: outra UF, NCM sem linha ou fora da vigência (17/11 a 20/12/2026).
    for (codigo, uf, dia) in [
        ("22021000", Uf::PR, "2026-12-09"),
        ("99999999", Uf::SP, "2026-12-09"),
        ("22021000", Uf::SP, "2026-12-21"),
    ] {
        assert_eq!(
            p.tributos_aproximados(&ncm(codigo), None, uf, data(dia))
                .await
                .unwrap(),
            None,
            "{codigo} {uf} {dia}"
        );
    }
}

#[tokio::test]
async fn classificacao_com_modelos_exatos_e_cst_da_tabela() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _) = provedor(dir.path()).await;
    let cst = |c: &str| CstIbsCbs::novo(c).unwrap();
    let classe = |c: &str| ClassTrib::novo(c).unwrap();
    let c = p
        .classificacao(&cst("000"), &classe("000001"), hoje())
        .await
        .unwrap();
    assert_eq!(c.modelos, [Modelo::Nfe, Modelo::Nfce]);
    assert!(c.reducao_ibs.is_zero());
    // A19: nenhum modelo da Lib.
    let c = p
        .classificacao(&cst("000"), &classe("000002"), hoje())
        .await
        .unwrap();
    assert!(c.modelos.is_empty());
    // Só NF-e, com grupo exigido.
    let c = p
        .classificacao(&cst("000"), &classe("000003"), hoje())
        .await
        .unwrap();
    assert_eq!(c.modelos, [Modelo::Nfe]);
    assert!(c.exige.credito_presumido);
    // CST divergente: devolve o da tabela, e a Lib aponta.
    let c = p
        .classificacao(&cst("200"), &classe("000001"), hoje())
        .await
        .unwrap();
    assert_eq!(c.cst.como_str(), "000");
    // Inexistente e fora de vigência.
    for (codigo, dia) in [("999999", "2026-12-09"), ("000001", "2025-12-31")] {
        assert!(matches!(
            p.classificacao(&cst("000"), &classe(codigo), data(dia))
                .await,
            Err(ErroProvedor::NaoEncontrado(_))
        ));
    }
}

#[tokio::test]
async fn aliquotas_com_prioridade_do_municipio() {
    let dir = tempfile::tempdir().unwrap();
    let (p, pool) = provedor(dir.path()).await;
    let a = p.aliquotas_ibs_cbs(ibge(3550308), hoje()).await.unwrap();
    assert_eq!(
        (
            a.cbs.to_string(),
            a.ibs_uf.to_string(),
            a.ibs_municipio.to_string()
        ),
        ("0.9".into(), "0.1".into(), "0".into())
    );
    assert!(matches!(
        p.aliquotas_ibs_cbs(ibge(3550308), data("2025-06-01")).await,
        Err(ErroProvedor::NaoEncontrado(_))
    ));
    // Alíquota própria da UF e do município passam na frente da geral.
    sqlx::query(
        "INSERT INTO aliquotas_ibscbs (tributo, ente_codigo, aliquota, vigencia_inicio)
         VALUES ('ibs_uf', 35, 2000, '2026-01-01'), ('ibs_mun', 3509502, 3000, '2026-12-01')",
    )
    .execute(&pool)
    .await
    .unwrap();
    p.limpar_cache();
    let campinas = p.aliquotas_ibs_cbs(ibge(3509502), hoje()).await.unwrap();
    assert_eq!(campinas.ibs_uf.to_string(), "0.2");
    assert_eq!(campinas.ibs_municipio.to_string(), "0.3");
    let sao_paulo = p.aliquotas_ibs_cbs(ibge(3550308), hoje()).await.unwrap();
    assert_eq!(sao_paulo.ibs_uf.to_string(), "0.2");
    assert_eq!(sao_paulo.ibs_municipio.to_string(), "0");
    // Antes da vigência da do município, vale a geral.
    let antes = p
        .aliquotas_ibs_cbs(ibge(3509502), data("2026-11-30"))
        .await
        .unwrap();
    assert_eq!(antes.ibs_municipio.to_string(), "0");
}

#[tokio::test]
async fn ncm_vigente_extinto_e_inexistente() {
    let dir = tempfile::tempdir().unwrap();
    let (p, pool) = provedor(dir.path()).await;
    sqlx::query(
        "INSERT INTO ncms (codigo, descricao, descricao_completa, descricao_busca,
                           vigencia_inicio, vigencia_fim)
         VALUES ('11111111', 'x', 'x', 'x', '2022-01-01', '2026-06-30')",
    )
    .execute(&pool)
    .await
    .unwrap();
    assert_eq!(
        p.ncm(&ncm("01012100"), hoje()).await.unwrap(),
        SituacaoNcm::Vigente
    );
    assert_eq!(
        p.ncm(&ncm("11111111"), hoje()).await.unwrap(),
        SituacaoNcm::ForaDeVigencia
    );
    assert_eq!(
        p.ncm(&ncm("11111111"), data("2026-06-30")).await.unwrap(),
        SituacaoNcm::Vigente
    );
    assert_eq!(
        p.ncm(&ncm("99999999"), hoje()).await.unwrap(),
        SituacaoNcm::Inexistente
    );
    assert_eq!(
        p.ncm(&ncm("00"), hoje()).await.unwrap(),
        SituacaoNcm::Vigente
    );
}

// ───────────────────────────── cache ─────────────────────────────

#[tokio::test]
async fn cache_acerta_na_segunda_consulta() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _) = provedor(dir.path()).await;
    p.uf(Uf::SP).await.unwrap();
    let e = p.estatisticas().await;
    assert_eq!((e.acertos, e.faltas, e.entradas), (0, 1, 1));
    assert_eq!(e.limite_bytes, 16 * 1024 * 1024);
    p.uf(Uf::SP).await.unwrap();
    let e = p.estatisticas().await;
    assert_eq!((e.acertos, e.faltas, e.entradas), (1, 1, 1));
    assert!(e.bytes > 0);
}

#[tokio::test]
async fn ausencia_fica_no_cache() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _) = provedor(dir.path()).await;
    for _ in 0..3 {
        assert_eq!(
            p.tributos_aproximados(&ncm("99999999"), None, Uf::SP, hoje())
                .await
                .unwrap(),
            None
        );
    }
    let e = p.estatisticas().await;
    assert_eq!((e.acertos, e.faltas), (2, 1));
}

#[tokio::test]
async fn mesma_entrada_atende_datas_diferentes() {
    let dir = tempfile::tempdir().unwrap();
    let (p, _) = provedor(dir.path()).await;
    for (dia, esperada) in [
        ("2026-12-09", SituacaoNcm::Vigente),
        ("2020-01-01", SituacaoNcm::ForaDeVigencia),
    ] {
        let situacao = p.ncm(&ncm("01012100"), data(dia)).await.unwrap();
        assert_eq!(situacao, esperada, "{dia}");
    }
    let e = p.estatisticas().await;
    assert_eq!((e.acertos, e.faltas, e.entradas), (1, 1, 1));
}

#[tokio::test]
async fn cache_respeita_o_limite_em_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let pool = banco_referencia(dir.path()).await;
    let limite = 8 * 1024;
    let p = ProvedorSqlite::com_limite(pool.clone(), limite);
    let codigos: Vec<u32> = sqlx::query_scalar("SELECT codigo FROM municipios LIMIT 300")
        .fetch_all(&pool)
        .await
        .unwrap();
    for codigo in codigos {
        p.municipio(ibge(codigo)).await.unwrap();
    }
    let e = p.estatisticas().await;
    assert!(e.bytes <= limite, "{} > {limite}", e.bytes);
    assert!(e.entradas > 0 && e.entradas < 300, "{}", e.entradas);
}

#[tokio::test]
async fn limpar_esvazia_e_a_proxima_consulta_le_o_banco() {
    let dir = tempfile::tempdir().unwrap();
    let (p, pool) = provedor(dir.path()).await;
    let antes = p.municipio(ibge(3550308)).await.unwrap();
    sqlx::query("UPDATE municipios SET nome = 'Outro' WHERE codigo = 3550308")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(p.municipio(ibge(3550308)).await.unwrap(), antes, "do cache");
    p.limpar_cache();
    assert_eq!(p.municipio(ibge(3550308)).await.unwrap().nome, "Outro");
}

#[tokio::test]
async fn erro_do_banco_nao_fica_no_cache() {
    let dir = tempfile::tempdir().unwrap();
    let (p, pool) = provedor(dir.path()).await;
    sqlx::query("ALTER TABLE paises RENAME TO paises_fora")
        .execute(&pool)
        .await
        .unwrap();
    assert!(matches!(
        p.pais(1058).await,
        Err(ErroProvedor::Indisponivel(_))
    ));
    sqlx::query("ALTER TABLE paises_fora RENAME TO paises")
        .execute(&pool)
        .await
        .unwrap();
    assert!(p.pais(1058).await.is_ok());
}

#[tokio::test]
async fn preaquecimento_carrega_ufs_emitentes_e_produtos() {
    let dir = tempfile::tempdir().unwrap();
    let (p, pool) = provedor(dir.path()).await;
    sqlx::raw_sql(
        "INSERT INTO emitentes (documento, razao_social, ie, regime, logradouro, numero, bairro,
             municipio_codigo, cep, criado_em, atualizado_em)
         VALUES ('06157250000116', 'X', '1', 'simples', 'R', '1', 'B', 3550308, '01001000', 'x', 'x');
         INSERT INTO unidades (id, sigla) VALUES (1, 'UN');
         INSERT INTO perfis_tributarios (id, nome, cfop_interno, icms_codigo, pis_cst, cofins_cst,
             criado_em, atualizado_em) VALUES (1, 'P', 5102, '102', '49', '49', 'x', 'x');
         INSERT INTO produtos (codigo, descricao, unidade_id, preco, ncm, perfil_tributario_id,
             criado_em, atualizado_em) VALUES ('1', 'Água', 1, 10000, '22021000', 1, 'x', 'x');",
    )
    .execute(&pool)
    .await
    .unwrap();
    p.preaquecer().await;
    let frio = p.estatisticas().await;
    assert!(frio.entradas > 27 + 12, "{}", frio.entradas);
    // Nada disto volta ao banco.
    p.uf(Uf::SP).await.unwrap();
    p.aliquotas_ibs_cbs(ibge(3550308), hoje()).await.unwrap();
    p.ncm(&ncm("22021000"), hoje()).await.unwrap();
    p.tributos_aproximados(&ncm("22021000"), None, Uf::SP, hoje())
        .await
        .unwrap();
    p.endpoint(&ConsultaEndpoint {
        orgao: Orgao::Uf(Uf::SP),
        modelo: Some(Modelo::Nfce),
        ambiente: Ambiente::Homologacao,
        servico: Servico::UrlQrCode,
    })
    .await
    .unwrap();
    assert_eq!(p.estatisticas().await.faltas, frio.faltas);
}
