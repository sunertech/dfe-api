//! URLs dos webservices (tabela `webservices`).

use async_trait::async_trait;
use dfe::comum::Modelo;
use dfe::provedor::{ConsultaEndpoint, Endpoint, ErroProvedor, Webservices};

use super::cache::{Chave, Valor};
use super::{
    ProvedorSqlite, indisponivel, texto_do_ambiente, texto_do_orgao, texto_do_servico, trocado,
};

#[async_trait]
impl Webservices for ProvedorSqlite {
    async fn endpoint(&self, consulta: &ConsultaEndpoint) -> Result<Endpoint, ErroProvedor> {
        let orgao = texto_do_orgao(consulta.orgao);
        let modelo = match consulta.modelo {
            Some(Modelo::Nfe) => "nfe",
            Some(Modelo::Nfce) => "nfce",
            None => "nfse",
        };
        let ambiente = texto_do_ambiente(consulta.ambiente);
        let servico = texto_do_servico(consulta.servico);
        let valor = self
            .cache
            .obter(Chave::Endpoint(*consulta), async {
                let linha: Option<(String, String, Option<String>)> = sqlx::query_as(
                    "SELECT url, versao, operacao_soap FROM webservices
                     WHERE orgao = ? AND modelo = ? AND ambiente = ? AND servico = ?",
                )
                .bind(orgao)
                .bind(modelo)
                .bind(ambiente)
                .bind(&servico)
                .fetch_optional(&self.pool)
                .await
                .map_err(indisponivel)?;
                Ok(Valor::Endpoint(linha.map(
                    |(url, versao, operacao_soap)| Endpoint {
                        url,
                        versao,
                        operacao_soap,
                    },
                )))
            })
            .await?;
        match valor.as_ref() {
            Valor::Endpoint(Some(e)) => Ok(e.clone()),
            Valor::Endpoint(None) => Err(ErroProvedor::NaoEncontrado(format!(
                "webservice {servico} do órgão {orgao} ({modelo}, {ambiente})"
            ))),
            _ => Err(trocado("webservices")),
        }
    }
}
