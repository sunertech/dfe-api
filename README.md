# DFe-API

Emita **NFC-e, NF-e e NFS-e** do seu PDV com uma chamada HTTP, de qualquer linguagem. A DFe-API roda no Windows, na máquina da loja: calcula os impostos, numera, transmite e continua emitindo NFC-e sem internet.

> **Versão de teste.** Ainda não foi homologada com a SEFAZ. Não use em produção.

## Instalar

1. Baixe o `dfe-api-windows-x64.zip` em [Releases](https://github.com/sunertech/dfe-api/releases) e extraia em `C:\Program Files\dfe-api`.
2. Abra o **PowerShell como administrador** e rode:

```powershell
cd "C:\Program Files\dfe-api"
"DFE_TOKEN=$(.\dfe-api gerar-token)", "DFE_CHAVE_MESTRA=$(.\dfe-api gerar-chave)" | Set-Content .env -Encoding ascii
.\dfe-api instalar-servico
```

Pronto: a API está em `http://127.0.0.1:8750` e inicia junto com o Windows. O token que o PDV vai usar está no arquivo `.env`:

```powershell
Get-Content .env
```

Guarde uma cópia desse arquivo em lugar seguro: sem a chave, o certificado do backup não abre.

## Emitir a primeira nota

1. [Configure a loja](docs/api/configuracao.md): emitente, certificado, CSC, série, caixa e produtos. Faça isso uma vez só.
2. Venda:

```powershell
$token = 'cole aqui o DFE_TOKEN'
$venda = '{"caixa_id":1,"itens":[{"produto_id":1,"quantidade":"2"}],"pagamentos":[{"forma_pagamento_id":1,"valor":"30.00"}],"finalizar":true}'
Invoke-RestMethod http://127.0.0.1:8750/v1/vendas -Method Post -Body $venda -ContentType application/json -Headers @{
    Authorization     = "Bearer $token"
    'Idempotency-Key' = [guid]::NewGuid()
}
```

A resposta traz a nota autorizada e o cupom em linhas, pronto para a impressora.

## Integrar com ajuda de IA

A documentação inteira cabe num arquivo. Cole isto no seu assistente:

> Leia https://raw.githubusercontent.com/sunertech/dfe-api/main/llms-full.txt e integre o meu PDV à DFe-API.

## Documentação

| Assunto | Página |
|---|---|
| Regras gerais e exemplos em PowerShell, JavaScript e PHP | [Começo rápido](docs/api/inicio.md) |
| Emitente, certificado, séries e caixas | [Configurar a loja](docs/api/configuracao.md) |
| Produtos, impostos e clientes | [Cadastros](docs/api/cadastros.md) |
| Vender e imprimir o cupom | [Vendas e cupom](docs/api/vendas.md) |
| NFC-e, NF-e, NFS-e, cancelamento e correção | [Notas fiscais](docs/api/notas.md) |
| Quando a SEFAZ cai | [SEFAZ fora do ar e avisos](docs/api/contingencia.md) |
| Contador, relatórios e backup | [Relatórios](docs/api/relatorios.md) |
| Códigos de erro | [Erros](docs/api/erros.md) |

## Atualizar e remover

Num PowerShell de administrador, na pasta da instalação:

```powershell
sc.exe stop dfe-api            # depois troque o dfe-api.exe e o banco-inicial.db pelos da versão nova
.\dfe-api instalar-servico     # confere o banco e inicia de novo
```

```powershell
.\dfe-api desinstalar-servico  # remove o serviço; o .env e os dados ficam na pasta
```

Enquanto for versão de teste, uma atualização pode não aceitar o banco da anterior. Nesse caso a instalação avisa, sem mexer nele.

## Desenvolvimento

A API usa a [DFe-Lib](https://github.com/sunertech/dfe-lib), que fica numa pasta ao lado:

```sh
git clone https://github.com/sunertech/dfe-lib DFe-Lib
git clone https://github.com/sunertech/dfe-api DFe-API
vcpkg install "libxml2[core]:x64-windows-static-md"
cd DFe-API
cargo test
powershell -ExecutionPolicy Bypass -File scripts/gerar-release.ps1   # executável e banco inicial em target/
```

Arquitetura e decisões: [plano](docs/plano.md), [banco](docs/banco.md) e [comparativo](docs/comparativo.md) com sped-nfe, ACBr e dfe.

Para publicar uma versão, crie uma tag: o GitHub testa, compila e publica o `.zip`.

```sh
git tag v0.1.0-beta.1
git push origin v0.1.0-beta.1
```

## Licença

[MIT](LICENSE)
