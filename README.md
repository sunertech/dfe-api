# DFe-API

Servidor fiscal local em Rust: expõe a [DFe-Lib](../DFe-Lib) ao PDV por HTTP autenticado, guarda cadastros, vendas, notas e XMLs em SQLite e opera independente da nuvem.

Documentação em [`docs/`](docs/): [plano](docs/plano.md), [banco](docs/banco.md), [endpoints](docs/endpoints.md), [armazenamento](docs/storage.md) e [decisões em aberto](docs/decisoes-em-aberto.md).

## Uso

```sh
dfe-api gerar-token        # valor para DFE_TOKEN
dfe-api gerar-chave        # valor para DFE_CHAVE_MESTRA
```

Copie `.env.example` para `.env` **no diretório do executável** e preencha `DFE_TOKEN` e `DFE_CHAVE_MESTRA`. Variáveis já definidas no ambiente do processo têm precedência sobre o `.env`.

## Desenvolvimento

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```
