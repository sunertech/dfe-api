//! Leitura e validação dos formatos de cada tabela (descritos em `dados/ORIGEM.md`).

use std::collections::{BTreeSet, HashMap, HashSet};

use serde::Deserialize;

use super::{
    Arquivo, ErroImportacao, Escopo, Lote, MAX_PROBLEMAS, Opcoes, Problema, Tabela, Valor,
};
use crate::db::escala::Escala4;
use crate::texto::{data_brasileira, data_iso, decodificar, normalizar_busca};

/// Serviços aceitos em `webservices.servico` (enum `Servico` da Lib, como o serde serializa).
pub const SERVICOS: [&str; 17] = [
    "autorizacao",
    "retorno_autorizacao",
    "consulta_protocolo",
    "status_servico",
    "recepcao_evento",
    "inutilizacao",
    "recepcao_epec",
    "status_servico_epec",
    "consulta_cadastro",
    "distribuicao_dfe",
    "url_qr_code",
    "url_consulta_chave",
    "nfse_emissao",
    "nfse_consulta",
    "nfse_eventos",
    "nfse_danfse",
    "nfse_parametros_municipais",
];

/// Valores de `cclass_trib.tipo_aliquota` (coluna "Tipo de Alíquota" da tabela oficial).
pub const TIPOS_ALIQUOTA: [&str; 5] = [
    "padrao",
    "fixa",
    "sem_aliquota",
    "uniforme_setorial",
    "uniforme_nacional",
];

/// Chaves de `cclass_trib.indicadores`: os campos do `GruposExigidos` da Lib.
pub const GRUPOS_EXIGIDOS: [&str; 4] = [
    "tributacao_regular",
    "credito_presumido",
    "estorno_credito",
    "monofasia",
];

/// Valores de `cclass_trib.documentos`.
pub const DOCUMENTOS: [&str; 3] = ["nfe", "nfce", "nfse"];

pub(super) fn ler(
    tabela: Tabela,
    arquivos: &[Arquivo],
    opcoes: &Opcoes,
) -> Result<Lote, ErroImportacao> {
    let mut leitor = Leitor::default();
    let mut lote = Lote {
        linhas: Vec::new(),
        escopo: Escopo::Tudo,
        versao: None,
        fonte: None,
    };
    match tabela {
        Tabela::Ncms => ncms(&mut leitor, arquivos, &mut lote),
        Tabela::Ibpt => ibpt(&mut leitor, arquivos, opcoes, &mut lote),
        _ => {
            for arquivo in arquivos {
                if let Some(csv) = leitor.csv(arquivo, b',', obrigatorias(tabela)) {
                    for linha in csv.linhas() {
                        if let Some(valores) = leitor.linha(tabela, &linha) {
                            lote.linhas.push(valores);
                        }
                    }
                }
            }
        }
    }
    if tabela != Tabela::Ibpt && tabela != Tabela::Ncms {
        leitor.unicos(tabela, &lote.linhas);
    }
    if leitor.problemas.is_empty() {
        Ok(lote)
    } else {
        Err(ErroImportacao::Conteudo(leitor.problemas))
    }
}

fn obrigatorias(tabela: Tabela) -> &'static [&'static str] {
    match tabela {
        Tabela::Ufs => &[
            "codigo",
            "sigla",
            "nome",
            "fuso_horario",
            "autorizador_nfe",
            "autorizador_nfce",
            "svc",
        ],
        Tabela::Municipios => &["codigo", "uf_codigo", "nome"],
        Tabela::Paises => &["codigo", "nome", "sigla_iso"],
        Tabela::Cfops => &["codigo", "descricao"],
        Tabela::Webservices => &[
            "orgao",
            "modelo",
            "ambiente",
            "servico",
            "versao",
            "url",
            "operacao_soap",
        ],
        Tabela::CclassTrib => &[
            "cst",
            "codigo",
            "descricao",
            "descricao_completa",
            "tipo_aliquota",
            "reducao_ibs",
            "reducao_cbs",
            "indicadores",
            "documentos",
            "vigencia_inicio",
            "vigencia_fim",
        ],
        Tabela::AliquotasIbscbs => &[
            "tributo",
            "ente_codigo",
            "aliquota",
            "vigencia_inicio",
            "vigencia_fim",
        ],
        Tabela::ServicosNacionais => &["codigo", "descricao", "item_lc116", "nbs"],
        Tabela::Ncms | Tabela::Ibpt => &[],
    }
}

