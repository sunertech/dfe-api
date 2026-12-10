//! SEFAZ simulada: lembra o que autorizou (a consulta, os eventos e a duplicidade são
//! coerentes com isso) e falha quando o teste manda.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use dfe::comunicacao::rest::{compactar, descompactar};
use dfe::comunicacao::{ClienteHttp, ErroComunicacao, RequisicaoHttp, RespostaHttp};
use serde_json::{Value, json};

/// Como responder ao próximo pedido.
#[derive(Debug, Clone)]
pub enum Resposta {
    /// Processa normalmente.
    Normal,
    /// Rejeita com `cStat` e motivo.
    Rejeita(u16, &'static str),
    /// Não chega à SEFAZ.
    Conexao,
    /// Não responde, sem ter processado.
    Timeout,
    /// Processa, mas a resposta se perde.
    TimeoutProcessada,
    /// Erro HTTP.
    Http(u16),
    /// Corpo que não dá para entender.
    Lixo,
    /// Processa depois de esperar.
    Demora(Duration),
    /// Recebe o lote e só responde na consulta do recibo.
    Recibo,
}

/// Serviço pedido.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Servico {
    Autorizacao,
    Consulta,
    Status,
    Evento,
    Inutilizacao,
    Recibo,
    NfseEmissao,
    NfseDps,
    NfseConsulta,
    NfseEvento,
}

#[derive(Default)]
struct Memoria {
    /// Chave → `protNFe`.
    autorizadas: HashMap<String, String>,
    /// Série/número (da chave) → chave, para a duplicidade 539.
    numeros: HashMap<String, String>,
    canceladas: HashSet<String>,
    /// `Id` da DPS → chave e XML da NFS-e.
    nfse: HashMap<String, (String, String)>,
    /// Lote recebido, por processar.
    lote: String,
    /// Chave → `procEventoNFe` dos eventos registrados.
    eventos: HashMap<String, Vec<String>>,
    protocolo: u64,
}

pub struct Sefaz {
    pub requisicoes: Mutex<Vec<(Servico, RequisicaoHttp)>>,
    fila: Mutex<HashMap<Servico, VecDeque<Resposta>>>,
    sempre: Mutex<HashMap<Servico, Resposta>>,
    memoria: Mutex<Memoria>,
}

impl Sefaz {
    pub fn nova() -> Arc<Self> {
        Arc::new(Self {
            requisicoes: Mutex::default(),
            fila: Mutex::default(),
            sempre: Mutex::default(),
            memoria: Mutex::default(),
        })
    }

    /// Responde assim ao próximo pedido do serviço (os seguintes voltam ao normal).
    pub fn proxima(&self, servico: Servico, resposta: Resposta) {
        self.fila
            .lock()
            .unwrap()
            .entry(servico)
            .or_default()
            .push_back(resposta);
    }

    /// Responde assim a todos os pedidos do serviço.
    pub fn sempre(&self, servico: Servico, resposta: Resposta) {
        self.sempre.lock().unwrap().insert(servico, resposta);
    }

    /// Todos os serviços do mesmo jeito.
    pub fn tudo(&self, resposta: &Resposta) {
        for s in [
            Servico::Autorizacao,
            Servico::Consulta,
            Servico::Status,
            Servico::Evento,
            Servico::Inutilizacao,
        ] {
            self.sempre(s, resposta.clone());
        }
    }

    /// Quantos pedidos do serviço chegaram.
    pub fn quantos(&self, servico: Servico) -> usize {
        self.requisicoes
            .lock()
            .unwrap()
            .iter()
            .filter(|(s, _)| *s == servico)
            .count()
    }

    /// Corpo do último pedido do serviço.
    pub fn ultimo(&self, servico: Servico) -> String {
        self.requisicoes
            .lock()
            .unwrap()
            .iter()
            .rfind(|(s, _)| *s == servico)
            .unwrap()
            .1
            .corpo
            .clone()
    }

