# Quita el filtro del soundpad y deja Windows como estaba. Se puede repetir.
param([switch]$SinPausa, [switch]$SinCerrar)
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
                    # Se quita solo lo nuestro y se respeta el resto y su orden.
                    foreach ($valor in $ValorFlujo, $ValorModo) {
                        $ahora = @($clave.GetValue($valor))
                        if (-not ($ahora | Where-Object { $_ -in $Clsids })) { continue }
                        $otros = [string[]]@($ahora | Where-Object { $_ -and $_ -notin $Clsids })
                        Set-Lista $clave $valor $otros
                        if ($valor -eq $ValorFlujo -and -not $otros.Count) {
                            $clave.DeleteValue($ValorModosFlujo, $false)
                        }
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
    foreach ($clsid in $Clsids) {
        $HKLM.DeleteSubKeyTree("$RaizApo\$clsid", $false)
        $HKLM.DeleteSubKeyTree("$RaizClsid\$clsid", $false)
    }
}
# Mientras tenga abierto el enlace no se puede borrar. Si lo pide el propio
# soundpad, ya lo soltó.
if (-not $SinCerrar) { Intentar 'Cerrar el soundpad' {
    foreach ($proceso in Get-Process soundpad -ErrorAction SilentlyContinue) {
        $proceso.CloseMainWindow() | Out-Null
        if (-not $proceso.WaitForExit(5000)) { throw 'Ciérralo y repite.' }
    }
} }
Intentar 'Reiniciar el audio' { Restart-Audio }
# Después de reiniciar: hasta entonces el servicio de audio lo tiene abierto.
Intentar 'Borrar el enlace' {
    foreach ($archivo in $Enlace, $Diagnostico) {
        if (Test-Path -LiteralPath $archivo) { Remove-Item -LiteralPath $archivo -Force }
    }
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
    foreach ($nombre in 'soundpad_filtro.dll', 'comun.ps1', 'deshacer.ps1', 'estado.json') {
        Remove-Item -LiteralPath (Join-Path $Destino $nombre) -Force -ErrorAction SilentlyContinue
    }
    Write-Host 'Listo: el filtro ya no está y Windows quedó como antes.' -ForegroundColor Green
}
if (-not $SinPausa) { Read-Host 'Pulsa Intro para cerrar' }
exit $fallos.Count
