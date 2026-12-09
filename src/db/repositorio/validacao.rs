//! Normalização e validação dos campos dos cadastros: junta todos os problemas antes de
//! responder `400`.

use std::fmt::Display;

use sqlx::{AssertSqlSafe, SqlitePool};

use crate::erro::{ErroApi, ErroCampo};

/// Problemas encontrados.
#[derive(Debug, Default)]
pub struct Erros(Vec<ErroCampo>);

impl Erros {
    /// Sem problemas.
    pub fn new() -> Self {
        Self::default()
    }

    /// Anota um problema.
    pub fn anotar(&mut self, campo: impl Into<String>, mensagem: impl Into<String>) {
        self.0.push(ErroCampo::new(campo, mensagem));
    }

    /// Anota quando a condição não vale.
    pub fn exigir(&mut self, vale: bool, campo: &str, mensagem: impl Into<String>) {
        if !vale {
            self.anotar(campo, mensagem);
        }
    }

    /// Anota o erro de uma conversão e devolve o valor quando ela deu certo.
    pub fn conferir<T, E: Display>(&mut self, campo: &str, resultado: Result<T, E>) -> Option<T> {
        match resultado {
            Ok(v) => Some(v),
            Err(e) => {
                self.anotar(campo, e.to_string());
                None
            }
        }
    }

    /// Texto obrigatório: tira os espaços das pontas e confere o tamanho.
    pub fn texto(&mut self, campo: &str, valor: &mut String, maximo: usize) {
        *valor = valor.trim().to_string();
        if valor.is_empty() {
            self.anotar(campo, "obrigatório");
        } else {
            self.tamanho(campo, valor, maximo);
        }
    }

    /// Justificativa que vai no XML: de 15 caracteres ao máximo, só com o que o XSD aceita.
    pub fn justificativa(&mut self, campo: &str, valor: &mut String, maximo: usize) {
        self.texto(campo, valor, maximo);
        self.exigir(
            valor.is_empty() || valor.chars().count() >= 15,
            campo,
            "ao menos 15 caracteres",
        );
        self.exigir(
            valor.chars().all(|c| (' '..='ÿ').contains(&c)),
            campo,
            "só letras, números e pontuação comuns, numa linha",
        );
    }

    /// Texto opcional: tira os espaços das pontas; vazio vira ausente.
    pub fn opcional(&mut self, campo: &str, valor: &mut Option<String>, maximo: usize) {
        *valor = valor
            .take()
            .map(|v| v.trim().to_string())
            .filter(|v| !v.is_empty());
        if let Some(v) = valor {
            self.tamanho(campo, v, maximo);
        }
    }

    /// Opcional só com dígitos (a máscara é descartada), com um dos tamanhos dados.
    pub fn digitos(&mut self, campo: &str, valor: &mut Option<String>, tamanhos: &[usize]) {
        *valor = valor
            .take()
            .map(|v| so_digitos(&v))
            .filter(|v| !v.is_empty());
        if let Some(v) = valor
            && !tamanhos.contains(&v.len())
        {
            let lista: Vec<String> = tamanhos.iter().map(usize::to_string).collect();
            self.anotar(campo, format!("informe {} dígitos", lista.join(" ou ")));
        }
    }

    fn tamanho(&mut self, campo: &str, valor: &str, maximo: usize) {
        if valor.chars().count() > maximo {
            self.anotar(campo, format!("até {maximo} caracteres"));
        }
    }

    /// Confere se um registro existe na tabela (`coluna = valor`).
    pub async fn existe(
        &mut self,
        pool: &SqlitePool,
        campo: &str,
        tabela: &'static str,
        coluna: &'static str,
        valor: i64,
    ) -> Result<bool, ErroApi> {
        let achado: Option<i64> = sqlx::query_scalar(AssertSqlSafe(format!(
            "SELECT 1 FROM {tabela} WHERE {coluna} = ?"
        )))
        .bind(valor)
        .fetch_optional(pool)
        .await?;
        if achado.is_none() {
            self.anotar(campo, format!("{valor} não existe"));
        }
        Ok(achado.is_some())
    }

    /// Quantos problemas até aqui.
    pub fn quantos(&self) -> usize {
        self.0.len()
    }

    /// Nenhum problema até aqui?
    pub fn vazio(&self) -> bool {
        self.0.is_empty()
    }

    /// `Err` com todos os problemas, se houver algum.
    pub fn concluir(self) -> Result<(), ErroApi> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(ErroApi::validacao(self.0))
        }
    }
}

/// Só os dígitos do texto.
pub fn so_digitos(texto: &str) -> String {
    texto.chars().filter(char::is_ascii_digit).collect()
}
