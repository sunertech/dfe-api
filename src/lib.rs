//! DFe-API: servidor fiscal local que expõe a DFe-Lib ao PDV por HTTP autenticado
//! (ver `docs/plano.md`).

pub mod config;
pub mod erro;
pub mod estado;
pub mod logs;
pub mod rotas;
pub mod seguranca;
