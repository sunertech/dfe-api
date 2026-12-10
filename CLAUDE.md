# DFe-API — memória do projeto

Este arquivo e `.claude/rules/*.md` são a memória do projeto para o Claude Code: entram no git e são revisados como qualquer outra alteração. A memória automática (`~/.claude/projects/.../memory`) fica desligada.

## Documentos

- [`docs/plano.md`](docs/plano.md): arquitetura, fluxos, etapas F0–F10 (§9) e decisões tomadas (§11).
- [`docs/decisoes-em-aberto.md`](docs/decisoes-em-aberto.md): decisões pendentes (A10 em diante). Quando uma for decidida, vai para o §11 do plano com o mesmo número.
- [`docs/banco.md`](docs/banco.md), [`docs/endpoints.md`](docs/endpoints.md) e [`docs/storage.md`](docs/storage.md): atualizar junto com o código que eles descrevem.
- [`docs/api/`](docs/api/): documentação para quem integra o PDV, sem notas internas. Mudou uma rota ou um campo, atualizar a página e rodar `powershell -ExecutionPolicy Bypass -File scripts/gerar-llms.ps1`, que refaz o `llms-full.txt`.

## Como trabalhar

- Implementar por etapa do plano, com um commit por etapa. Etapa grande é dividida em subetapas (F1.a, F1.b…), com um commit por subetapa.
- Cada etapa traz os próprios testes, que precisam passar sem quebrar os demais.
- Antes de cada commit:
  - `cargo fmt`
  - `cargo clippy --all-targets -- -D warnings`
  - `cargo test`
- Dependência só entra no `Cargo.toml` na etapa que a usa (o cargo avisa dependência sem uso).
- Identificadores, mensagens e documentação em português, como na DFe-Lib.

## Banco e release

- **Enquanto o usuário não avisar que entrou em produção**, mudança no banco vai direto nas migrações existentes (0001 a 0006), sem criar a 0007.
- Depois de mexer em `migrations/` ou `dados/`, e no fim de cada etapa, rodar `powershell -ExecutionPolicy Bypass -File scripts/gerar-release.ps1`. Ele gera o executável e deixa em dia:
  - `target/banco-inicial.db` (nunca na raiz do projeto);
  - `target/release/banco-inicial.db`;
  - `target/release/storage/db/banco.db`, o banco de teste. Se as migrações mudaram, ele é recriado vazio, e o anterior fica como `banco-antigo.db`.
- Informar o tamanho do executável ao usuário.
