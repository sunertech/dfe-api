//! DFe-API: servidor fiscal local que expõe a DFe-Lib ao PDV por HTTP autenticado
//! (ver `docs/plano.md`).

pub mod config;
pub mod db;
pub mod dominio;
pub mod erro;
pub mod estado;
pub mod logs;
pub mod provedor;
pub mod rotas;
pub mod seguranca;
#[cfg(windows)]
pub mod servico;
pub mod servidor;
pub mod tempo;
pub mod texto;
pub mod travas;
pub mod worker;