/// Acumula os problemas (até [`MAX_PROBLEMAS`]).
#[derive(Default)]
struct Leitor {
    problemas: Vec<Problema>,
}

impl Leitor {
    fn problema(&mut self, local: impl Into<String>, mensagem: impl Into<String>) {
        if self.problemas.len() < MAX_PROBLEMAS {
            self.problemas.push(Problema::new(local, mensagem));
        }
    }

    fn csv(&mut self, arquivo: &Arquivo, delimitador: u8, obrigatorias: &[&str]) -> Option<Csv> {
        let texto = decodificar(&arquivo.conteudo);
        let mut leitor = csv::ReaderBuilder::new()
            .delimiter(delimitador)
            .trim(csv::Trim::All)
            .from_reader(texto.as_bytes());
        let cabecalho: HashMap<String, usize> = match leitor.headers() {
            Ok(h) => h
                .iter()
                .enumerate()
                .map(|(i, c)| (c.to_ascii_lowercase(), i))
                .collect(),
            Err(e) => {
                self.problema(&arquivo.nome, format!("cabeçalho ilegível: {e}"));
                return None;
            }
        };
        let faltando: Vec<&str> = obrigatorias
            .iter()
            .copied()
            .filter(|c| !cabecalho.contains_key(*c))
            .collect();
        if !faltando.is_empty() {
            self.problema(
                &arquivo.nome,
                format!("colunas ausentes no cabeçalho: {}", faltando.join(", ")),
            );
            return None;
        }
        let mut registros = Vec::new();
        for r in leitor.records() {
            match r {
                Ok(registro) => {
                    let linha = registro.position().map_or(0, |p| p.line());
                    registros.push((linha, registro));
                }
                Err(e) => {
                    let linha = e.position().map_or(0, |p| p.line());
                    self.problema(format!("{}:{linha}", arquivo.nome), e.to_string());
                }
            }
        }
        if registros.is_empty() && self.problemas.is_empty() {
            self.problema(&arquivo.nome, "nenhuma linha de dados");
        }
        Some(Csv {
            nome: arquivo.nome.clone(),
            cabecalho,
            registros,
        })
    }

