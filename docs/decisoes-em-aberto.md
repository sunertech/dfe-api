# DFe-API — Decisões em aberto

> Complementa a seção 11 de [`plano.md`](plano.md). As decisões seguem a numeração de lá (A1 a A9 já tomadas). Quando uma for decidida, ela vai para "Decisões" no `plano.md` com o mesmo número, o texto dos documentos é ajustado e ela sai daqui.
>
> Situação em 09/12/2026, depois de incluir o banco inicial, a tabela NCM, o cache do `Provedor` e o [`storage.md`](storage.md). A17 (compressão) foi decidida: gzip nível 6, sem dicionário. A18 (órgão das URLs da NFC-e) foi resolvida na DFe-Lib. A19 (modelos exatos do cClassTrib) e A20 (descrição curta e completa) foram decididas junto com a importação da planilha oficial.

| # | Assunto | Hoje no plano | Recomendação |
|---|---|---|---|
| A10 | `synchronous` do SQLite | `FULL` | Manter `FULL` |
| A11 | Como o banco inicial chega na máquina | Arquivo ao lado do executável | Manter |
| A12 | Onde validar o NCM antes de emitir | Em aberto (cadastro de produto já valida) | Método novo no `Provedor` da Lib |
| A13 | XML `assinado` depois da autorização | Mantido | Apagar quando o `autorizado` for gravado |
| A14 | Arquivo morto anual | Banco único | XMLs e snapshots dos anos fechados num arquivo por ano |
| A15 | Snapshot `notas.payload` | JSON em texto | JSON em gzip junto com os XMLs |
| A16 | Cópia em nuvem (S3/R2) | Não existe | Fora do v1, desenhada |
| A21 | Base do PIS/COFINS com o ICMS | Valor do item, com o ICMS dentro | Excluir o ICMS (Tema 69 do STF), na Lib |
| A22 | DANFSe (PDF da NFS-e) | Não é gerado (`409`) | Gerar na Lib, no leiaute da NT 008/2026 |

---

## A10 — `synchronous` do SQLite

**Contexto.** O plano usa `FULL`. O texto original do `storage.md` sugeria `NORMAL`. Em WAL, o `NORMAL` não corrompe o banco, mas uma queda de energia pode desfazer os últimos commits.

**Opções.**

1. `FULL`.
2. `NORMAL`.

**Recomendação.** `FULL`. Numa NFC-e em contingência, o consumidor já levou o cupom com aquele número e aquela chave, então perder o XML assinado é grave. O custo é uma gravação forçada no disco por commit, irrelevante a 1.000 notas por dia.

---

## A11 — Como o banco inicial chega na máquina

**Contexto.** O banco inicial (plano §7.10) tem todas as tabelas de referência importadas: 65 MB com os dados de 09/12/2026, quase tudo do IBPT das 27 UFs (328 mil linhas).

**Opções.**

1. Arquivo `banco-inicial.db` ao lado do executável (`DFE_BANCO_INICIAL`).
2. Embutido no binário, comprimido, e extraído na primeira execução.

**Recomendação.** Opção 1.

- O binário fica pequeno.
- O mesmo arquivo serve de pacote de atualização (`atualizar-referencia`).
- O build não precisa rodar migrações nem importações.

Custo: o produto deixa de ser um binário único (o §1 do plano já diz "binário acompanhado do banco inicial").

---

## A12 — Onde validar o NCM antes de emitir

**Contexto.** O cadastro de produto já valida o NCM contra a tabela `ncms`. Falta a emissão, que também recebe NCM por payload na emissão avulsa (`POST /v1/nfce` com dados completos do item) e pode usar um produto cadastrado antes de o NCM ser extinto. A SEFAZ rejeita NCM inexistente. Em contingência, essa rejeição só aparece depois que o consumidor levou o cupom.

**Opções.**

1. Só na API, na montagem da nota, antes de chamar `verificar`.
2. Método novo na Lib, `TabelasTributarias::ncm(&Ncm, data) -> Result<Option<NcmInfo>, ErroProvedor>`, chamado pelo `verificar`. A implementação padrão devolve `Ok(None)` ("sem tabela, não verifica"), então outros provedores não quebram.

**Recomendação.** Opção 2. O `verificar` já é o lugar das regras, roda antes de reservar o número e aponta o campo (`itens[2].produto.ncm`). Exige mudar a DFe-Lib: `docs/interfaces.md` §2 e a etapa E2.

---

## A13 — XML `assinado` depois da autorização

**Contexto.** Hoje a tabela `xmls` guarda o `assinado` e o `autorizado` (procNFe) de cada nota. O procNFe contém o XML assinado.

**Opções.**

1. Manter os dois.
2. Apagar o `assinado` quando o `autorizado` for gravado, na mesma transação. Enquanto não houver `autorizado` (rejeitada, contingência, incerta), o `assinado` fica.

**Recomendação.** Opção 2. Corta cerca de metade do espaço de XML ([`storage.md`](storage.md) §2), e a regra "documento fiscal nunca é apagado" continua valendo, porque o conteúdo segue dentro do procNFe. Condição: a Lib precisa montar o procNFe com o texto assinado original, sem gerar o XML de novo. Hoje a Lib não documenta isso.

---

## A14 — Arquivo morto anual

