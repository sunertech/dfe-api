# Armazenamento e compressão dos XMLs no SQLite (BLOB + gzip)

> Parte do [plano da API](plano.md) (§7.12, decisão A17). Esquema em [`banco.md`](banco.md) (tabela `xmls`). Decisões pendentes em [`decisoes-em-aberto.md`](decisoes-em-aberto.md).

---

## 1. Medição: gzip × zstd

Medido em 09/12/2026 com 6 NFC-e reais dos testes do `dfe` e do `sped-nfe`: 2 a 4 itens, assinadas, sem espaços entre as tags (como a SEFAZ recebe). Ferramentas: Python 3.14, módulos `gzip` e `compression.zstd` (libzstd 1.5.7).

| Compressão | Tamanho médio | Redução |
| :--- | ---: | ---: |
| Sem compressão | 7,6 KB | — |
| **gzip nível 6 (escolhido)** | **3,5 KB** | **53,9%** |
| gzip nível 9 | 3,5 KB | 54,2% |
| zstd nível 3 | 3,5 KB | 53,6% |
| zstd nível 19 | 3,4 KB | 55,3% |
| zstd nível 3 + dicionário do emitente (16 KB) | 0,75 KB | ~90% |

- **Comprimindo cada nota separadamente, gzip e zstd empatam** (~54%).
  - A assinatura (`SignatureValue`, `DigestValue`) e o certificado (`X509Certificate`) ocupam de 1,8 a 3,1 KB em base64 por nota. Esse trecho quase não comprime dentro de uma nota só.
  - As notas com o certificado maior, mais parecido com um A1 real, ficaram entre 46% e 58% de redução.
  - A estimativa anterior deste documento, de 70% a 75%, não se confirmou.
- **Velocidade não decide.** Por nota, o zstd comprimiu em 21 µs e o gzip em 74 µs; descomprimiram em 8 µs e 14 µs. Os tempos são em Python e servem só para comparar os dois. A 1.000 notas por dia, a diferença não chega a 0,1 s por dia.
- **O zstd só ganharia com um dicionário treinado por emitente** (~90% no teste, com 1.000 variações sintéticas de uma nota real e o mesmo certificado).

**Escolha: gzip nível 6, sem dicionário (A17).**
- O gzip é universal: qualquer sistema (PHP `gzdecode`, Delphi `System.ZLib`, Java, .NET, `gunzip`) lê o blob direto do banco.
- O dicionário zstd foi descartado, porque obrigaria quem lê o banco a ter a biblioteca zstd e o dicionário certo.
- O nível 9 ganha só 0,3 ponto percentual e é mais lento.

---

## 2. Dimensionamento em 5 anos (1.825 dias)

Base: NFC-e autorizada (`procNFe`) de 2 itens, com 7,5 KB sem compressão e 3,5 KB em gzip. A conta considera só o XML autorizado. Se o `assinado` também for mantido (A13), o espaço de XML praticamente dobra. Índices e as demais tabelas não estão incluídos.

| Porte | Volume diário | Notas em 5 anos | Sem compressão | gzip nível 6 |
| :--- | ---: | ---: | ---: | ---: |
| **Pequeno** | 150 notas/dia | 273.750 | ~2,1 GB | ~0,95 GB |
| **Médio** | 400 notas/dia | 730.000 | ~5,5 GB | ~2,5 GB |
| **Grande** | 1.000 notas/dia | 1.825.000 | ~13,8 GB | ~6,3 GB |

Para comparação, o zstd com dicionário (descartado) ficaria em ~0,2, ~0,55 e ~1,4 GB.

---

## 3. Estratégia

- **Coluna binária (`BLOB`):** o XML comprimido fica em `xmls.conteudo`. Os campos de busca (chave, data, número, situação) ficam em colunas indexadas de `notas`, então as consultas não leem os blobs.
- **Formato gzip** (RFC 1952), não zlib nem DEFLATE puro: o blob salvo em arquivo abre com `gunzip`, e o CRC32 do próprio gzip confere a integridade na leitura.
- **`tamanho` e `sha256`** são os do XML descomprimido.
  - `tamanho` limita a memória na descompressão: um blob corrompido ou maior que o gravado falha sem estourar a memória.
  - `sha256` é conferido na exportação para o contador.
- **SQLite:** `PRAGMA journal_mode = WAL` permite que o PDV leia enquanto os workers gravam. O `synchronous` fica em **`FULL`**, não `NORMAL` (A10).
  - Em WAL, o `NORMAL` não corrompe o banco, mas uma queda de energia pode desfazer os últimos commits.
  - Numa NFC-e em contingência, o consumidor já levou o cupom com aquele número e aquela chave, então o XML assinado não pode se perder.
  - O custo do `FULL` é uma gravação forçada no disco por commit, irrelevante nesse volume.

---

## 4. Exemplo em Rust (`flate2`)

### Dependência (`Cargo.toml`)
```toml
[dependencies]
flate2 = "1"   # backend padrão em Rust puro (miniz_oxide)
```

### Compressão e descompressão
```rust
use std::io::{self, Read, Write};

use flate2::{read::GzDecoder, write::GzEncoder, Compression};

/// Comprime o XML para gravar em `xmls.conteudo`; `xmls.tamanho` recebe `xml.len()`.
pub fn comprimir_xml(xml: &str) -> io::Result<Vec<u8>> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default()); // nível 6
    gz.write_all(xml.as_bytes())?;
    gz.finish()
}

/// `tamanho` limita a memória: blob corrompido ou maior que o gravado falha sem estourar.
pub fn descomprimir_xml(blob: &[u8], tamanho: usize) -> io::Result<String> {
    let mut xml = String::with_capacity(tamanho);
    GzDecoder::new(blob).take(tamanho as u64 + 1).read_to_string(&mut xml)?;
    if xml.len() != tamanho {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "tamanho difere do gravado"));
    }
    Ok(xml)
}
```

---

## 5. Guarda e operação

1. **Nada fiscal é apagado localmente** ([`banco.md`](banco.md) §11). A regra geral de guarda é de **5 anos**, mas as regras de transição do IBS/CBS (2026–2033) podem exigir guarda estendida (até 11 anos em operações específicas com crédito/apuração futura). Como o banco local não apaga nada, esse prazo só pesa na cópia externa.
2. **Arquivo morto anual** (proposta, A14): XMLs de anos fechados vão para `storage/arquivo/xmls-AAAA.db`, e o banco ativo fica leve para o backup diário.
3. **Cópia em nuvem** (S3 / Cloudflare R2; proposta, A16): fora do v1, com o worker `replicador` desenhado. A operação continua sem depender da nuvem.
