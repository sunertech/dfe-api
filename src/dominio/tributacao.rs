//! Perfil tributário → tributação da DFe-Lib. O perfil guarda códigos (CST, CSOSN) e
//! alíquotas; a Lib trabalha com situações genéricas e escolhe o grupo do XML.

use chrono::NaiveDate;
use dfe::comum::{ClassTrib, CstIbsCbs, Modelo, Origem, Percentual, Regime};
use dfe::regra::RegrasVigencia;
use dfe::tributo::{
    AliquotaEspecifica, ApuracaoIbsCbs, CalculoIpi, CalculoPisCofins, ComposicaoSimples,
    CsosnSemCredito, CsosnSt, CstAliquota, Fcp, IbsCbs, Icms, IcmsProprio, IcmsSimples, IcmsSt,
    Ipi, ModalidadeBc, MotivoIsencao, MotivoSemIncidencia, PisCofins, Seletivo, SituacaoIpi,
    Tributacao,
};

use crate::db::escala::Escala4;
use crate::db::repositorio::perfis::Perfil;
use crate::erro::ErroCampo;

/// O que, fora do perfil, muda a tributação do item.
#[derive(Debug, Clone, Copy)]
pub struct Operacao {
    /// Modelo da nota.
    pub modelo: Modelo,
    /// Regime do emitente.
    pub regime: Regime,
    /// Data de emissão.
    pub data: NaiveDate,
}

fn percentual(v: Escala4) -> Percentual {
    Percentual::new(v.para_decimal().normalize())
}

fn opcional(v: Option<Escala4>) -> Option<Percentual> {
    v.map(percentual)
}

/// Tributação de um item pelo perfil.
pub fn montar(
    perfil: &Perfil,
    origem: Origem,
    operacao: Operacao,
) -> Result<Tributacao, Vec<ErroCampo>> {
    let regras = RegrasVigencia::default();
    let mut erros = Vec::new();
    let icms = icms(perfil).map_err(|e| erros.push(e)).ok();
    let pis = pis(perfil).map_err(|e| erros.push(e)).ok();
    let cofins = cofins(perfil).map_err(|e| erros.push(e)).ok();
    let ipi = ipi(perfil).map_err(|e| erros.push(e)).ok().flatten();
    if let Some(icms) = &icms
        && icms.simples() != operacao.regime.usa_csosn()
    {
        erros.push(ErroCampo::new(
            "icms_codigo",
            format!(
                "o perfil \"{}\" usa {} {}, que não serve para o regime do emitente",
                perfil.nome,
                if icms.simples() { "CSOSN" } else { "CST" },
                perfil.icms_codigo
            ),
        ));
    }
    let ibs_cbs = ibs_cbs(perfil, operacao, &regras)
        .map_err(|e| erros.push(e))
        .ok()
        .flatten();
    let seletivo = seletivo(perfil).map_err(|e| erros.push(e)).ok().flatten();
    let (Some(icms), Some(pis), Some(cofins)) = (icms, pis, cofins) else {
        return Err(erros);
    };
    if !erros.is_empty() {
        return Err(erros);
    }
    let mut t = Tributacao::new(origem, icms, pis, cofins);
    if !regras.pis_cofins_vigentes(operacao.data) {
        t.pis = None;
        t.cofins = None;
    }
    if operacao.modelo == Modelo::Nfe {
        t.ipi = ipi;
    }
    t.ibs_cbs = ibs_cbs;
    if regras.seletivo_vigente(operacao.data) {
        t.seletivo = seletivo;
    }
    Ok(t)
}

/// Problemas do perfil, qualquer que seja a operação.
pub fn conferir(perfil: &Perfil) -> Vec<ErroCampo> {
    [
        icms(perfil).err(),
        pis(perfil).err(),
        cofins(perfil).err(),
        ipi(perfil).err(),
        seletivo(perfil).err(),
    ]
    .into_iter()
    .flatten()
    .collect()
}

