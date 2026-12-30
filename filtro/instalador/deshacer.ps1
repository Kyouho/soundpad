# Quita el filtro del soundpad y deja Windows como estaba. Se puede repetir.
param([switch]$SinPausa)
. (Join-Path $PSScriptRoot 'comun.ps1')

if (-not (Test-Administrador)) {
    $orden = "-NoProfile -ExecutionPolicy Bypass -File `"$PSCommandPath`""
    if ($SinPausa) { $orden += ' -SinPausa' }
    Start-Process powershell.exe -Verb RunAs -ArgumentList $orden
    exit
}

$fallos = @()
function Intentar([string]$que, [scriptblock]$accion) {
    try { & $accion } catch { $script:fallos += "$que`: $($_.Exception.Message)" }
}

$guardado = $null
if (Test-Path -LiteralPath $Estado) {
    $guardado = Get-Content -LiteralPath $Estado -Raw -Encoding UTF8 | ConvertFrom-Json
}

if ($guardado) {
    foreach ($ruta in $guardado.Claves) {
        Intentar "Quitar el filtro de $ruta" {
            $clave = Open-Valores $ruta
            if ($clave) {
                try {
                    # Solo se quita lo nuestro, por si otro programa añadió algo.
                    $ahora = @($clave.GetValue($ValorFiltro))
                    if ($ahora -contains $Clsid) {
                        $clave.DeleteValue($ValorFiltro, $false)
                        $clave.DeleteValue($ValorModos, $false)
                        $otros = [string[]]@($ahora | Where-Object { $_ -and $_ -ne $Clsid })
                        if ($otros.Count) { $clave.SetValue($ValorFiltro, $otros, 'MultiString') }
                    }
                } finally { $clave.Close() }
            }
        }
    }
    Intentar 'Restaurar la protección de audio' {
        $clave = $HKLM.OpenSubKey($Audio, $true)
        try {
            if ($null -eq $guardado.Proteccion) {
                $clave.DeleteValue('DisableProtectedAudioDG', $false)
            } else {
                $clave.SetValue('DisableProtectedAudioDG', [int]$guardado.Proteccion, 'DWord')
            }
        } finally { $clave.Close() }
    }
}
Intentar 'Quitar el registro del filtro' {
    $HKLM.DeleteSubKeyTree($ClaveApo, $false)
    $HKLM.DeleteSubKeyTree($ClaveClsid, $false)
}
Intentar 'Cerrar el soundpad' {
    foreach ($proceso in Get-Process soundpad -ErrorAction SilentlyContinue) {
        $proceso.CloseMainWindow() | Out-Null
        if (-not $proceso.WaitForExit(5000)) { throw 'Ciérralo y repite.' }
    }
}
Intentar 'Reiniciar el audio' { Restart-Audio }
# Después de reiniciar: hasta entonces el servicio de audio lo tiene abierto.
# Con el enlace fuera, el soundpad vuelve a usar VB-CABLE.
Intentar 'Borrar el enlace' {
    if (Test-Path -LiteralPath $Enlace) { Remove-Item -LiteralPath $Enlace -Force }
}
Intentar 'Borrar el acceso directo' {
    if (Test-Path -LiteralPath $Acceso) { Remove-Item -LiteralPath $Acceso -Force }
}

if ($fallos.Count) {
    Write-Host 'No se pudo deshacer todo:' -ForegroundColor Red
    $fallos | ForEach-Object { Write-Host " - $_" }
    Write-Host 'Reinicia el PC y vuelve a ejecutarlo.'
} else {
    # Lo último, para poder repetir si algo falla.
    foreach ($nombre in 'soundpad_filtro.dll', 'estado.json') {
        Remove-Item -LiteralPath (Join-Path $Destino $nombre) -Force -ErrorAction SilentlyContinue
    }
    Write-Host 'Listo: el filtro ya no está y Windows quedó como antes.' -ForegroundColor Green
}
if (-not $SinPausa) { Read-Host 'Pulsa Intro para cerrar' }
exit $fallos.Count
