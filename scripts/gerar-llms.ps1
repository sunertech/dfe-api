<#
.SYNOPSIS
Gera o llms-full.txt: as páginas de docs\api num arquivo só, para dar a um assistente de IA.

.EXAMPLE
powershell -ExecutionPolicy Bypass -File scripts\gerar-llms.ps1
#>
$ErrorActionPreference = 'Stop'
$raiz = Split-Path -Parent $PSScriptRoot
# Na ordem de leitura.
$paginas = 'inicio', 'configuracao', 'cadastros', 'vendas', 'notas', 'contingencia', 'relatorios', 'erros'
$utf8 = New-Object Text.UTF8Encoding $false

$texto = @'
# Documentação da DFe-API

> Servidor fiscal local, em HTTP e JSON, que emite NFC-e, NF-e e NFS-e para o PDV. Este arquivo tem toda a documentação, para um assistente de IA integrar um sistema à API. Todos os exemplos levam também o cabeçalho `Authorization: Bearer <DFE_TOKEN>`.

'@
foreach ($pagina in $paginas) {
    $conteudo = [IO.File]::ReadAllText((Join-Path $raiz "docs\api\$pagina.md"), $utf8).Trim()
    # Os links entre páginas viram só o texto: está tudo aqui.
    $texto += "`n---`n`n" + [regex]::Replace($conteudo, '\[([^\]]+)\]\([a-z]+\.md\)', '$1') + "`n"
}
$destino = Join-Path $raiz 'llms-full.txt'
[IO.File]::WriteAllText($destino, $texto.Replace("`r`n", "`n"), $utf8)
'{0:N1} KB em llms-full.txt' -f ((Get-Item $destino).Length / 1KB)