// ───────────────────────────── ICMS ─────────────────────────────

/// Situação do ICMS pelo CST (2 dígitos) ou CSOSN (3 dígitos). No CSOSN 101, 201 e 900 a
/// `icms_aliquota` é a do crédito (`pCredSN`).
fn icms(p: &Perfil) -> Result<Icms, ErroCampo> {
    let codigo = p.icms_codigo.as_str();
    let obrigatorio = |campo: &str, v: Option<Escala4>| {
        v.map(percentual).ok_or_else(|| {
            ErroCampo::new(campo, format!("obrigatório com o código de ICMS {codigo}"))
        })
    };
    let proprio = || -> Result<IcmsProprio, ErroCampo> {
        Ok(IcmsProprio {
            modalidade: ModalidadeBc::ValorOperacao,
            aliquota: obrigatorio("icms_aliquota", p.icms_aliquota)?,
            reducao_base: opcional(p.icms_reducao_base),
            base: None,
        })
    };
    let com_reducao = || -> Result<IcmsProprio, ErroCampo> {
        obrigatorio("icms_reducao_base", p.icms_reducao_base)?;
        proprio()
    };
    let st = || -> Result<IcmsSt, ErroCampo> {
        let mut st = IcmsSt::mva(
            obrigatorio("icms_st_mva", p.icms_st_mva)?,
            obrigatorio("icms_st_aliquota", p.icms_st_aliquota)?,
        );
        st.reducao_base = p.extras().icms_st_reducao_base;
        Ok(st)
    };
    let st_opcional = || match p.icms_st_aliquota {
        Some(_) => st().map(Some),
        None => Ok(None),
    };
    let fcp = opcional(p.icms_fcp_aliquota).map(Fcp::new);
    let credito = || obrigatorio("icms_aliquota", p.icms_aliquota);
    let isento = |motivo| Icms::Isento {
        motivo,
        desoneracao: None,
    };
    let sem_credito = |csosn| Icms::Simples(IcmsSimples::Isento { csosn });
    Ok(match codigo {
        "00" => Icms::Integral {
            proprio: proprio()?,
            fcp,
        },
        "10" => Icms::Cobranca {
            proprio: proprio()?,
            fcp,
            st: st()?,
        },
        "20" => Icms::Reducao {
            proprio: com_reducao()?,
            fcp,
            desoneracao: None,
        },
        "30" => Icms::Parcial {
            st: st()?,
            desoneracao: None,
        },
        "40" => isento(MotivoIsencao::Isenta),
        "41" => isento(MotivoIsencao::NaoTributada),
        "50" => isento(MotivoIsencao::Suspensa),
        "51" => Icms::Diferido {
            proprio: match p.icms_aliquota {
                Some(_) => Some(proprio()?),
                None => None,
            },
            diferimento: p.extras().icms_diferimento,
            fcp,
            diferimento_fcp: None,
            beneficio_reducao: None,
        },
        "60" => Icms::Cobrado { retido: None },
        "70" => Icms::Mista {
            proprio: com_reducao()?,
            fcp,
            st: st()?,
            desoneracao: None,
        },
        "90" => Icms::Generico {
            proprio: match p.icms_aliquota {
                Some(_) => Some(proprio()?),
                None => None,
            },
            fcp,
            st: st_opcional()?,
            desoneracao: None,
            diferimento: p.extras().icms_diferimento,
            diferimento_fcp: None,
            beneficio_reducao: None,
        },
        "101" => Icms::Simples(IcmsSimples::Normal {
            aliquota_credito: credito()?,
        }),
        "102" => sem_credito(CsosnSemCredito::Tributada),
        "103" => sem_credito(CsosnSemCredito::IsencaoFaixa),
        "300" => sem_credito(CsosnSemCredito::Imune),
        "400" => sem_credito(CsosnSemCredito::NaoTributada),
        "201" => Icms::Simples(IcmsSimples::Cobranca {
            st: st()?,
            aliquota_credito: credito()?,
        }),
        "202" => Icms::Simples(IcmsSimples::Parcial {
            csosn: CsosnSt::SemCredito,
            st: st()?,
        }),
        "203" => Icms::Simples(IcmsSimples::Parcial {
            csosn: CsosnSt::IsencaoFaixa,
            st: st()?,
        }),
        "500" => Icms::Simples(IcmsSimples::Cobrado { retido: None }),
        "900" => Icms::Simples(IcmsSimples::Generico {
            proprio: None,
            st: st_opcional()?,
            aliquota_credito: opcional(p.icms_aliquota),
        }),
        _ => {
            return Err(ErroCampo::new(
                "icms_codigo",
                "CST (00, 10, 20, 30, 40, 41, 50, 51, 60, 70, 90) ou CSOSN (101, 102, 103, 201, \
                 202, 203, 300, 400, 500, 900)",
            ));
        }
    })
}

