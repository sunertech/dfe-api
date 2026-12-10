# SEFAZ fora do ar e avisos

## O que a API faz sozinha

O PDV não precisa tratar a queda da internet ou da SEFAZ. Numa NFC-e:

1. A SEFAZ não respondeu em 5 segundos: a API emite **off-line**, e o cupom sai como "emitida em contingência". A resposta é `201`.
2. A cada 30 segundos, ela tenta transmitir as pendentes.
3. Com a SEFAZ de volta, a nota passa a `autorizada`.

Se a conexão caiu no meio do envio, não dá para saber se a SEFAZ recebeu. A API emite outra nota off-line para o cliente, consulta a primeira e a cancela ou inutiliza.

Na NF-e, com a SEFAZ do estado parada, a emissão passa para a SEFAZ Virtual de Contingência. A NFS-e não tem contingência: responde `202` e é enviada depois.

**O prazo para transmitir é de 24 horas.** Perto do fim, a API cria um alerta crítico.

## O que o PDV deve acompanhar

| Quando | Chame |
|---|---|
| Ao abrir o caixa | `GET /v1/notas/pendentes` e `GET /v1/alertas` |
| O tempo todo | `GET /v1/notificacoes` (opcional) |

## GET /v1/notificacoes

Avisos na hora, por *Server-Sent Events*: uma conexão que fica aberta.

| Evento | Dados |
|---|---|
| `nota.autorizada`, `nota.rejeitada`, `nota.contingencia`, `nota.cancelada`… | A nota |
| `contingencia.aberta`, `contingencia.encerrada` | A contingência |
| `alerta.criado` | O alerta |
| `perdidas` | `{"quantidade": 3}`: a conexão ficou lenta e perdeu avisos |

O `EventSource` do navegador não envia o token. Use `fetch` e leia a resposta aos poucos:

```js
const resposta = await fetch("http://127.0.0.1:8750/v1/notificacoes", {
  headers: { Authorization: `Bearer ${token}` },
});
const leitor = resposta.body.pipeThrough(new TextDecoderStream()).getReader();
let resto = "";
for (;;) {
  const { value, done } = await leitor.read();
  if (done) break;
  const blocos = (resto + value).split("\n\n");
  resto = blocos.pop();
  for (const bloco of blocos) {
    const evento = /^event: ?(.*)$/m.exec(bloco)?.[1];
    const dados = /^data: ?(.*)$/m.exec(bloco)?.[1];
    if (evento) console.log(evento, JSON.parse(dados));
  }
}
```

Quem não está conectado na hora perde o aviso. Ao reconectar, consulte as pendentes e os alertas.

## Alertas

`GET /v1/alertas` lista os abertos. Filtros: `severidade` (`info`, `aviso`, `critico`), `tipo`, `resolvidos=true`. `POST /v1/alertas/{id}/resolver` fecha.

| Tipo | Significa |
|---|---|
| `prazo_contingencia` | O prazo para transmitir está acabando |
| `rejeicao_contingencia` | Uma nota off-line, já entregue ao cliente, foi recusada. Corrija com `/reemitir` |
| `nota_incerta` | A API não conseguiu descobrir se a SEFAZ recebeu a nota |
| `numero_duplicado` | Outra nota já usou este número |
| `cancelamento_recusado`, `substituicao_recusada`, `inutilizacao_recusada` | A SEFAZ recusou |
| `falha_xsd`, `protocolo_divergente`, `xml_danificado` | Erro interno: avise o suporte |
| `tarefa_falhou` | Uma tarefa esgotou as tentativas |
| `certificado_vencendo` | O certificado vence em até 30 dias |
| `lacuna_numeracao` | Há números sem nota |
| `ncm_invalido` | Um produto usa NCM que deixou de valer |

## Contingência manual

| Rota | O que faz |
|---|---|
| `POST /v1/contingencias` | Entra: `{"modelo": "nfce", "motivo": "SEFAZ instável desde as 10h"}`. Motivo de 15 a 256 caracteres. `emitente_id` e `tipo` (`offline`, `svc_an`, `svc_rs`) são opcionais. `409` se já há uma aberta |
| `POST /v1/contingencias/{id}/encerrar` | Sai. A manual só termina assim; a automática sai sozinha |
| `GET /v1/contingencias` | Histórico. `?abertas=true` |
| `GET /v1/sefaz/status` | Último status conhecido |
| `POST /v1/sefaz/status/consultar` | `{"modelo": "nfce"}`: pergunta agora. No máximo a cada 30 segundos (`429` antes disso) |
| `POST /v1/sincronizar` | Transmite as pendentes agora → `202` |

## Tarefas em segundo plano

`GET /v1/tarefas` (filtros `estado`, `tipo`, `nota_id`), `GET /v1/tarefas/{id}`, `POST /v1/tarefas/{id}/reexecutar` e `POST /v1/tarefas/{id}/cancelar`. Estados: `pendente`, `executando`, `concluida`, `falhou`, `cancelada`.
