# DFe-API

Servidor fiscal local em Rust: expõe a [DFe-Lib](../DFe-Lib) ao PDV por HTTP autenticado, guarda cadastros, vendas, notas e XMLs em SQLite e opera independente da nuvem.

Documentação em [`docs/`](docs/): [plano](docs/plano.md), [banco](docs/banco.md), [endpoints](docs/endpoints.md), [armazenamento](docs/storage.md) e [decisões em aberto](docs/decisoes-em-aberto.md).

## Uso

```sh
dfe-api gerar-token        # valor para DFE_TOKEN
dfe-api gerar-chave        # valor para DFE_CHAVE_MESTRA
dfe-api servir             # sobe a API (na 1ª vez copia o banco inicial para DFE_BANCO)
dfe-api migrar             # aplica migrações pendentes e sai
dfe-api importar ibpt TabelaIBPTaxSP26.2.D.csv   # importa uma tabela de referência
dfe-api atualizar-referencia banco-inicial.db    # troca as tabelas com versão diferente
```

Copie `.env.example` para `.env` **no diretório do executável** e preencha `DFE_TOKEN` e `DFE_CHAVE_MESTRA`. Variáveis já definidas no ambiente do processo têm precedência sobre o `.env`.

A distribuição leva o executável e o `banco-inicial.db` lado a lado. O banco inicial é gerado a partir de [`dados/`](dados/ORIGEM.md), sem precisar do `.env`:

```sh
dfe-api preparar-banco --dados dados --saida banco-inicial.db
```

## Desenvolvimento

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```