// ───────────────────────────── PIS e COFINS ─────────────────────────────

fn pis(p: &Perfil) -> Result<PisCofins, ErroCampo> {
    pis_cofins("pis_cst", &p.pis_cst, "pis_aliquota", p.pis_aliquota)
}

fn cofins(p: &Perfil) -> Result<PisCofins, ErroCampo> {
    pis_cofins(
        "cofins_cst",
        &p.cofins_cst,
        "cofins_aliquota",
        p.cofins_aliquota,
    )
}

/// Situação do PIS ou da COFINS pelo CST. No CST 03 a alíquota é o valor por unidade.
fn pis_cofins(
    campo_cst: &str,
    cst: &str,
    campo_aliquota: &str,
    aliquota: Option<Escala4>,
) -> Result<PisCofins, ErroCampo> {
    let obrigatoria = || {
        aliquota
            .ok_or_else(|| ErroCampo::new(campo_aliquota, format!("obrigatória com o CST {cst}")))
    };
    let invalido = || ErroCampo::new(campo_cst, "CST de 2 dígitos: 01 a 09 ou 49 a 99");
    let codigo: u8 = cst
        .parse()
        .ok()
        .filter(|_| cst.len() == 2)
        .ok_or_else(invalido)?;
    let sem = |motivo| PisCofins::SemIncidencia { motivo };
    Ok(match codigo {
        1 | 2 => PisCofins::Aliquota {
            cst: if codigo == 1 {
                CstAliquota::Basica
            } else {
                CstAliquota::Diferenciada
            },
            aliquota: percentual(obrigatoria()?),
            base: None,
        },
        3 => PisCofins::Quantidade {
            valor_unidade: obrigatoria()?.para_decimal(),
            quantidade: None,
        },
        4 => sem(MotivoSemIncidencia::Monofasica),
        5 => sem(MotivoSemIncidencia::SubstituicaoTributaria),
        6 => sem(MotivoSemIncidencia::AliquotaZero),
        7 => sem(MotivoSemIncidencia::Isenta),
        8 => sem(MotivoSemIncidencia::SemIncidencia),
        9 => sem(MotivoSemIncidencia::Suspensa),
        49..=99 => PisCofins::Outras {
            cst: codigo,
            calculo: aliquota.map(|a| CalculoPisCofins::Aliquota {
                aliquota: percentual(a),
                base: None,
            }),
        },
        _ => return Err(invalido()),
    })
}

// ───────────────────────────── IPI ─────────────────────────────