    /// Valida uma linha de CSV das tabelas simples.
    fn linha(&mut self, tabela: Tabela, l: &Linha<'_>) -> Option<Vec<Valor>> {
        let n = self.problemas.len();
        let valores = match tabela {
            Tabela::Ufs => {
                let codigo = self.inteiro(l, "codigo", 11..=53);
                let sigla = self.texto(l, "sigla");
                if sigla.len() != 2 || !sigla.bytes().all(|b| b.is_ascii_uppercase()) {
                    self.problema(l.local(), format!("sigla: '{sigla}' não é uma UF"));
                }
                let svc = self.texto(l, "svc");
                if svc != "SVC-AN" && svc != "SVC-RS" {
                    self.problema(l.local(), format!("svc: '{svc}' não é SVC-AN nem SVC-RS"));
                }
                vec![
                    codigo,
                    Valor::Texto(sigla),
                    self.obrigatorio(l, "nome"),
                    self.obrigatorio(l, "fuso_horario"),
                    self.obrigatorio(l, "autorizador_nfe"),
                    self.obrigatorio(l, "autorizador_nfce"),
                    Valor::Texto(svc),
                ]
            }
            Tabela::Municipios => {
                let codigo = self.inteiro(l, "codigo", 1_000_000..=9_999_999);
                let uf = self.inteiro(l, "uf_codigo", 11..=53);
                if let (Valor::Inteiro(c), Valor::Inteiro(u)) = (&codigo, &uf)
                    && c / 100_000 != *u
                {
                    self.problema(
                        l.local(),
                        format!("codigo: {c} não começa com o código da UF ({u})"),
                    );
                }
                let nome = self.obrigatorio(l, "nome");
                let busca = match &nome {
                    Valor::Texto(t) => Valor::Texto(normalizar_busca(t)),
                    _ => Valor::Nulo,
                };
                vec![codigo, uf, nome, busca]
            }
            Tabela::Paises => {
                let sigla = self.texto(l, "sigla_iso");
                if !sigla.is_empty()
                    && (sigla.len() != 2 || !sigla.bytes().all(|b| b.is_ascii_uppercase()))
                {
                    self.problema(l.local(), format!("sigla_iso: '{sigla}' inválida"));
                }
                vec![
                    self.inteiro(l, "codigo", 1..=9999),
                    self.obrigatorio(l, "nome"),
                    opcional(sigla),
                ]
            }
            Tabela::Cfops => {
                let codigo = self.inteiro(l, "codigo", 1000..=7999);
                if let Valor::Inteiro(c) = codigo
                    && ![1, 2, 3, 5, 6, 7].contains(&(c / 1000))
                {
                    self.problema(l.local(), format!("codigo: {c} não é CFOP"));
                }
                vec![codigo, self.obrigatorio(l, "descricao")]
            }
            Tabela::Webservices => {
                let orgao = self.texto(l, "orgao");
                let valido = (orgao.len() == 2 && orgao.bytes().all(|b| b.is_ascii_uppercase()))
                    || ["SVRS", "SVAN", "SVC-AN", "SVC-RS", "SEFIN", "ADN"].contains(&&*orgao);
                if !valido {
                    self.problema(l.local(), format!("orgao: '{orgao}' desconhecido"));
                }
                vec![
                    Valor::Texto(orgao),
                    self.lista(l, "modelo", &["nfe", "nfce", "nfse"]),
                    self.lista(l, "ambiente", &["producao", "homologacao"]),
                    self.lista(l, "servico", &SERVICOS),
                    Valor::Texto(self.texto(l, "versao")),
                    self.obrigatorio(l, "url"),
                    opcional(self.texto(l, "operacao_soap")),
                ]
            }
            Tabela::CclassTrib => {
                let cst = self.digitos(l, "cst", 3);
                let codigo = self.digitos(l, "codigo", 6);
                let descricao = self.obrigatorio(l, "descricao");
                // Sem o texto legal, a descrição completa repete a curta.
                let completa = match l.campo("descricao_completa") {
                    "" => descricao.clone(),
                    v => Valor::Texto(v.to_string()),
                };
                vec![
                    cst,
                    codigo,
                    descricao,
                    completa,
                    self.lista(l, "tipo_aliquota", &TIPOS_ALIQUOTA),
                    self.percentual_ou_zero(l, "reducao_ibs"),
                    self.percentual_ou_zero(l, "reducao_cbs"),
                    self.indicadores(l),
                    self.documentos(l),
                    self.data(l, "vigencia_inicio", true),
                    self.data(l, "vigencia_fim", false),
                ]
            }
            Tabela::AliquotasIbscbs => {
                let ente = self.texto(l, "ente_codigo");
                let ente = if ente.is_empty() {
                    Valor::Nulo
                } else {
                    match ente.parse::<i64>() {
                        Ok(v) if (11..=53).contains(&v) || (1_000_000..=9_999_999).contains(&v) => {
                            Valor::Inteiro(v)
                        }
                        _ => {
                            self.problema(
                                l.local(),
                                format!(
                                    "ente_codigo: '{ente}' não é UF (2 dígitos) nem município (7)"
                                ),
                            );
                            Valor::Nulo
                        }
                    }
                };
                vec![
                    self.lista(l, "tributo", &["cbs", "ibs_uf", "ibs_mun"]),
                    ente,
                    self.percentual(l, "aliquota"),
                    self.data(l, "vigencia_inicio", true),
                    self.data(l, "vigencia_fim", false),
                ]
            }
            Tabela::ServicosNacionais => {
                let codigo = self.digitos(l, "codigo", 6);
                let item = self.texto(l, "item_lc116");
                let b = item.as_bytes();
                if !item.is_empty()
                    && !(b.len() == 5
                        && b[2] == b'.'
                        && b[..2].iter().chain(&b[3..]).all(u8::is_ascii_digit))
                {
                    self.problema(
                        l.local(),
                        format!("item_lc116: '{item}' não é um subitem NN.NN"),
                    );
                }
                let nbs = self.texto(l, "nbs");
                if !nbs.is_empty() && !(nbs.len() == 9 && nbs.bytes().all(|c| c.is_ascii_digit())) {
                    self.problema(l.local(), format!("nbs: '{nbs}' precisa de 9 dígitos"));
                }
                vec![
                    codigo,
                    self.obrigatorio(l, "descricao"),
                    opcional(item),
                    opcional(nbs),
                ]
            }
            Tabela::Ncms | Tabela::Ibpt => unreachable!("formato próprio"),
        };
        (self.problemas.len() == n).then_some(valores)
    }

