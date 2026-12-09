# Dimensionamento e Armazenamento de XMLs no SQLite (BLOB + Zstd)

## 1. Estimativa de Volume em 5 Anos (1.825 dias)

Considerando uma **NFC-e** média de restaurante (2 a 5 itens + assinatura digital + protocolo SEFAZ) pesando aproximadamente **6,5 KB** em texto puro (~7 KB somando metadados e índices no SQLite):

| Porte do Restaurante | Volume Diário | Total de Notas (5 anos) | Sem Compressão (`TEXT`) | Comprimido (`BLOB` Zstd) |
| :--- | :---: | :---: | :---: | :---: |
| **Pequeno** | 150 notas/dia | 273.750 | ~1,8 GB | **~550 MB** |
| **Médio** | 400 notas/dia | 730.000 | ~4,9 GB | **~1,5 GB** |
| **Grande / Movimentado** | 1.000 notas/dia | 1.825.000 | ~12,2 GB | **~3,6 GB** |

> **Por que usar Zstd?** XML fiscal possui estrutura e namespaces altamente repetitivos. O algoritmo **Zstandard (`zstd`)** no nível padrão (`3`) comprime cada nota em microssegundos, reduzindo o espaço em disco em **70% a 75%** e diminuindo drasticamente o I/O de disco no SQLite.

---

## 2. Estratégia de Armazenamento (`BLOB` + Zstd)

* **Coluna Binária (`BLOB`):** Armazene o payload XML comprimido em uma coluna `BLOB` dedicada, mantendo os campos de busca (chave, data, número, status) em colunas indexadas separadas para evitar leituras desnecessárias dos blocos binários durante consultas.
* **Configuração de Performance do SQLite:** Habilite `PRAGMA journal_mode = WAL;` e `PRAGMA synchronous = NORMAL;` para suportar leituras simultâneas do PDV enquanto o worker grava ou retransmite notas em segundo plano sem travar o banco.

---

## 3. Exemplo em Rust (`zstd`)

### Dependência (`Cargo.toml`)
```toml
[dependencies]
zstd = "0.13"
```

### Funções de Compressão e Descompressão
```rust
use std::io;

/// Comprime o XML (String/&str) para bytes Zstd antes de salvar no BLOB
pub fn comprimir_xml(xml: &str) -> io::Result<Vec<u8>> {
    // Nível 3 oferece excelente taxa de compressão (~72%) com latência sub-milissegundo
    zstd::stream::encode_all(xml.as_bytes(), 3)
}

/// Descomprime o BLOB do SQLite de volta para String XML
pub fn descomprimir_xml(blob: &[u8]) -> io::Result<String> {
    let bytes = zstd::stream::decode_all(blob)?;
    String::from_utf8(bytes)
        .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
```

---

## 4. Boas Práticas Operacionais e Legais

1. **Particionamento Anual (Arquivo Morto):** Mantenha o banco ativo leve apenas com o ano corrente (ou últimos 12 meses) para backups diários instantâneos, arquivando anos fechados em arquivos anuais separados.
2. **Prazo de Guarda (Transição Reforma Tributária / RTC):** Embora a regra geral seja de **5 anos**, as regras de transição do IBS/CBS (2026–2033) podem exigir guarda estendida (até 11 anos em operações específicas com crédito/apuração futura). Mantenha cópia sincronizada em armazenamento em nuvem (S3 / Cloudflare R2) além do SQLite local.