    /// A SEFAZ tem a nota autorizada?
    pub fn autorizou(&self, chave: &str) -> bool {
        self.memoria.lock().unwrap().autorizadas.contains_key(chave)
    }

    /// Processa agora o primeiro pedido de autorização (que tinha ficado sem resposta).
    pub fn processar_atrasada(&self) {
        let corpo = self
            .requisicoes
            .lock()
            .unwrap()
            .iter()
            .find(|(s, _)| *s == Servico::Autorizacao)
            .unwrap()
            .1
            .corpo
            .clone();
        self.processar(Servico::Autorizacao, &corpo);
    }

    /// Cancela a nota sem passar pela API.
    pub fn cancelar_por_fora(&self, chave: &str) {
        self.memoria
            .lock()
            .unwrap()
            .canceladas
            .insert(chave.to_string());
    }

    fn resposta(&self, servico: Servico) -> Resposta {
        if let Some(r) = self
            .fila
            .lock()
            .unwrap()
            .get_mut(&servico)
            .and_then(VecDeque::pop_front)
        {
            return r;
        }
        self.sempre
            .lock()
            .unwrap()
            .get(&servico)
            .cloned()
            .unwrap_or(Resposta::Normal)
    }

    /// Sefin Nacional (NFS-e).
    fn sefin(&self, servico: Servico, r: &RequisicaoHttp) -> Result<RespostaHttp, ErroComunicacao> {
        let json = |status, v: Value| {
            Ok(RespostaHttp {
                status,
                corpo: v.to_string(),
            })
        };
        match self.resposta(servico) {
            Resposta::Conexao => Err(ErroComunicacao::Conexao("conexão recusada".into())),
            Resposta::Timeout => Err(ErroComunicacao::Timeout),
            Resposta::TimeoutProcessada => {
                self.processar_nfse(servico, r);
                Err(ErroComunicacao::Timeout)
            }
            Resposta::Http(status) => json(status, json!({})),
            Resposta::Rejeita(codigo, descricao) => json(
                400,
                json!({ "erros": [{ "Codigo": format!("E{codigo:04}"),
                                    "Descricao": descricao }] }),
            ),
            _ => {
                let (status, corpo) = self.processar_nfse(servico, r);
                json(status, corpo)
            }
        }
    }

    fn processar_nfse(&self, servico: Servico, r: &RequisicaoHttp) -> (u16, Value) {
        let mut m = self.memoria.lock().unwrap();
        let corpo: Value = serde_json::from_str(&r.corpo).unwrap_or_default();
        let ultimo = r.url.rsplit('/').next().unwrap().to_string();
        match servico {
            Servico::NfseEmissao => {
                let dps = descompactar(corpo["dpsXmlGZipB64"].as_str().unwrap()).unwrap();
                let id = dps.split("Id=\"").nth(1).unwrap()[..45].to_string();
                if m.nfse.contains_key(&id) {
                    let erro = json!({ "Codigo": "E0014", "Descricao": "DPS já utilizada" });
                    return (400, json!({ "erros": [erro] }));
                }
                let n = m.nfse.len() + 1;
                let chave = format!("4118402220615725000011600000000000{n:02}26120000000019");
                let xml = nfse(&dps, &chave, n);
                m.nfse.insert(id, (chave.clone(), xml.clone()));
                let corpo = json!({ "chaveAcesso": chave,
                                    "nfseXmlGZipB64": compactar(&xml).unwrap() });
                (201, corpo)
            }
            Servico::NfseDps => match m.nfse.get(&ultimo) {
                Some((chave, _)) => (200, json!({ "chaveAcesso": chave })),
                None => (404, json!({})),
            },
            Servico::NfseConsulta => match m.nfse.values().find(|(c, _)| *c == ultimo) {
                Some((_, xml)) => (200, json!({ "nfseXmlGZipB64": compactar(xml).unwrap() })),
                None => (404, json!({})),
            },
            Servico::NfseEvento => {
                let pedido = corpo["pedidoRegistroEventoXmlGZipB64"].as_str().unwrap();
                let evento = evento_nfse(&descompactar(pedido).unwrap());
                (
                    201,
                    json!({ "eventoXmlGZipB64": compactar(&evento).unwrap() }),
                )
            }
            _ => unreachable!(),
        }
    }

