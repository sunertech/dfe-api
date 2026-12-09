# DFe-API — memória do projeto

Este arquivo e `.claude/rules/*.md` são a memória do projeto para o Claude Code: entram no git e são revisados como qualquer outra alteração. A memória automática (`~/.claude/projects/.../memory`) fica desligada.

## Documentos

- [`docs/plano.md`](docs/plano.md): arquitetura, fluxos, etapas F0–F10 (§9) e decisões tomadas (§11).
- [`docs/decisoes-em-aberto.md`](docs/decisoes-em-aberto.md): decisões pendentes (A10 em diante). Quando uma for decidida, vai para o §11 do plano com o mesmo número.
- [`docs/banco.md`](docs/banco.md), [`docs/endpoints.md`](docs/endpoints.md) e [`docs/storage.md`](docs/storage.md): atualizar junto com o código que eles descrevem.

## Como trabalhar

- Implementar por etapa do plano, com um commit por etapa. Etapa grande é dividida em subetapas (F1.a, F1.b…), com um commit por subetapa.
- Cada etapa traz os próprios testes, que precisam passar sem quebrar os demais.
- Antes de cada commit:
  - `cargo fmt`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
- Dependência só entra no `Cargo.toml` na etapa que a usa (o cargo avisa dependência sem uso).
- Identificadores, mensagens e documentação em português, como na DFe-Lib.