    /// Chaves únicas repetidas no lote (mensagem melhor que a do `UNIQUE` do banco).
    fn unicos(&mut self, tabela: Tabela, linhas: &[Vec<Valor>]) {
        let indices: &[usize] = match tabela {
            Tabela::Ufs | Tabela::Municipios | Tabela::Paises | Tabela::Cfops => &[0],
            Tabela::Webservices => &[0, 1, 2, 3],
            Tabela::CclassTrib => &[1, 9],
            Tabela::AliquotasIbscbs => &[0, 1, 3],
            Tabela::ServicosNacionais => &[0],
            Tabela::Ncms | Tabela::Ibpt => return,
        };
        let mut vistos = HashSet::new();
        for linha in linhas {
            let chave: Vec<String> = indices.iter().map(|i| format!("{:?}", linha[*i])).collect();
            if !vistos.insert(chave.clone()) {
                self.problema(
                    tabela.nome(),
                    format!("chave repetida: {}", chave.join(" / ")),
                );
            }
        }
        if tabela == Tabela::Municipios {
            let mut nomes = HashSet::new();
            for linha in linhas {
                let chave = (format!("{:?}", linha[1]), format!("{:?}", linha[3]));
                if !nomes.insert(chave.clone()) {
                    self.problema(
                        tabela.nome(),
                        format!("nome repetido na mesma UF: {}", chave.1),
                    );
                }
            }
        }
    }

    fn texto(&mut self, l: &Linha<'_>, coluna: &str) -> String {
        l.campo(coluna).to_string()
    }

    fn obrigatorio(&mut self, l: &Linha<'_>, coluna: &str) -> Valor {
        let v = l.campo(coluna);
        if v.is_empty() {
            self.problema(l.local(), format!("{coluna}: obrigatório"));
            Valor::Nulo
        } else {
            Valor::Texto(v.to_string())
        }
    }

    fn inteiro(
        &mut self,
        l: &Linha<'_>,
        coluna: &str,
        faixa: std::ops::RangeInclusive<i64>,
    ) -> Valor {
        let v = l.campo(coluna);
        match v.parse::<i64>() {
            Ok(n) if faixa.contains(&n) => Valor::Inteiro(n),
            _ => {
                self.problema(
                    l.local(),
                    format!(
                        "{coluna}: '{v}' fora de {}..={}",
                        faixa.start(),
                        faixa.end()
                    ),
                );
                Valor::Nulo
            }
        }
    }

