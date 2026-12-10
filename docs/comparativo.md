# Comparativo: DFe-Lib + DFe-API, sped-nfe, ACBr e dfe (GrandChef)

> Feito em 09/12/2026, pela leitura do código de cada projeto. As versões analisadas e o que ficou de fora estão em [Fontes e limites](#fontes-e-limites).

## Resumo

- **DFe-Lib + DFe-API** entrega o caminho completo do PDV: recebe a venda por HTTP, calcula os tributos, numera, emite, entra em contingência e resolve sozinha as notas sem resposta. É também a mais nova, e **ainda não emitiu nenhuma nota numa SEFAZ real**.
- **ACBr** é a mais ampla: cobre quase todos os documentos fiscais, NFS-e municipal, certificado A3 e impressão. Numeração, fila e contingência ficam com a aplicação.
- **sped-nfe** é a opção madura para PHP, atualizada a cada nota técnica. Gera, assina e transmite; cálculo de tributos, banco e contingência ficam com a aplicação.
- **dfe** deu origem ao modelo de entidades da DFe-Lib e já entra em contingência sozinha. Mas só a NFC-e foi testada, e não há IBS/CBS.

**Recomendação:** trocar o dfe pela DFe-API depois da homologação, e manter sped-nfe e ACBr como referência para acompanhar as notas técnicas.

## Visão geral

| | DFe-Lib + DFe-API | sped-nfe | ACBr | dfe |
|---|---|---|---|---|
| O que é | Biblioteca Rust e servidor local com banco | Biblioteca PHP | Componentes Delphi/Lazarus, DLL (ACBrLib) e programa (ACBrMonitorPLUS) | Biblioteca PHP |
| Como integrar | HTTP e JSON, de qualquer linguagem | PHP | Delphi/Lazarus direto; outras linguagens por DLL, arquivo texto ou TCP | PHP, implementando duas classes |
| O que instalar | Um executável (27,6 MB) e um banco (65,5 MB) | PHP 7.4 ou superior, com extensões | Componentes, DLL ou programa, conforme a forma de uso | PHP 8.1 ou superior, com extensões |
| Licença | MIT | LGPL, GPL ou MIT | LGPL 2.1; os binários de produção da ACBrLib são para [assinantes do ACBr Pro](https://projetoacbr.com.br/pro/downloads/) | MIT |
| Alteração mais recente | 09/12/2026 | 08/12/2026 | 07/12/2026 | 08/06/2026 |
| Testes automatizados | 530 (294 na Lib, 236 na API) | 704 | cerca de 700, só da NF-e e NFC-e | 244 |
| Instalações | nenhuma em produção | [2,37 milhões](https://packagist.org/packages/nfephp-org/sped-nfe) no Packagist | não há número público | [172](https://packagist.org/packages/grandchef/dfe) no Packagist |

## Documentos e operações

✔ tem · — não tem

| | DFe-Lib + DFe-API | sped-nfe | ACBr | dfe |
|---|---|---|---|---|
| NFC-e (65) | ✔ | ✔ | ✔ | ✔ |
| NF-e (55) | ✔ | ✔ | ✔ | código existe, não testado |
| NFS-e Nacional | ✔ (DPS 1.01) | — | ✔ (DPS 1.01 e 1.02) | — |
| NFS-e municipal | — | — | ✔ (147 provedores) | — |
| CT-e, MDF-e e outros | — | — | ✔ | — |
| SAT CF-e | — (encerrado) | — | ✔ | ✔ |
| IBS, CBS e Imposto Seletivo | ✔ (PL_010h) | ✔ (PL_010h) | ✔ | — (esquema de março de 2024) |
| CNPJ alfanumérico | ✔ | ✔ | ✔ | — |
| QR Code da NFC-e | v2 e v3 | v2 e v3 | v2 e v3 | só v2 |
| Cancelamento e inutilização | ✔ | ✔ | ✔ | ✔ |
| Cancelamento por substituição (110112) | ✔ | ✔ | ✔ | — |
| Carta de correção | ✔ | ✔ | ✔ | — |
| EPEC e eventos da Reforma | ✔ só na Lib | ✔ | ✔ | — |
| Baixar notas recebidas e manifestar | — | ✔ | ✔ | — |
| Consulta de cadastro na SEFAZ | — | ✔ | ✔ | — |
| DANFE da NF-e | ✔ PDF A4 | [pacote sped-da](https://packagist.org/packages/nfephp-org/sped-da) | ✔ | — |
| Cupom da NFC-e | ✔ linhas, dados e PDF | pacote sped-da | ✔ | — |
| DANFSe da NFS-e | — ([A22](decisoes-em-aberto.md)) | — | ✔ | — |
| Impressão direta (ESC/POS) | — (o PDV imprime) | pacote posprint | ✔ | — |
| Envio por e-mail | — | pacote sped-mail | ✔ | — |
| Certificado A3 | — | — | ✔ | — |

## Cálculo e validação

| | DFe-Lib + DFe-API | sped-nfe | ACBr | dfe |
|---|---|---|---|---|
| Tributos por item | Calcula todos, a partir do perfil tributário do produto | A aplicação informa os valores | A aplicação informa; há um cliente para a Calculadora oficial do IBS/CBS | Calcula ICMS, IPI, PIS e COFINS |
| Totais da nota | Calcula | Calcula | A aplicação informa | Calcula |
| Tributos aproximados (IBPT) | ✔ versão 26.2.D, atualizável sem trocar o programa | pacote sped-ibpt | ✔ | ✔ tabela de agosto de 2024, dentro da biblioteca |
| Validação no XSD | Obrigatória: XML inválido não é transmitido | Ao assinar; pode ser desligada | Ao enviar | Antes de enviar |
| Regras de negócio antes do envio | ✔ erro por campo, sem gastar número | — | ✔ cerca de 170 rejeições, se a aplicação chamar | — |

## Quando a SEFAZ não responde

É onde as quatro mais se diferenciam.

| Situação | DFe-API | sped-nfe e ACBr | dfe |
|---|---|---|---|
| NFC-e sem internet | Emite off-line e transmite quando a conexão volta | A aplicação decide, muda o tipo de emissão e guarda a nota | Emite off-line; a aplicação precisa chamar `processa()` para reenviar |
| Timeout, sem saber se a nota chegou | Emite outra em contingência, consulta a original e a cancela (110112) ou inutiliza | A aplicação resolve | Avisa a aplicação, que cria as tarefas de consulta, cancelamento ou inutilização |
| NF-e com a SEFAZ parada | Muda para a SVC nos cStat 108 e 109 | A aplicação ativa a SVC | Tem os endereços da SVC, mas emite com o tipo off-line, que só vale para NFC-e |
| Computador desliga no meio do envio | Retoma pelo XML já gravado | A aplicação resolve | A aplicação resolve |
| Dois caixas emitindo juntos | Numeração reservada no banco, sem repetir | A aplicação numera | A aplicação numera |
| PDV repete o pedido | `Idempotency-Key` devolve a mesma nota | A aplicação resolve | A aplicação resolve |

O programa mais parecido com a DFe-API é o ACBrMonitorPLUS, que também roda na loja e atende qualquer linguagem. A diferença é que ele executa comandos (assinar, enviar, imprimir), enquanto a DFe-API guarda vendas e notas e cuida delas até o fim. A DFe-API também traz relatórios, exportação para o contador, backup diário e avisos ao PDV em tempo real.

## Quando usar cada uma

| Cenário | Escolha |
|---|---|
| PDV ou restaurante com NFC-e, NF-e e NFS-e Nacional | DFe-API, depois da homologação |
| Emitir em produção hoje, sistema em PHP | sped-nfe |
| Emitir em produção hoje, sistema em Delphi ou Lazarus | ACBr |
| NFS-e municipal, CT-e, MDF-e ou certificado A3 | ACBr |
| Baixar e manifestar notas de compra | sped-nfe ou ACBr |
| Sistema que já usa o dfe | Manter até a homologação da DFe-API e então migrar |

## O que falta na DFe-Lib e na DFe-API

Em ordem de prioridade:

| # | Falta | Por quê | Referência |
|---|---|---|---|
| 1 | Homologação com certificado real | Sem ela, não dá para usar em produção | — |
| 2 | DANFSe | O portal nacional deixou de gerar o PDF ([A22](decisoes-em-aberto.md)) | ACBr (`ACBrNFSeX/DANFSE`) |
| 3 | DPS 1.02 da NFS-e | A 1.01 ainda é aceita, sem data para acabar ([D8](../../DFe-Lib/docs/decisoes-em-aberto.md)) | ACBr |
| 4 | Baixar notas recebidas e manifestar | Entrada de compras | sped-nfe (`sefazDistDFe`, `sefazManifesta`) |
| 5 | Consulta de cadastro e envio por e-mail | Conveniência no cadastro de clientes e na entrega da nota | sped-nfe (`sefazCadastro`) |

Há também um risco que não se resolve com código: sped-nfe e ACBr têm comunidades que publicam correções poucos dias depois de cada nota técnica. Na DFe-Lib, esse acompanhamento depende de nós.

Ficam fora por decisão do projeto: NFS-e municipal, CT-e, MDF-e, SAT e impressão direta.

## Migração do dfe para a DFe-API

| No dfe | Na DFe-API |
|---|---|
| Aplicação PHP que instancia `Nota`, `Produto`, `Pagamento` | `POST /v1/vendas` ou `POST /v1/nfce` |
| Classe `Evento` (`onNotaAutorizada`, `onNotaRejeitada`…) | Resposta da emissão e avisos em `/v1/notificacoes` |
| Classe `Banco` (`getNotasAbertas`, `getNotasPendentes`, `getNotasTarefas`) e `processa()` agendado | Não precisa: a fila é interna |
| `onNotaContingencia` devolvendo a nota nova | Não precisa: a API gera a nota nova |
| XMLs em pastas (`autorizado`, `cancelado`…) | No banco; consulta por `/v1/notas/{id}/xml` |
| IBPT, municípios e URLs em arquivos da biblioteca | No banco inicial, atualizáveis à parte |
| NCM, CFOP e impostos informados em cada produto da nota | Cadastro de produto com perfil tributário |
| SAT CF-e | Sem equivalente |

## Fontes e limites

| Projeto | Versão analisada |
|---|---|
| DFe-Lib e DFe-API | commits `ecd835c` e `67e8cec` |
| [sped-nfe](https://github.com/nfephp-org/sped-nfe) | 13 commits depois da v5.2.11 (`4823371`, 08/12/2026) |
| [ACBr](https://projetoacbr.com.br/) | Trunk2, com registro de alterações até 07/12/2026 |
| [dfe](https://github.com/grandchef/dfe) | v5.0.11 (`3035ea4`, 08/06/2026) |

- A coluna do sped-nfe considera só esse pacote. O NFePHP tem outros (DANFE, e-mail, IBPT) citados onde se aplicam, mas não foram analisados.
- "Não tem" significa que não foi encontrado no código analisado.
- O número de testes não mede qualidade: cada projeto conta de um jeito.
- Desempenho e consumo de memória não foram medidos.
- Os números do Packagist são de 09/12/2026.
