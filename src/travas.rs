//! Travas em memória: uma nota ou venda só é processada por um caminho de cada vez (rota ou
//! worker). A API é um processo só, então não precisa de trava no banco.

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};

/// O que está sendo processado.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Trava {
    /// Nota.
    Nota(i64),
    /// Venda.
    Venda(i64),
    /// Backup.
    Backup,
}

/// Travas tomadas.
#[derive(Debug, Clone, Default)]
pub struct Travas(Arc<Mutex<HashSet<Trava>>>);

/// Solta a trava ao sair de escopo.
#[derive(Debug)]
pub struct Guarda {
    travas: Travas,
    trava: Trava,
}

impl Travas {
    /// Toma a trava; `None` se ela já está tomada.
    pub fn tentar(&self, trava: Trava) -> Option<Guarda> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(trava)
            .then(|| Guarda {
                travas: self.clone(),
                trava,
            })
    }
}

impl Drop for Guarda {
    fn drop(&mut self) {
        self.travas
            .0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&self.trava);
    }
}

#[cfg(test)]
mod testes {
    use super::*;

    #[test]
    fn uma_de_cada_vez() {
        let travas = Travas::default();
        let guarda = travas.tentar(Trava::Nota(1));
        assert!(guarda.is_some());
        assert!(travas.tentar(Trava::Nota(1)).is_none());
        assert!(travas.tentar(Trava::Nota(2)).is_some());
        assert!(travas.tentar(Trava::Venda(1)).is_some());
        drop(guarda);
        assert!(travas.tentar(Trava::Nota(1)).is_some());
    }
}
