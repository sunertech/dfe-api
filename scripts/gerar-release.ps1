<#
.SYNOPSIS
Gera o release e deixa em dia as cópias do banco em target\.

.DESCRIPTION
  target\release\dfe-api.exe                executável
  target\banco-inicial.db                   gerado de novo quando migrations\ ou dados\ mudam
  target\release\banco-inicial.db           cópia, ao lado do executável
  target\release\storage\db\banco.db        banco de teste: se foi criado com outra versão das
                                            migrações, vira banco-antigo.db e um novo entra no lugar

.PARAMETER Banco
Gera o banco inicial mesmo que nada tenha mudado.

.EXAMPLE
powershell -ExecutionPolicy Bypass -File scripts\gerar-release.ps1
#>
param([switch]$Banco)

$ErrorActionPreference = 'Stop'
$raiz = Split-Path -Parent $PSScriptRoot
$exe = Join-Path $raiz 'target\release\dfe-api.exe'
$inicial = Join-Path $raiz 'target\banco-inicial.db'
$copia = Join-Path $raiz 'target\release\banco-inicial.db'
$storage = Join-Path $raiz 'target\release\storage'
$teste = Join-Path $storage 'db\banco.db'

# 0 = serve para este executável; 2 = criado com outra versão das migrações; 1 = outro problema.
function Get-SituacaoDoBanco($arquivo) {
    $null = & $exe conferir-banco $arquivo
    return $LASTEXITCODE
}

# O primeiro nome livre: banco-antigo.db, banco-antigo-2.db...
function Get-NomeLivre($pasta) {
    $n = 1
    do {
        $sufixo = if ($n -eq 1) { '' } else { "-$n" }
        $nome = "banco-antigo$sufixo.db"
        $n++
    } while (Test-Path (Join-Path $pasta $nome))
    return $nome
}

Push-Location $raiz
try {
    cargo build --release
    if ($LASTEXITCODE -ne 0) {
        throw 'A compilação falhou. Se o dfe-api estiver rodando na target\release, pare-o antes.'
    }

    $gerar = $Banco -or -not (Test-Path $inicial)
    if (-not $gerar) {
        $gerado = (Get-Item $inicial).LastWriteTimeUtc
        $novos = Get-ChildItem dados, migrations -Recurse -File |
            Where-Object { $_.LastWriteTimeUtc -gt $gerado }
        $gerar = $novos -or (Get-SituacaoDoBanco $inicial) -ne 0
    }
    if ($gerar) {
        & $exe preparar-banco --dados dados --saida $inicial --substituir
        if ($LASTEXITCODE -ne 0) { throw 'O banco inicial não foi gerado.' }
    }
    if (-not (Test-Path $copia) -or
        (Get-FileHash $inicial).Hash -ne (Get-FileHash $copia).Hash) {
        Copy-Item $inicial $copia -Force
    }

    if (Test-Path $storage) {
        # A instalação como serviço deixa o storage só para administradores.
        try { $null = Get-ChildItem (Join-Path $storage 'db') -ErrorAction Stop }
        catch { throw "Sem acesso a ${storage}: use um terminal de administrador." }
    }
    if (Test-Path $teste) {
        switch (Get-SituacaoDoBanco $teste) {
            0 { }
            2 {
                $pasta = Split-Path -Parent $teste
                $antigo = Get-NomeLivre $pasta
                # O -wal pode ter dados que ainda não foram para o banco: vai junto.
                foreach ($parte in '-wal', '-shm', '') {
                    if (Test-Path "$teste$parte") {
                        Rename-Item "$teste$parte" "$antigo$parte"
                    }
                }
                Copy-Item $inicial $teste
                Write-Host "banco de teste recriado; o anterior ficou em $(Join-Path $pasta $antigo)"
            }
            default { throw "O banco de teste ($teste) não pôde ser conferido." }
        }
    }

    foreach ($arquivo in $exe, $inicial, $copia) {
        '{0,7:N1} MB  {1}' -f ((Get-Item $arquivo).Length / 1MB), $arquivo.Substring($raiz.Length + 1)
    }
}
finally {
    Pop-Location
}