    fn digitos(&mut self, l: &Linha<'_>, coluna: &str, tamanho: usize) -> Valor {
        let v = l.campo(coluna);
        if v.len() == tamanho && v.bytes().all(|b| b.is_ascii_digit()) {
            Valor::Texto(v.to_string())
        } else {
            self.problema(
                l.local(),
                format!("{coluna}: '{v}' precisa de {tamanho} dígitos"),
            );
            Valor::Nulo
        }
    }

    fn lista(&mut self, l: &Linha<'_>, coluna: &str, aceitos: &[&str]) -> Valor {
        let v = l.campo(coluna);
        if aceitos.contains(&v) {
            Valor::Texto(v.to_string())
        } else {
            self.problema(
                l.local(),
                format!("{coluna}: '{v}' não é um de {}", aceitos.join(", ")),
            );
            Valor::Nulo
        }
    }

    fn percentual(&mut self, l: &Linha<'_>, coluna: &str) -> Valor {
        let v = l.campo(coluna);
        match v.parse::<Escala4>() {
            Ok(e) if e.bruto() >= 0 && e.bruto() <= 1_000_000 => Valor::Inteiro(e.bruto()),
            _ => {
                self.problema(
                    l.local(),
                    format!("{coluna}: '{v}' não é um percentual de 0 a 100"),
                );
                Valor::Nulo
            }
        }
    }

    fn percentual_ou_zero(&mut self, l: &Linha<'_>, coluna: &str) -> Valor {
        if l.campo(coluna).is_empty() {
            Valor::Inteiro(0)
        } else {
            self.percentual(l, coluna)
        }
    }

    /// Objeto JSON com os grupos exigidos (chaves de [`GRUPOS_EXIGIDOS`], valores booleanos);
    /// vazio = nenhum grupo exigido.
    fn indicadores(&mut self, l: &Linha<'_>) -> Valor {
        let v = match l.campo("indicadores") {
            "" => "{}",
            v => v,
        };
        let erro = match serde_json::from_str::<serde_json::Value>(v) {
            Err(e) => Some(format!("JSON inválido ({e})")),
            Ok(serde_json::Value::Object(mapa)) => mapa
                .iter()
                .find(|(chave, valor)| {
                    !GRUPOS_EXIGIDOS.contains(&chave.as_str()) || !valor.is_boolean()
                })
                .map(|(chave, _)| {
                    format!(
                        "'{chave}' precisa ser um de {} com valor true/false",
                        GRUPOS_EXIGIDOS.join(", ")
                    )
                }),
            Ok(_) => Some("precisa ser um objeto JSON".into()),
        };
        self.json_validado(l, "indicadores", v, erro)
    }

    /// Lista JSON dos documentos em que o cClassTrib vale (de [`DOCUMENTOS`], sem repetir);
    /// vazio = nenhum.
    fn documentos(&mut self, l: &Linha<'_>) -> Valor {
        let v = match l.campo("documentos") {
            "" => "[]",
            v => v,
        };
        let erro = match serde_json::from_str::<serde_json::Value>(v) {
            Err(e) => Some(format!("JSON inválido ({e})")),
            Ok(serde_json::Value::Array(itens)) => {
                let mut vistos = HashSet::new();
                itens
                    .iter()
                    .find(|i| {
                        !i.as_str()
                            .is_some_and(|d| DOCUMENTOS.contains(&d) && vistos.insert(d))
                    })
                    .map(|i| format!("{i} repetido ou fora de {}", DOCUMENTOS.join(", ")))
            }
            Ok(_) => Some("precisa ser uma lista JSON".into()),
        };
        self.json_validado(l, "documentos", v, erro)
    }