    fn processar(&self, servico: Servico, corpo: &str) -> String {
        let mut m = self.memoria.lock().unwrap();
        match servico {
            Servico::Autorizacao => autorizar(&mut m, corpo),
            Servico::Consulta => consultar(&m, corpo),
            Servico::Status => status(107, "Servico em Operacao"),
            Servico::Evento => evento(&mut m, corpo, None),
            Servico::Inutilizacao => inutilizar(&mut m, None),
            Servico::NfseEmissao
            | Servico::NfseDps
            | Servico::NfseConsulta
            | Servico::NfseEvento => unreachable!("é da Sefin"),
            Servico::Recibo => {
                let lote = m.lote.clone();
                assert!(corpo.contains("<nRec>410000000000001</nRec>"));
                autorizar(&mut m, &lote)
                    .replace("retEnviNFe", "retConsReciNFe")
                    .replace("<cStat>104", "<nRec>410000000000001</nRec><cStat>104")
            }
        }
    }
}

#[async_trait]
impl ClienteHttp for Sefaz {
    async fn enviar(&self, r: RequisicaoHttp) -> Result<RespostaHttp, ErroComunicacao> {
        let servico = servico(&r);
        self.requisicoes.lock().unwrap().push((servico, r.clone()));
        let ok = |corpo| Ok(RespostaHttp { status: 200, corpo });
        if r.url.contains("nfse.gov.br") {
            return self.sefin(servico, &r);
        }
        match self.resposta(servico) {
            Resposta::Normal => ok(self.processar(servico, &r.corpo)),
            Resposta::Demora(tempo) => {
                tokio::time::sleep(tempo).await;
                ok(self.processar(servico, &r.corpo))
            }
            Resposta::Rejeita(cstat, motivo) => ok(match servico {
                Servico::Autorizacao => lote(&protocolo(&r.corpo, cstat, motivo, None)),
                Servico::Consulta => situacao(cstat, motivo, &tag(&r.corpo, "chNFe"), ""),
                Servico::Status => status(cstat, motivo),
                Servico::Evento => evento(
                    &mut self.memoria.lock().unwrap(),
                    &r.corpo,
                    Some((cstat, motivo)),
                ),
                Servico::Inutilizacao => {
                    inutilizar(&mut self.memoria.lock().unwrap(), Some((cstat, motivo)))
                }
                _ => unreachable!("use Resposta::Normal"),
            }),
            Resposta::Recibo => {
                self.memoria.lock().unwrap().lote = r.corpo.clone();
                ok(soap(&format!(
                    "<retEnviNFe {NS} versao=\"4.00\"><tpAmb>2</tpAmb>\
                     <verAplic>TESTE</verAplic><cStat>103</cStat>\
                     <xMotivo>Lote recebido</xMotivo><cUF>41</cUF>{QUANDO}<infRec>\
                     <nRec>410000000000001</nRec><tMed>1</tMed></infRec></retEnviNFe>"
                )))
            }
            Resposta::Conexao => Err(ErroComunicacao::Conexao("conexão recusada".into())),
            Resposta::Timeout => Err(ErroComunicacao::Timeout),
            Resposta::TimeoutProcessada => {
                self.processar(servico, &r.corpo);
                Err(ErroComunicacao::Timeout)
            }
            Resposta::Http(status) => Ok(RespostaHttp {
                status,
                corpo: "erro".into(),
            }),
            Resposta::Lixo => ok("<html>manutenção</html>".into()),
        }
    }
}