**Contexto.** O `storage.md` sugere manter o banco ativo leve e arquivar os anos fechados. No restaurante grande, o XML soma ~6,3 GB em 5 anos em gzip, e o backup diário (`VACUUM INTO`) copia tudo.

**Opções.**

1. Banco único, como hoje.
2. Os XMLs e os snapshots (A15) dos anos fechados vão para `storage/arquivo/xmls-AAAA.db`. O resumo (`notas`, `nota_itens`, `notas_historico`, vendas) fica no banco ativo.
3. O ano inteiro vai para o arquivo.

**Recomendação.** Opção 2.

- O backup diário fica pequeno.
- Os relatórios de qualquer ano continuam num banco só.
- Os anos fechados não mudam mais, então são copiados uma vez.
- `GET /v1/notas/{id}/xml` e a exportação leem o arquivo do ano quando `notas.arquivo` estiver preenchido.

Regras:

- Só arquiva notas em estado final (`autorizada`, `cancelada`, `substituida`, `denegada`, `inutilizada`).
- Só começa `arquivar_apos_meses` depois da virada do ano (padrão 3, em `configuracoes`), por causa de eventos que chegam atrasados.
- O processo tem duas etapas que podem ser repetidas sem efeito colateral:
  1. copiar para o arquivo e conferir o `sha256`;
  2. marcar `notas.arquivo` e apagar do banco ativo, seguido de `PRAGMA incremental_vacuum`.

  As etapas são separadas porque o SQLite em WAL não garante que uma transação entre bancos anexados seja atômica.
- O arquivo do ano entra no backup uma vez, quando é fechado.

Se aprovada:

- **plano.md:** `DFE_ARQUIVO` (padrão `storage/arquivo`), `src/db/arquivo.rs`, tarefa no worker `manutencao`, etapa F7 e testes (move, lê o arquivo sem o banco ativo, retoma depois de uma queda).
- **banco.md:** coluna `notas.arquivo`.

---

## A15 — Snapshot `notas.payload`

**Contexto.** `notas.payload` guarda o JSON completo da entidade usada para gerar o XML (decisão "snapshot" do plano), sem compressão, no banco ativo.

**Opções.**

1. Manter como JSON em texto em `notas`.
2. Comprimir com gzip e guardar como uma linha `tipo = 'snapshot'` na tabela de conteúdos. Nesse caso, `xmls` passa a se chamar `conteudos`, porque deixa de guardar só XML.

**Recomendação.** Opção 2. O snapshot sai do banco ativo junto com os XMLs (A14); sem isso, o banco ativo continua guardando o JSON completo de cada nota. Perde-se o `CHECK json_valid`, e a validação passa a ser feita na leitura. Se aprovada, a troca de nome de `xmls` para `conteudos` passa pelo `plano.md` (A1, §7.12), pelo `banco.md` e pelo `storage.md`.

---

## A16 — Cópia em nuvem (S3 / Cloudflare R2)

**Contexto.** O `storage.md` sugere manter uma cópia na nuvem. O plano diz que a operação é 100% independente da nuvem.

**Opções.**

1. No v1.
2. Fora do v1, com o desenho pronto: o worker `replicador` envia os backups e os arquivos anuais (A14) para um bucket configurado, e a falha de envio vira alerta, nunca bloqueio.

**Recomendação.** Opção 2. A operação continua sem depender da nuvem. Como nada fiscal é apagado localmente, o prazo de guarda (5 anos ou mais) só pesa na cópia externa.

---

## A21 — Base do PIS/COFINS com o ICMS

**Contexto.** Apareceu na F3, ao simular um perfil do regime normal: numa venda de R$ 100,00 com ICMS de 18%, a Lib calcula o PIS sobre R$ 100,00. O STF decidiu (Tema 69, RE 574.706) que o ICMS destacado não compõe a base do PIS e da COFINS, o que daria R$ 82,00. Só afeta o regime normal (CST 01/02 com alíquota) e só até 31/12/2026, quando o PIS e a COFINS dão lugar à CBS.

**Opções.**

1. Deixar como está: quem precisar informa a base na emissão avulsa.
2. Excluir o ICMS próprio da base na Lib, com uma opção por emitente para quem não quiser.

**Recomendação.** Opção 2, confirmando antes com o contador. Como a regra vale só até o fim de 2026, também é razoável não fazer nada se nenhum emitente do regime normal entrar em produção até lá.

---

## A22 — DANFSe

**Contexto.** O plano previa baixar o DANFSe (PDF da NFS-e) do ADN. Essa API foi suspensa em 03/08/2026, e a Nota Técnica SE/CGNFS-e 008/2026 passou a geração do PDF para o emissor, com leiaute definido. A DFe-Lib ainda não gera esse documento, então `GET /v1/notas/{id}/danfe` responde `409` na NFS-e. O XML e a consulta no portal nacional continuam disponíveis.

**Opções.**

1. Gerar o DANFSe na DFe-Lib, no leiaute da nota técnica, como já é feito com o DANFE.
2. Deixar sem PDF: quem precisar consulta a nota no portal nacional.

**Recomendação.** Opção 1, antes de usar a NFS-e em produção. É preciso ler a nota técnica inteira: as datas de obrigatoriedade foram prorrogadas mais de uma vez.