    fn json_validado(
        &mut self,
        l: &Linha<'_>,
        coluna: &str,
        v: &str,
        erro: Option<String>,
    ) -> Valor {
        match erro {
            None => Valor::Texto(v.to_string()),
            Some(e) => {
                self.problema(l.local(), format!("{coluna}: {e}"));
                Valor::Nulo
            }
        }
    }

    fn data(&mut self, l: &Linha<'_>, coluna: &str, obrigatoria: bool) -> Valor {
        let v = l.campo(coluna);
        if v.is_empty() && !obrigatoria {
            return Valor::Nulo;
        }
        match data_iso(v) {
            Some(d) => Valor::Texto(d),
            None => {
                self.problema(
                    l.local(),
                    format!("{coluna}: '{v}' não é uma data AAAA-MM-DD"),
                );
                Valor::Nulo
            }
        }
    }
}

fn opcional(v: String) -> Valor {
    if v.is_empty() {
        Valor::Nulo
    } else {
        Valor::Texto(v)
    }
}

struct Csv {
    nome: String,
    cabecalho: HashMap<String, usize>,
    registros: Vec<(u64, csv::StringRecord)>,
}

impl Csv {
    fn linhas(&self) -> impl Iterator<Item = Linha<'_>> {
        self.registros.iter().map(|(numero, registro)| Linha {
            csv: self,
            numero: *numero,
            registro,
        })
    }
}

struct Linha<'a> {
    csv: &'a Csv,
    numero: u64,
    registro: &'a csv::StringRecord,
}

impl Linha<'_> {
    fn campo(&self, coluna: &str) -> &str {
        self.csv
            .cabecalho
            .get(coluna)
            .and_then(|i| self.registro.get(*i))
            .unwrap_or("")
    }

    fn local(&self) -> String {
        format!("{}:{}", self.csv.nome, self.numero)
    }
}

// ---------------------------------------------------------------------------------------------
// IBPT: CSV oficial (`;`, Windows-1252), um arquivo por UF (`TabelaIBPTaxSP26.2.D.csv`).
// ---------------------------------------------------------------------------------------------

const COLUNAS_IBPT: [&str; 12] = [
    "codigo",
    "ex",
    "tipo",
    "descricao",
    "nacionalfederal",
    "importadosfederal",
    "estadual",
    "municipal",
    "vigenciainicio",
    "vigenciafim",
    "versao",
    "fonte",
];

fn uf_do_nome(nome: &str) -> Option<String> {
    let base = nome.rsplit(['/', '\\']).next().unwrap_or(nome);
    let resto = base.strip_prefix("TabelaIBPTax")?;
    let uf: String = resto.chars().take(2).collect();
    (uf.len() == 2 && uf.bytes().all(|b| b.is_ascii_uppercase())).then_some(uf)
}