fn servico(r: &RequisicaoHttp) -> Servico {
    let corpo = &r.corpo;
    if r.url.contains("nfse.gov.br") {
        return match r.url.split("/SefinNacional").nth(1).unwrap() {
            "/nfse" => Servico::NfseEmissao,
            u if u.ends_with("/eventos") => Servico::NfseEvento,
            u if u.starts_with("/dps/") => Servico::NfseDps,
            _ => Servico::NfseConsulta,
        };
    }
    if corpo.contains("<enviNFe") {
        Servico::Autorizacao
    } else if corpo.contains("<consSitNFe") {
        Servico::Consulta
    } else if corpo.contains("<consStatServ") {
        Servico::Status
    } else if corpo.contains("<envEvento") {
        Servico::Evento
    } else if corpo.contains("<consReciNFe") {
        Servico::Recibo
    } else if corpo.contains("<inutNFe") {
        Servico::Inutilizacao
    } else {
        panic!("serviço desconhecido: {corpo}")
    }
}

/// Conteúdo da primeira ocorrência de uma tag simples.
pub fn tag(xml: &str, nome: &str) -> String {
    let Some(i) = xml.find(&format!("<{nome}>")) else {
        return String::new();
    };
    let resto = &xml[i + nome.len() + 2..];
    resto[..resto.find("</").unwrap()].to_string()
}

fn soap(retorno: &str) -> String {
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?><soap:Envelope \
         xmlns:soap=\"http://www.w3.org/2003/05/soap-envelope\"><soap:Body><nfeResultMsg \
         xmlns=\"http://www.portalfiscal.inf.br/nfe/wsdl/NFeAutorizacao4\">{retorno}\
         </nfeResultMsg></soap:Body></soap:Envelope>"
    )
}

const NS: &str = "xmlns=\"http://www.portalfiscal.inf.br/nfe\"";
const QUANDO: &str = "<dhRecbto>2026-12-09T10:00:01-03:00</dhRecbto>";

fn chave_da_nota(corpo: &str) -> String {
    corpo.split("Id=\"NFe").nth(1).unwrap()[..44].to_string()
}

/// `protNFe` da nota do pedido.
fn protocolo(corpo: &str, cstat: u16, motivo: &str, numero: Option<u64>) -> String {
    let nprot = numero.map_or(String::new(), |n| format!("<nProt>{n:015}</nProt>"));
    format!(
        "<protNFe versao=\"4.00\"><infProt><tpAmb>2</tpAmb><verAplic>TESTE</verAplic>\
         <chNFe>{}</chNFe>{QUANDO}{nprot}<digVal>{}</digVal><cStat>{cstat}</cStat>\
         <xMotivo>{motivo}</xMotivo></infProt></protNFe>",
        chave_da_nota(corpo),
        tag(corpo, "DigestValue")
    )
}

fn lote(prot: &str) -> String {
    soap(&format!(
        "<retEnviNFe {NS} versao=\"4.00\"><tpAmb>2</tpAmb><verAplic>TESTE</verAplic>\
         <cStat>104</cStat><xMotivo>Lote processado</xMotivo><cUF>41</cUF>{QUANDO}{prot}\
         </retEnviNFe>"
    ))
}

fn autorizar(m: &mut Memoria, corpo: &str) -> String {
    let chave = chave_da_nota(corpo);
    if m.autorizadas.contains_key(&chave) {
        return lote(&protocolo(corpo, 204, "Duplicidade de NF-e", None));
    }
    // cUF + CNPJ + modelo + série + número, sem a data, o tpEmis e o cNF.
    let numero = format!("{}{}", &chave[..2], &chave[6..34]);
    if let Some(outra) = m.numeros.get(&numero) {
        let motivo =
            format!("Duplicidade de NF-e com diferenca na Chave de Acesso [chNFe:{outra}]");
        return lote(&protocolo(corpo, 539, &motivo, None));
    }
    m.protocolo += 1;
    let prot = protocolo(
        corpo,
        100,
        "Autorizado o uso da NF-e",
        Some(141_260_000_000_000 + m.protocolo),
    );
    m.numeros.insert(numero, chave.clone());
    m.autorizadas.insert(chave, prot.clone());
    lote(&prot)
}

