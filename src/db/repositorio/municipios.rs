//! Município pelo nome: o pedido traz `municipio` e, quando precisa, `uf`; o banco guarda o
//! código IBGE, que o XML exige.

use dfe::comum::{CodigoIbge, Municipio, Uf};
use dfe::provedor::{ErroProvedor, Localidades};

use super::validacao::{Erros, so_digitos};
use crate::erro::ErroApi;
use crate::estado::Estado;

/// Faixas de CEP de cada UF (os 5 primeiros dígitos), pela tabela dos Correios.
const FAIXAS_DE_CEP: [(u32, u32, Uf); 30] = [
    (1_000, 19_999, Uf::SP),
    (20_000, 28_999, Uf::RJ),
    (29_000, 29_999, Uf::ES),
    (30_000, 39_999, Uf::MG),
    (40_000, 48_999, Uf::BA),
    (49_000, 49_999, Uf::SE),
    (50_000, 56_999, Uf::PE),
    (57_000, 57_999, Uf::AL),
    (58_000, 58_999, Uf::PB),
    (59_000, 59_999, Uf::RN),
    (60_000, 63_999, Uf::CE),
    (64_000, 64_999, Uf::PI),
    (65_000, 65_999, Uf::MA),
    (66_000, 68_899, Uf::PA),
    (68_900, 68_999, Uf::AP),
    (69_000, 69_299, Uf::AM),
    (69_300, 69_399, Uf::RR),
    (69_400, 69_899, Uf::AM),
    (69_900, 69_999, Uf::AC),
    (70_000, 72_799, Uf::DF),
    (72_800, 72_999, Uf::GO),
    (73_000, 73_699, Uf::DF),
    (73_700, 76_799, Uf::GO),
    (76_800, 76_999, Uf::RO),
    (77_000, 77_999, Uf::TO),
    (78_000, 78_899, Uf::MT),
    (79_000, 79_999, Uf::MS),
    (80_000, 87_999, Uf::PR),
    (88_000, 89_999, Uf::SC),
    (90_000, 99_999, Uf::RS),
];

/// UF do CEP (com ou sem máscara).
pub fn uf_do_cep(cep: &str) -> Option<Uf> {
    let digitos = so_digitos(cep);
    if digitos.len() != 8 {
        return None;
    }
    let inicio: u32 = digitos[..5].parse().ok()?;
    FAIXAS_DE_CEP
        .iter()
        .find(|(de, ate, _)| (*de..=*ate).contains(&inicio))
        .map(|(_, _, uf)| *uf)
}

/// Município gravado, pelo código IBGE.
pub async fn por_codigo(estado: &Estado, codigo: i64) -> Result<Municipio, ErroApi> {
    let ibge = u32::try_from(codigo)
        .ok()
        .and_then(|c| CodigoIbge::new(c).ok())
        .filter(|c| c.municipio());
    let Some(ibge) = ibge else {
        return Err(ErroApi::campo("municipio", format!("{codigo} não existe")));
    };
    match estado.provedor.municipio(ibge).await {
        Ok(m) => Ok(m),
        Err(ErroProvedor::NaoEncontrado(_)) => {
            Err(ErroApi::campo("municipio", format!("{codigo} não existe")))
        }
        Err(e) => Err(ErroApi::Interno(e.to_string())),
    }
}

/// Código IBGE que vai para o banco.
pub fn codigo(municipio: &Municipio) -> Result<i64, ErroApi> {
    municipio
        .codigo
        .map(|c| i64::from(c.valor()))
        .ok_or_else(|| ErroApi::Interno(format!("{} sem código IBGE", municipio.nome)))
}

/// Município de um endereço, como veio no pedido.
#[derive(Debug, Clone, Copy)]
pub struct Informado<'a> {
    /// Nome.
    pub nome: Option<&'a str>,
    /// Sigla da UF.
    pub uf: Option<&'a str>,
    /// CEP, de onde sai a UF quando ela não veio.
    pub cep: Option<&'a str>,
    /// Código IBGE já gravado (`0` = nenhum), que vale quando o nome não veio.
    pub gravado: i64,
}

/// Acha o município e anota em `e` o que estiver errado. A UF é a do pedido ou a do CEP; sem
/// nenhuma das duas, o nome vale se só existir numa UF.
pub async fn conferir(
    estado: &Estado,
    e: &mut Erros,
    informado: Informado<'_>,
) -> Result<Option<Municipio>, ErroApi> {
    let Some(nome) = informado.nome.map(str::trim) else {
        if informado.uf.is_some() {
            e.anotar("municipio", "informe junto com a uf");
        } else if informado.gravado == 0 {
            e.anotar("municipio", "obrigatório");
        } else {
            return por_codigo(estado, informado.gravado).await.map(Some);
        }
        return Ok(None);
    };
    if nome.is_empty() {
        e.anotar("municipio", "obrigatório");
        return Ok(None);
    }
    let interno = |erro: ErroProvedor| ErroApi::Interno(erro.to_string());
    let (uf, origem) = match informado.uf {
        Some(sigla) => match sigla.parse::<Uf>() {
            Ok(uf) => (Some(uf), String::new()),
            Err(_) => {
                e.anotar("uf", "sigla desconhecida");
                return Ok(None);
            }
        },
        None => {
            let cep = informado.cep.unwrap_or_default();
            (uf_do_cep(cep), format!(" (UF do CEP {cep})"))
        }
    };
    if let Some(uf) = uf {
        return match estado.provedor.buscar_municipio(nome, uf).await {
            Ok(m) => Ok(Some(m)),
            Err(ErroProvedor::NaoEncontrado(_)) => {
                e.anotar("municipio", format!("{nome} não existe em {uf}{origem}"));
                Ok(None)
            }
            Err(erro) => Err(interno(erro)),
        };
    }
    let mut achados = estado
        .provedor
        .municipios_com_nome(nome)
        .await
        .map_err(interno)?;
    match achados.len() {
        0 => e.anotar("municipio", format!("{nome} não existe")),
        1 => return Ok(achados.pop()),
        _ => {
            let ufs: Vec<&str> = achados.iter().map(|m| m.uf.sigla()).collect();
            e.anotar(
                "uf",
                format!("{nome} existe em {}: informe qual", ufs.join(", ")),
            );
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn uf_pelo_cep() {
        for (cep, uf) in [
            ("01001-000", Some(Uf::SP)),
            ("87701000", Some(Uf::PR)),
            ("69305-000", Some(Uf::RR)),
            ("69400-000", Some(Uf::AM)),
            ("72800-000", Some(Uf::GO)),
            ("73050-000", Some(Uf::DF)),
            ("76801-000", Some(Uf::RO)),
            ("99999-999", Some(Uf::RS)),
            ("00999-999", None),
            ("8770100", None),
            ("", None),
        ] {
            assert_eq!(uf_do_cep(cep), uf, "{cep}");
        }
    }

    #[test]
    fn faixas_em_ordem_e_sem_uf_de_fora() {
        for par in FAIXAS_DE_CEP.windows(2) {
            assert!(par[0].0 <= par[0].1 && par[0].1 < par[1].0, "{par:?}");
        }
        for uf in Uf::TODAS.iter().filter(|u| **u != Uf::EX) {
            assert!(FAIXAS_DE_CEP.iter().any(|f| f.2 == *uf), "{uf}");
        }
    }
}