fn ibpt(leitor: &mut Leitor, arquivos: &[Arquivo], opcoes: &Opcoes, lote: &mut Lote) {
    let mut ufs = BTreeSet::new();
    let mut versoes = BTreeSet::new();
    let mut fontes = BTreeSet::new();
    for arquivo in arquivos {
        let uf = uf_do_nome(&arquivo.nome).or_else(|| {
            opcoes
                .uf
                .as_ref()
                .map(|u| u.trim().to_ascii_uppercase())
                .filter(|_| arquivos.len() == 1)
        });
        let Some(uf) = uf.filter(|u| u.len() == 2 && u.bytes().all(|b| b.is_ascii_uppercase()))
        else {
            leitor.problema(
                &arquivo.nome,
                "UF não identificada: use o nome oficial (TabelaIBPTaxSP….csv) ou informe a UF",
            );
            continue;
        };
        if !ufs.insert(uf.clone()) {
            leitor.problema(&arquivo.nome, format!("UF {uf} repetida no lote"));
            continue;
        }
        let Some(csv) = leitor.csv(arquivo, b';', &COLUNAS_IBPT) else {
            continue;
        };
        let mut chaves = HashSet::new();
        for l in csv.linhas() {
            let n = leitor.problemas.len();
            let codigo = l.campo("codigo").to_string();
            let ex = l.campo("ex").to_string();
            let tipo = leitor.inteiro(&l, "tipo", 0..=2);
            if codigo.is_empty() {
                leitor.problema(l.local(), "codigo: obrigatório");
            }
            let valores = vec![
                Valor::Texto(uf.clone()),
                Valor::Texto(codigo.clone()),
                Valor::Texto(ex.clone()),
                tipo.clone(),
                Valor::Texto(l.campo("descricao").to_string()),
                leitor.percentual(&l, "nacionalfederal"),
                leitor.percentual(&l, "importadosfederal"),
                leitor.percentual(&l, "estadual"),
                leitor.percentual(&l, "municipal"),
                data_br(leitor, &l, "vigenciainicio"),
                data_br(leitor, &l, "vigenciafim"),
                leitor.obrigatorio(&l, "versao"),
                leitor.obrigatorio(&l, "fonte"),
            ];
            if !chaves.insert((codigo.clone(), ex.clone(), format!("{tipo:?}"))) {
                leitor.problema(
                    l.local(),
                    format!("chave repetida: {codigo} ex '{ex}' tipo {tipo:?}"),
                );
            }
            if leitor.problemas.len() == n {
                versoes.insert(l.campo("versao").to_string());
                fontes.insert(l.campo("fonte").to_string());
                lote.linhas.push(valores);
            }
        }
    }
    if versoes.len() > 1 {
        leitor.problema(
            "ibpt",
            format!(
                "versões diferentes no mesmo lote: {}",
                versoes.iter().cloned().collect::<Vec<_>>().join(", ")
            ),
        );
    }
    lote.escopo = Escopo::Ufs(ufs.into_iter().collect());
    lote.versao = versoes.into_iter().next();
    lote.fonte = (!fontes.is_empty()).then(|| fontes.into_iter().collect::<Vec<_>>().join(", "));
}

fn data_br(leitor: &mut Leitor, l: &Linha<'_>, coluna: &str) -> Valor {
    let v = l.campo(coluna);
    match data_brasileira(v) {
        Some(d) => Valor::Texto(d),
        None => {
            leitor.problema(
                l.local(),
                format!("{coluna}: '{v}' não é uma data dd/mm/aaaa"),
            );
            Valor::Nulo
        }
    }
}

// ---------------------------------------------------------------------------------------------
// NCM: JSON oficial do Siscomex (`Tabela_NCM_Vigente_AAAAMMDD.json`).
// ---------------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct ArquivoNcm {
    #[serde(rename = "Data_Ultima_Atualizacao_NCM", default)]
    atualizacao: String,
    #[serde(rename = "Ato", default)]
    ato: String,
    #[serde(rename = "Nomenclaturas")]
    itens: Vec<ItemNcm>,
}

#[derive(Deserialize)]
struct ItemNcm {
    #[serde(rename = "Codigo")]
    codigo: String,
    #[serde(rename = "Descricao")]
    descricao: String,
    #[serde(rename = "Data_Inicio")]
    inicio: String,
    #[serde(rename = "Data_Fim")]
    fim: String,
    #[serde(rename = "Tipo_Ato_Ini", default)]
    tipo_ato: String,
    #[serde(rename = "Numero_Ato_Ini", default)]
    numero_ato: String,
    #[serde(rename = "Ano_Ato_Ini", default)]
    ano_ato: String,
}

/// Tira os traços do começo e os dois-pontos do fim (`-- Cavalos:` → `Cavalos`).
pub fn limpar_descricao_ncm(texto: &str) -> String {
    texto
        .trim()
        .trim_start_matches(['-', '–', ' '])
        .trim_end_matches([':', ' '])
        .trim()
        .to_string()
}