fn situacao(cstat: u16, motivo: &str, chave: &str, prot: &str) -> String {
    soap(&format!(
        "<retConsSitNFe {NS} versao=\"4.00\"><tpAmb>2</tpAmb><verAplic>TESTE</verAplic>\
         <cStat>{cstat}</cStat><xMotivo>{motivo}</xMotivo><cUF>41</cUF>{QUANDO}\
         <chNFe>{chave}</chNFe>{prot}</retConsSitNFe>"
    ))
}

fn consultar(m: &Memoria, corpo: &str) -> String {
    let chave = tag(corpo, "chNFe");
    let eventos = m
        .eventos
        .get(&chave)
        .map(|e| e.concat())
        .unwrap_or_default();
    match m.autorizadas.get(&chave) {
        None => situacao(217, "NF-e nao consta na base de dados da SEFAZ", &chave, ""),
        Some(p) if m.canceladas.contains(&chave) => {
            let trechos = format!("{p}{eventos}");
            situacao(101, "Cancelamento de NF-e homologado", &chave, &trechos)
        }
        Some(p) => {
            let trechos = format!("{p}{eventos}");
            situacao(100, "Autorizado o uso da NF-e", &chave, &trechos)
        }
    }
}

fn status(cstat: u16, motivo: &str) -> String {
    soap(&format!(
        "<retConsStatServ {NS} versao=\"4.00\"><tpAmb>2</tpAmb><verAplic>TESTE</verAplic>\
         <cStat>{cstat}</cStat><xMotivo>{motivo}</xMotivo><cUF>41</cUF>{QUANDO}<tMed>1</tMed>\
         </retConsStatServ>"
    ))
}

fn evento(m: &mut Memoria, corpo: &str, recusa: Option<(u16, &str)>) -> String {
    let campo = |nome: &str| tag(corpo, nome);
    let chave = campo("chNFe");
    let tipo = campo("tpEvento");
    let (cstat, motivo) = match recusa {
        Some(r) => r,
        None if !m.autorizadas.contains_key(&chave) => (494, "Chave de Acesso inexistente"),
        None if m.eventos.get(&chave).is_some_and(|e| {
            let sequencia = format!("<nSeqEvento>{}</nSeqEvento>", campo("nSeqEvento"));
            e.iter()
                .any(|x| x.contains(&format!("<tpEvento>{tipo}<")) && x.contains(&sequencia))
        }) =>
        {
            (573, "Duplicidade de evento")
        }
        None => (135, "Evento registrado e vinculado a NF-e"),
    };
    let nprot = if cstat == 135 {
        m.protocolo += 1;
        if matches!(tipo.as_str(), "110111" | "110112") {
            m.canceladas.insert(chave.clone());
        }
        format!("<nProt>{:015}</nProt>", 141_260_000_000_000 + m.protocolo)
    } else {
        String::new()
    };
    let ret = format!(
        "<retEvento versao=\"1.00\"><infEvento>\
         <tpAmb>2</tpAmb><verAplic>TESTE</verAplic><cOrgao>{}</cOrgao><cStat>{cstat}</cStat>\
         <xMotivo>{motivo}</xMotivo><chNFe>{chave}</chNFe><tpEvento>{tipo}</tpEvento>\
         <xEvento>Evento</xEvento><nSeqEvento>{}</nSeqEvento>\
         <dhRegEvento>2026-12-09T10:00:02-03:00</dhRegEvento>{nprot}</infEvento></retEvento>",
        campo("cOrgao"),
        campo("nSeqEvento"),
    );
    if cstat == 135 {
        let inicio = corpo.find("<evento ").unwrap();
        let fim = corpo.find("</evento>").unwrap() + "</evento>".len();
        let proc = format!(
            "<procEventoNFe {NS} versao=\"1.00\">{}{ret}</procEventoNFe>",
            &corpo[inicio..fim]
        );
        m.eventos.entry(chave).or_default().push(proc);
    }
    soap(&format!(
        "<retEnvEvento {NS} versao=\"1.00\"><idLote>{}</idLote><tpAmb>2</tpAmb>\
         <verAplic>TESTE</verAplic><cOrgao>{}</cOrgao><cStat>128</cStat>\
         <xMotivo>Lote de Evento Processado</xMotivo>{ret}</retEnvEvento>",
        campo("idLote"),
        campo("cOrgao"),
    ))
}