fn ipi(p: &Perfil) -> Result<Option<Ipi>, ErroCampo> {
    let Some(cst) = p.ipi_cst.as_deref() else {
        return Ok(None);
    };
    let invalido = || ErroCampo::new("ipi_cst", "CST do IPI: 00 a 05, 49 a 55 ou 99");
    let codigo: u8 = cst
        .parse()
        .ok()
        .filter(|_| cst.len() == 2)
        .ok_or_else(invalido)?;
    let situacao = match codigo {
        0 | 49 | 50 | 99 => SituacaoIpi::Tributado {
            cst: codigo,
            calculo: CalculoIpi::Aliquota {
                aliquota: opcional(p.ipi_aliquota).ok_or_else(|| {
                    ErroCampo::new("ipi_aliquota", format!("obrigatória com o CST {cst}"))
                })?,
                base: None,
            },
        },
        1..=5 | 51..=55 => SituacaoIpi::NaoTributado { cst: codigo },
        _ => return Err(invalido()),
    };
    Ok(Some(Ipi {
        enquadramento: p.ipi_enquadramento.clone().unwrap_or_else(|| "999".into()),
        cnpj_produtor: None,
        selo: None,
        situacao,
    }))
}

// ───────────────────────────── IBS, CBS e IS ─────────────────────────────

fn codigos(
    campo: &str,
    cst: Option<&str>,
    classe: Option<&str>,
) -> Result<Option<(CstIbsCbs, ClassTrib)>, ErroCampo> {
    let (Some(cst), Some(classe)) = (cst, classe) else {
        return Ok(None);
    };
    let erro = |sufixo: &str, e: dfe::comum::ErroValor| {
        ErroCampo::new(format!("{campo}_{sufixo}"), e.to_string())
    };
    Ok(Some((
        CstIbsCbs::novo(cst).map_err(|e| erro("cst", e))?,
        ClassTrib::novo(classe).map_err(|e| erro("cclass_trib", e))?,
    )))
}

/// IBS e CBS. Fica de fora enquanto o regime do emitente não é obrigado (o Simples e o MEI só
/// a partir de 2027). No Simples (CRT 1) não há `gIBSCBS`: o imposto vai no `gTribSN`, quando
/// o perfil informa a composição.
fn ibs_cbs(
    p: &Perfil,
    operacao: Operacao,
    regras: &RegrasVigencia,
) -> Result<Option<IbsCbs>, ErroCampo> {
    let Some((cst, classificacao)) = codigos(
        "ibscbs",
        p.ibscbs_cst.as_deref(),
        p.ibscbs_cclass_trib.as_deref(),
    )?
    else {
        return Ok(None);
    };
    if !regras.ibs_cbs_exigido(operacao.data, operacao.regime) {
        return Ok(None);
    }
    let simples = p.extras().ibscbs_simples;
    let mut ibs = IbsCbs::padrao(cst, classificacao);
    match operacao.regime {
        Regime::SimplesNacional => {
            ibs.apuracao = ApuracaoIbsCbs::SemValores;
            ibs.simples_nacional = simples;
        }
        Regime::SimplesExcessoSublimite => {
            ibs.simples_nacional = simples.map(|s| ComposicaoSimples {
                aliquota_ibs: None,
                ..s
            });
        }
        Regime::Normal | Regime::Mei => {}
    }
    if let (ApuracaoIbsCbs::Padrao(grupo), Some(a)) = (&mut ibs.apuracao, &p.ibscbs_aliquotas) {
        grupo.cbs.aliquota = a.0.cbs;
        grupo.ibs_uf.aliquota = a.0.ibs_uf;
        grupo.ibs_municipio.aliquota = a.0.ibs_mun;
    }
    Ok(Some(ibs))
}

/// Imposto Seletivo (só entra na nota a partir de 2027).
fn seletivo(p: &Perfil) -> Result<Option<Seletivo>, ErroCampo> {
    let Some((cst, classificacao)) =
        codigos("is", p.is_cst.as_deref(), p.is_cclass_trib.as_deref())?
    else {
        return Ok(None);
    };
    Ok(Some(Seletivo {
        cst,
        classificacao,
        base: None,
        aliquota: opcional(p.is_aliquota).unwrap_or_default(),
        especifica: p
            .is_aliquota_especifica
            .as_ref()
            .map(|e| AliquotaEspecifica {
                valor_unidade: e.0.valor.valor(),
                unidade: e.0.unidade.clone(),
                quantidade: None,
            }),
    }))
}