fn ncms(leitor: &mut Leitor, arquivos: &[Arquivo], lote: &mut Lote) {
    if arquivos.len() != 1 {
        leitor.problema("ncms", "envie um único arquivo JSON do Siscomex");
        return;
    }
    let arquivo = &arquivos[0];
    let texto = decodificar(&arquivo.conteudo);
    let dados: ArquivoNcm = match serde_json::from_str(&texto) {
        Ok(d) => d,
        Err(e) => {
            leitor.problema(&arquivo.nome, format!("JSON do Siscomex inválido: {e}"));
            return;
        }
    };

    // Descrição de cada nível (capítulo, posição, subposição…), pela vigência mais recente.
    let mut niveis: HashMap<String, (String, String)> = HashMap::new();
    for item in &dados.itens {
        let digitos: String = item.codigo.chars().filter(|c| *c != '.').collect();
        let inicio = data_brasileira(&item.inicio).unwrap_or_default();
        let atual = niveis.get(&digitos).map(|(i, _)| i.clone());
        if atual.is_none_or(|i| inicio >= i) {
            niveis.insert(digitos, (inicio, limpar_descricao_ncm(&item.descricao)));
        }
    }

    let mut chaves = HashSet::new();
    for (i, item) in dados.itens.iter().enumerate() {
        let local = format!("{}:Nomenclaturas[{i}]", arquivo.nome);
        let digitos: String = item.codigo.chars().filter(|c| *c != '.').collect();
        if !digitos.bytes().all(|b| b.is_ascii_digit()) {
            leitor.problema(&local, format!("Codigo '{}' inválido", item.codigo));
            continue;
        }
        if digitos.len() != 8 {
            continue; // agrupador (capítulo, posição, subposição)
        }
        let Some(inicio) = data_brasileira(&item.inicio) else {
            leitor.problema(&local, format!("Data_Inicio '{}' inválida", item.inicio));
            continue;
        };
        let fim = match item.fim.trim() {
            "" | "31/12/9999" => None,
            f => match data_brasileira(f) {
                Some(d) => Some(d),
                None => {
                    leitor.problema(&local, format!("Data_Fim '{f}' inválida"));
                    continue;
                }
            },
        };
        if !chaves.insert((digitos.clone(), inicio.clone())) {
            leitor.problema(
                &local,
                format!("NCM {digitos} repetido com início {inicio}"),
            );
            continue;
        }
        let descricao = limpar_descricao_ncm(&item.descricao);
        let mut caminho: Vec<String> = (2..8)
            .filter_map(|n| niveis.get(&digitos[..n]).map(|(_, d)| d.clone()))
            .filter(|d| !d.is_empty())
            .collect();
        caminho.push(descricao.clone());
        let completa = caminho.join(" > ");
        let ato = [item.tipo_ato.trim(), item.numero_ato.trim()]
            .iter()
            .filter(|p| !p.is_empty())
            .copied()
            .collect::<Vec<_>>()
            .join(" ");
        let ato = match (ato.is_empty(), item.ano_ato.trim()) {
            (true, _) => None,
            (false, "") => Some(ato),
            (false, ano) => Some(format!("{ato}/{ano}")),
        };
        lote.linhas.push(vec![
            Valor::Texto(digitos),
            Valor::Texto(descricao),
            Valor::Texto(completa.clone()),
            Valor::Texto(normalizar_busca(&completa)),
            Valor::Texto(inicio),
            fim.map_or(Valor::Nulo, Valor::Texto),
            ato.map_or(Valor::Nulo, Valor::Texto),
        ]);
    }
    if lote.linhas.is_empty() && leitor.problemas.is_empty() {
        leitor.problema(&arquivo.nome, "nenhum NCM de 8 dígitos");
    }
    lote.versao = (!dados.ato.trim().is_empty()).then(|| dados.ato.trim().to_string());
    lote.fonte = Some(match dados.atualizacao.trim() {
        "" => "Siscomex".to_string(),
        a => format!("Siscomex ({a})"),
    });
}
