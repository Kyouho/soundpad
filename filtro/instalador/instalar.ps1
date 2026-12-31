# Instala el filtro del soundpad en un micrófono. Si el micrófono deja de
# funcionar, lo deshace solo. Necesita permiso de administrador.
param(
    # Identificador del micrófono en MMDevices\Audio\Capture, con llaves.
    [Parameter(Mandatory)][ValidatePattern('^\{[0-9a-fA-F-]{36}\}$')][string]$Microfono,
    [Parameter(Mandatory)][string]$Registro,
    # El soundpad, que mide si el sonido llega.
    [Parameter(Mandatory)][string]$Prueba,
    # Quita antes el filtro instalado.
    [switch]$Reemplazar,
    # No toca la lista de filtros del fabricante.
    [switch]$SoloFlujo,
    # Servicios detenidos que hay que volver a iniciar al terminar.
    [string[]]$Servicios = @()
)
. (Join-Path $PSScriptRoot 'comun.ps1')
Start-Transcript -LiteralPath $Registro -Force | Out-Null
$codigo = 1
$empezado = $false
try {
    if (-not (Test-Administrador)) { throw 'Hace falta permiso de administrador.' }
    if ($Reemplazar -and (Test-Path -LiteralPath $Estado)) {
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'deshacer.ps1') -SinPausa -SinCerrar | Out-Host
        if ($LASTEXITCODE) { throw 'No pude quitar el filtro anterior.' }
        # Comprueba que el Deshacer dejó Windows como estaba.
        $clave = $HKLM.OpenSubKey($Audio)
        Write-Host "Protección tras deshacer: '$($clave.GetValue('DisableProtectedAudioDG'))'"
        $clave.Close()
    }
    if (Test-Path -LiteralPath $Estado) { throw 'Ya está instalado. Ejecuta antes el Deshacer.' }

    $base = "SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture\$Microfono\FxProperties"
    # Windows 11 puede guardar además una copia por perfil de efectos.
    $claves = @($base, "$base\{12325c6d-6d93-4ab3-bff6-d04968d361dd}\Default" | Where-Object {
        $clave = $HKLM.OpenSubKey($_)
        if ($clave) { $clave.Close(); $true }
    })
    if ($claves -notcontains $base) { throw 'Este micrófono no admite filtros de Windows.' }
    foreach ($ruta in $claves) {
        $clave = $HKLM.OpenSubKey($ruta)
        $ocupado = @($clave.GetValue($ValorFlujo)) + @($clave.GetValue($ValorModosFlujo)) | Where-Object { $_ }
        $clave.Close()
        if ($ocupado) { throw "Otro programa ya puso su filtro en este micrófono." }
    }
    $clave = $HKLM.OpenSubKey($base)
    $fabricante = [string[]]@($clave.GetValue($ValorModo) | Where-Object { $_ })
    $unico = $clave.GetValue($ValorModoUnico)
    $clave.Close()
    if ($fabricante | Where-Object { $_ -in $Clsids }) { throw 'El filtro ya está en la lista de modo.' }
    Write-Host "Lista del fabricante: $($fabricante -join ' ')"

    # 1. Primero el Deshacer y lo que hay que restaurar.
    $audioClave = $HKLM.OpenSubKey($Audio)
    $proteccion = $audioClave.GetValue('DisableProtectedAudioDG', $null)
    $audioClave.Close()
    New-Item -ItemType Directory -Force -Path $Destino, $Datos | Out-Null
    foreach ($nombre in 'comun.ps1', 'deshacer.ps1') {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot $nombre) -Destination $Destino -Force
    }
    [ordered]@{ Microfono = $Microfono; Claves = @($claves); Fabricante = $fabricante; Proteccion = $proteccion } |
        ConvertTo-Json | Set-Content -LiteralPath $Estado -Encoding UTF8
    $empezado = $true
    $enlaceDirecto = (New-Object -ComObject WScript.Shell).CreateShortcut($Acceso)
    $enlaceDirecto.TargetPath = "$env:SystemRoot\System32\WindowsPowerShell\v1.0\powershell.exe"
    $enlaceDirecto.Arguments = "-NoProfile -ExecutionPolicy Bypass -File `"$Destino\deshacer.ps1`""
    $enlaceDirecto.Save()

    # 2. El filtro y el archivo por el que recibe los sonidos.
    $dll = Join-Path $Destino 'soundpad_filtro.dll'
    Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'soundpad_filtro.dll') -Destination $dll -Force
    $archivo = [IO.File]::Create($Enlace)
    $archivo.SetLength(1MB)
    $archivo.Close()
    # Usuarios escriben; el servicio de audio, aislado, solo lee.
    & icacls.exe $Enlace /grant '*S-1-5-32-545:(M)' '*S-1-5-19:(R)' '*S-1-15-2-1:(R)' '*S-1-15-2-2:(R)' | Out-Null
    if ($LASTEXITCODE) { throw 'No pude dar permisos al enlace.' }
    & icacls.exe $dll /grant '*S-1-5-19:(RX)' '*S-1-15-2-1:(RX)' '*S-1-15-2-2:(RX)' | Out-Null
    if ($LASTEXITCODE) { throw 'No pude dar permisos al filtro.' }

    # Para saber qué hace Windows con el filtro mientras se prueba.
    Set-Content -LiteralPath $Diagnostico -Value 'Diagnóstico' -Encoding UTF8
    & icacls.exe $Diagnostico /grant '*S-1-5-19:(M)' '*S-1-15-2-1:(M)' '*S-1-15-2-2:(M)' | Out-Null

    # 3. Registro de los dos filtros.
    foreach ($clsid in $Clsids) {
        $clave = $HKLM.CreateSubKey("$RaizClsid\$clsid\InprocServer32")
        $clave.SetValue('', $dll)
        $clave.SetValue('ThreadingModel', 'Both')
        $clave.Close()
        $clave = $HKLM.CreateSubKey("$RaizApo\$clsid")
        $clave.SetValue('FriendlyName', 'Soundpad')
        $clave.SetValue('Copyright', '')
        $numeros = @{
            MajorVersion = 1; MinorVersion = 0; Flags = 15
            MinInputConnections = 1; MaxInputConnections = 1
            MinOutputConnections = 1; MaxOutputConnections = 1
            MaxInstances = -1; NumAPOInterfaces = 1
        }
        foreach ($nombre in $numeros.Keys) { $clave.SetValue($nombre, $numeros[$nombre], 'DWord') }
        $clave.SetValue('APOInterface0', '{FD7F2B29-24D0-4B5C-B177-592C39F9CA10}')
        $clave.Close()
    }

    # 4. Permitir filtros sin firmar.
    $clave = $HKLM.OpenSubKey($Audio, $true)
    $clave.SetValue('DisableProtectedAudioDG', 1, 'DWord')
    $clave.Close()

    # 5. El de flujo cubre los modos normales. El de modo, el que va sin
    # procesar: su sitio en la lista depende del controlador, así que se prueba.
    # Predeterminado, comunicaciones y voz.
    $modos = [string[]]@(
        '{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}'
        '{98951333-B9CD-48B1-A0A3-FF40682D73F7}'
        '{FC1CFC9B-B9D6-4CFA-B5E0-4BB2166878B2}'
    )
    foreach ($ruta in $claves) {
        $clave = Open-Valores $ruta
        $clave.SetValue($ValorFlujo, [string[]]@($ClsidFlujo), 'MultiString')
        $clave.SetValue($ValorModosFlujo, $modos, 'MultiString')
        $clave.Close()
    }
    $variantes = @()
    if ($fabricante.Count -and -not $SoloFlujo) {
        $variantes += , @('después del fabricante', [string[]]($fabricante + $ClsidModo))
        $variantes += , @('antes del fabricante', [string[]](@($ClsidModo) + $fabricante))
    }
    # Con un filtro único del fabricante (,6) no: el nuestro lo apagaría.
    if (-not $fabricante.Count -and -not $unico -and -not $SoloFlujo) {
        $variantes += , @('sin fabricante', [string[]]@($ClsidModo))
    }
    $variantes += , @('solo flujo', $fabricante)
    foreach ($variante in $variantes) {
        Write-Host "== $($variante[0])"
        Add-Content -LiteralPath $Diagnostico -Value "== $($variante[0])" -Encoding UTF8
        $clave = Open-Valores $base
        Set-Lista $clave $ValorModo $variante[1]
        $clave.Close()
        Restart-Audio
        # El soundpad no es de consola: PowerShell solo lo espera y lo escucha si
        # su salida va a otra orden.
        $global:LASTEXITCODE = 3
        $salida = @(& $Prueba --probar-filtro | ForEach-Object { $_ })
        $codigo = $global:LASTEXITCODE
        $salida | Out-Host
        Write-Host "Prueba: $codigo"
        # Vale si llega en todos los modos; la última, si al menos no rompe nada.
        if ($codigo -eq 0) { break }
    }
    Get-Content -LiteralPath $Diagnostico -Encoding UTF8 | Out-Host
    if ($codigo -notin 0, 2) { throw 'El micrófono no funciona con el filtro.' }
    if (-not ($salida -match ', LLEGA$')) { throw 'El sonido no llega en ningún modo.' }
    # Sin el archivo, el filtro no escribe nada.
    Remove-Item -LiteralPath $Diagnostico -Force
    foreach ($nombre in $Servicios) {
        # No es parte del filtro: si falla, solo se avisa.
        try { Start-Service $nombre } catch { Write-Host "No pude iniciar $nombre`: $($_.Exception.Message)" }
        Write-Host "$nombre`: $((Get-Service $nombre).Status)"
    }
} catch {
    Write-Host "ERROR: $($_.Exception.Message)" -ForegroundColor Red
    if ($codigo -in 0, 2) { $codigo = 1 }
    if ($empezado) {
        Write-Host 'Deshago los cambios.'
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $PSScriptRoot 'deshacer.ps1') -SinPausa -SinCerrar | Out-Host
        Write-Host "Deshacer: $LASTEXITCODE"
    }
}
Stop-Transcript | Out-Null
exit $codigo
