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
dfe-api conferir-banco banco.db   # diz se o banco serve para este executável
dfe-api instalar-servico   # instala e inicia o serviço do Windows (como administrador)
dfe-api desinstalar-servico   # para e remove o serviço, sem apagar os dados
```

Copie `.env.example` para `.env` **no diretório do executável** e preencha `DFE_TOKEN` e `DFE_CHAVE_MESTRA`. Variáveis já definidas no ambiente do processo têm precedência sobre o `.env`.

A distribuição leva o executável e o `banco-inicial.db` lado a lado. O banco inicial é gerado a partir de [`dados/`](dados/ORIGEM.md), sem precisar do `.env`:

```sh
dfe-api preparar-banco --dados dados --saida banco-inicial.db
```

## Serviço do Windows

1. Coloque `dfe-api.exe`, `banco-inicial.db` e o `.env` preenchido em `C:\Program Files\dfe-api`.
2. Num terminal de administrador, rode `dfe-api instalar-servico`.

O serviço inicia com a máquina e reinicia sozinho se falhar. A instalação deixa o `.env` e o `storage/` acessíveis só ao serviço e aos administradores, então os outros comandos (`migrar`, `importar`…) passam a precisar de um terminal de administrador.

Para atualizar a versão: `sc stop dfe-api`, troque o `dfe-api.exe` e `sc start dfe-api`. As migrações novas são aplicadas na subida.

## Desenvolvimento

```sh
cargo fmt
cargo clippy --all-targets -- -D warnings
cargo test
```

O script abaixo gera o executável release e deixa em dia as cópias do banco em `target/`:

```sh
powershell -ExecutionPolicy Bypass -File scripts/gerar-release.ps1
```