fn inutilizar(m: &mut Memoria, recusa: Option<(u16, &str)>) -> String {
    let (cstat, motivo) = recusa.unwrap_or((102, "Inutilizacao de numero homologado"));
    let nprot = if cstat == 102 {
        m.protocolo += 1;
        format!("<nProt>{:015}</nProt>", 141_260_000_000_000 + m.protocolo)
    } else {
        String::new()
    };
    soap(&format!(
        "<retInutNFe {NS} versao=\"4.00\"><infInut><tpAmb>2</tpAmb><verAplic>TESTE</verAplic>\
         <cStat>{cstat}</cStat><xMotivo>{motivo}</xMotivo><cUF>41</cUF>{QUANDO}{nprot}</infInut>\
         </retInutNFe>"
    ))
}

/// NFS-e como a Sefin devolve (sem a assinatura dela).
fn nfse(dps: &str, chave: &str, numero: usize) -> String {
    let valor = tag(dps, "vServ");
    format!(
        "<NFSe xmlns=\"http://www.sped.fazenda.gov.br/nfse\" versao=\"1.01\">\
         <infNFSe Id=\"NFS{chave}\"><xLocEmi>Paranavaí</xLocEmi>\
         <xLocPrestacao>Paranavaí</xLocPrestacao><nNFSe>{numero}</nNFSe>\
         <cLocIncid>4118402</cLocIncid><xLocIncid>Paranavaí</xLocIncid>\
         <xTribNac>Serviço</xTribNac><verAplic>SefinNac_1.0</verAplic><ambGer>2</ambGer>\
         <tpEmis>1</tpEmis><procEmi>1</procEmi><cStat>100</cStat>\
         <dhProc>2026-12-09T10:00:05-03:00</dhProc><nDFSe>{}</nDFSe>\
         <emit><CNPJ>06157250000116</CNPJ><xNome>TESTE</xNome></emit>\
         <valores><vLiq>{valor}</vLiq></valores>{dps}</infNFSe></NFSe>",
        500 + numero
    )
}

/// Evento de NFS-e como a Sefin devolve.
fn evento_nfse(pedido: &str) -> String {
    let id = &pedido.split("Id=\"PRE").nth(1).unwrap()[..56];
    format!(
        "<evento xmlns=\"http://www.sped.fazenda.gov.br/nfse\" versao=\"1.01\">\
         <infEvento Id=\"EVT{id}001\"><verAplic>SefinNac_1.0</verAplic><ambGer>2</ambGer>\
         <nSeqEvento>1</nSeqEvento><dhProc>2026-12-09T11:00:05-03:00</dhProc>\
         <nDFSe>900</nDFSe>{pedido}</infEvento></evento>"
    )
}

/// XML da última DPS enviada.
pub fn ultima_dps(sefaz: &Sefaz) -> String {
    let corpo: Value = serde_json::from_str(&sefaz.ultimo(Servico::NfseEmissao)).unwrap();
    descompactar(corpo["dpsXmlGZipB64"].as_str().unwrap()).unwrap()
}
