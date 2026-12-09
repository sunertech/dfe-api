//! F0: token, `Host`, CORS, erros em problem+json, `/v1/saude` e `/v1/sistema` (plano §5).

mod comum;

use axum::body::Body;
use axum::http::{Method, StatusCode, header};
use comum::*;
use dfe_api::seguranca::host::{host_permitido, sem_porta};

/// O `TempDir` precisa viver enquanto o banco estiver em uso.
struct App {
    _dir: tempfile::TempDir,
    router: axum::Router,
}

impl std::ops::Deref for App {
    type Target = axum::Router;
    fn deref(&self) -> &axum::Router {
        &self.router
    }
}

async fn app(extras: &[(&str, &str)]) -> App {
    let dir = tempfile::tempdir().unwrap();
    let router = comum::app(dir.path(), extras).await;
    App { _dir: dir, router }
}

#[tokio::test]
async fn saude_e_publica_e_so_diz_ok() {
    let app = app(&[]).await;
    let r = chamar(
        &app,
        pedido(Method::GET, "/v1/saude", None)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(json(r).await, serde_json::json!({ "status": "ok" }));
}

#[tokio::test]
async fn sem_token_da_401_generico_em_problem_json() {
    let app = app(&[]).await;
    let r = chamar(
        &app,
        pedido(Method::GET, "/v1/sistema", None)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(tipo(&r), "application/problem+json");
    assert_eq!(r.headers()[header::WWW_AUTHENTICATE], "Bearer");
    let corpo = json(r).await;
    assert_eq!(corpo["status"], 401);
    assert_eq!(corpo["type"], "https://dfe-api.local/erros/nao-autorizado");
    assert!(corpo.get("detail").is_none());
}

#[tokio::test]
async fn token_errado_ou_esquema_errado_da_401() {
    let app = app(&[]).await;
    for valor in [
        "Bearer outro-token-0123456789abcdef-XYZ".to_string(),
        format!("Basic {TOKEN}"),
        TOKEN.to_string(),
        format!("Bearer {TOKEN}x"),
        "Bearer ".to_string(),
    ] {
        let r = chamar(
            &app,
            pedido(Method::GET, "/v1/sistema", None)
                .header(header::AUTHORIZATION, valor.as_str())
                .body(Body::empty())
                .unwrap(),
        )
        .await;
        assert_eq!(r.status(), StatusCode::UNAUTHORIZED, "{valor}");
    }
}

#[tokio::test]
async fn token_certo_libera_o_sistema() {
    let app = app(&[]).await;
    // O esquema não diferencia maiúsculas.
    let r = chamar(
        &app,
        pedido(Method::GET, "/v1/sistema", None)
            .header(header::AUTHORIZATION, format!("bearer {TOKEN}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(r.status(), StatusCode::OK);
    let corpo = json(r).await;
    assert_eq!(corpo["versao"], env!("CARGO_PKG_VERSION"));
    assert_eq!(corpo["host_loopback"], true);
    assert!(corpo["iniciado_em"].as_str().unwrap().ends_with('Z'));
    assert!(corpo["uptime_s"].is_u64());
}

#[tokio::test]
async fn rota_inexistente_exige_token_antes_do_404() {
    let app = app(&[]).await;
    let sem = chamar(
        &app,
        pedido(Method::GET, "/v1/nao-existe", None)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(sem.status(), StatusCode::UNAUTHORIZED);
    let com = chamar(&app, get("/v1/nao-existe")).await;
    assert_eq!(com.status(), StatusCode::NOT_FOUND);
    assert_eq!(tipo(&com), "application/problem+json");
    assert_eq!(
        json(com).await["type"],
        "https://dfe-api.local/erros/nao-encontrado"
    );
}

#[tokio::test]
async fn host_fora_da_lista_da_403_mesmo_com_token() {
    let app = app(&[]).await;
    for host in ["evil.example.com", "evil.example.com:8750", "192.168.0.10"] {
        let r = chamar(&app, com_host(get("/v1/sistema"), host)).await;
        assert_eq!(r.status(), StatusCode::FORBIDDEN, "{host}");
        assert_eq!(tipo(&r), "application/problem+json");
    }
    // A saúde também passa pela validação do Host.
    let saude = pedido(Method::GET, "/v1/saude", None)
        .body(Body::empty())
        .unwrap();
    let r = chamar(&app, com_host(saude, "evil.example.com")).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
    // Dois Host (um permitido e outro não) são recusados.
    let duplo = pedido(Method::GET, "/v1/sistema", Some(TOKEN))
        .header(header::HOST, "evil.example.com")
        .body(Body::empty())
        .unwrap();
    assert_eq!(duplo.headers().get_all(header::HOST).iter().count(), 2);
    let r = chamar(&app, duplo).await;
    assert_eq!(r.status(), StatusCode::FORBIDDEN);
}

#[tokio::test]
async fn hosts_permitidos_com_e_sem_porta() {
    let app = app(&[("DFE_HOSTS_PERMITIDOS", "localhost,127.0.0.1,[::1],caixa1")]).await;
    for host in [
        "localhost",
        "LOCALHOST:8750",
        "127.0.0.1",
        "[::1]:8750",
        "Caixa1:80",
    ] {
        let r = chamar(&app, com_host(get("/v1/sistema"), host)).await;
        assert_eq!(r.status(), StatusCode::OK, "{host}");
    }
}

#[test]
fn porta_e_tirada_do_host() {
    assert_eq!(sem_porta("localhost:8750"), "localhost");
    assert_eq!(sem_porta("[::1]:8750"), "[::1]");
    assert_eq!(sem_porta("[::1]"), "[::1]");
    assert_eq!(sem_porta("127.0.0.1"), "127.0.0.1");
    assert!(!host_permitido("localhost.evil.com", &["localhost".into()]));
}

#[tokio::test]
async fn cors_desligado_nao_manda_cabecalho() {
    let app = app(&[]).await;
    let r = chamar(
        &app,
        pedido(Method::GET, "/v1/saude", None)
            .header(header::ORIGIN, "http://localhost:3000")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(
        r.headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );
}

#[tokio::test]
async fn cors_ligado_so_para_as_origens_listadas() {
    let app = app(&[("DFE_CORS_ORIGENS", "http://localhost:3000")]).await;
    let preflight = |origem: &str| {
        pedido(Method::OPTIONS, "/v1/sistema", None)
            .header(header::ORIGIN, origem)
            .header(header::ACCESS_CONTROL_REQUEST_METHOD, "GET")
            .header(header::ACCESS_CONTROL_REQUEST_HEADERS, "authorization")
            .body(Body::empty())
            .unwrap()
    };
    let r = chamar(&app, preflight("http://localhost:3000")).await;
    assert_eq!(r.status(), StatusCode::OK);
    assert_eq!(
        r.headers()[header::ACCESS_CONTROL_ALLOW_ORIGIN],
        "http://localhost:3000"
    );
    let r = chamar(&app, preflight("http://evil.example.com")).await;
    assert!(
        r.headers()
            .get(header::ACCESS_CONTROL_ALLOW_ORIGIN)
            .is_none()
    );
}
