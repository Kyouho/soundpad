# Instala el filtro del soundpad en un micrófono. Si el micrófono deja de
# funcionar, lo deshace solo. Necesita permiso de administrador.
param(
    # Identificador del micrófono en MMDevices\Audio\Capture, con llaves.
    [Parameter(Mandatory)][ValidatePattern('^\{[0-9a-fA-F-]{36}\}$')][string]$Microfono,
    [Parameter(Mandatory)][string]$Registro,
    # Quita antes el filtro instalado.
    [switch]$Reemplazar
)
. (Join-Path $PSScriptRoot 'comun.ps1')
Start-Transcript -LiteralPath $Registro -Force | Out-Null
$codigo = 1
$empezado = $false
try {
    if (-not (Test-Administrador)) { throw 'Hace falta permiso de administrador.' }
    if ($Reemplazar -and (Test-Path -LiteralPath $Estado)) {
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Destino 'deshacer.ps1') -SinPausa | Out-Host
        if ($LASTEXITCODE) { throw 'No pude quitar el filtro anterior.' }
        # Comprueba que el Deshacer dejó Windows como estaba.
        $clave = $HKLM.OpenSubKey($Audio)
        Write-Host "Protección tras deshacer: '$($clave.GetValue('DisableProtectedAudioDG'))'"
        $clave.Close()
    }
    if (Test-Path -LiteralPath $Estado) { throw 'Ya está instalado. Ejecuta antes el Deshacer.' }

    $base = "SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\Capture\$Microfono\FxProperties"
    # Windows 11 guarda además una copia por perfil de efectos.
    $claves = @($base, "$base\{12325c6d-6d93-4ab3-bff6-d04968d361dd}\Default") | Where-Object {
        $clave = $HKLM.OpenSubKey($_)
        if ($clave) { $clave.Close(); $true }
    }
    if ($claves -notcontains $base) { throw 'No encuentro ese micrófono.' }
    foreach ($ruta in $claves) {
        $clave = $HKLM.OpenSubKey($ruta)
        $ocupado = @($clave.GetValue($ValorFiltro), $clave.GetValue($ValorModos)) | Where-Object { $_ }
        $clave.Close()
        if ($ocupado) { throw "El hueco ya está ocupado en $ruta" }
    }

    # 1. Primero el Deshacer y lo que hay que restaurar.
    $audioClave = $HKLM.OpenSubKey($Audio)
    $proteccion = $audioClave.GetValue('DisableProtectedAudioDG', $null)
    $audioClave.Close()
    New-Item -ItemType Directory -Force -Path $Destino, $Datos | Out-Null
    foreach ($nombre in 'comun.ps1', 'deshacer.ps1') {
        Copy-Item -LiteralPath (Join-Path $PSScriptRoot $nombre) -Destination $Destino -Force
    }
    [ordered]@{ Microfono = $Microfono; Claves = @($claves); Proteccion = $proteccion } |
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

    # 3. Registro del filtro.
    $clave = $HKLM.CreateSubKey("$ClaveClsid\InprocServer32")
    $clave.SetValue('', $dll)
    $clave.SetValue('ThreadingModel', 'Both')
    $clave.Close()
    $clave = $HKLM.CreateSubKey($ClaveApo)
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

    # 4. Permitir filtros sin firmar y añadirlo al micrófono.
    $clave = $HKLM.OpenSubKey($Audio, $true)
    $clave.SetValue('DisableProtectedAudioDG', 1, 'DWord')
    $clave.Close()
    # Predeterminado, comunicaciones, voz y sin procesar. Este último es el que
    # piden los navegadores y WhatsApp: sin él no oirían los sonidos.
    $modos = [string[]]@(
        '{C18E2F7E-933D-4965-B7D1-1EEF228D2AF3}'
        '{98951333-B9CD-48B1-A0A3-FF40682D73F7}'
        '{FC1CFC9B-B9D6-4CFA-B5E0-4BB2166878B2}'
        '{9E90EA20-B493-4FD1-A1A8-7E1361A956CF}'
    )
    foreach ($ruta in $claves) {
        $clave = Open-Valores $ruta
        $clave.SetValue($ValorFiltro, [string[]]@($Clsid), 'MultiString')
        $clave.SetValue($ValorModos, $modos, 'MultiString')
        $clave.Close()
        Write-Host "Añadido en $ruta"
    }
    Restart-Audio

    # 5. Probar de verdad.
    & (Join-Path $PSScriptRoot 'prueba_filtro.exe') modos | Out-Host
    $codigo = $LASTEXITCODE
    Write-Host "Prueba: $codigo"
    if ($codigo -notin 0, 2) { throw 'El micrófono no funciona con el filtro.' }
} catch {
    Write-Host "ERROR: $($_.Exception.Message)" -ForegroundColor Red
    if ($codigo -in 0, 2) { $codigo = 1 }
    if ($empezado) {
        Write-Host 'Deshago los cambios.'
        & powershell.exe -NoProfile -ExecutionPolicy Bypass -File (Join-Path $Destino 'deshacer.ps1') -SinPausa | Out-Host
        Write-Host "Deshacer: $LASTEXITCODE"
    }
}
Stop-Transcript | Out-Null
exit $codigo
