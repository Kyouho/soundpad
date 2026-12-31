# Lo que comparten instalar.ps1 y deshacer.ps1.
$ErrorActionPreference = 'Stop'
$ClsidFlujo = '{7C0B5E52-3D0C-4E1B-9A57-5B6F2D1E8A34}'
$ClsidModo = '{7C0B5E52-3D0C-4E1B-9A57-5B6F2D1E8A35}'
$Clsids = $ClsidFlujo, $ClsidModo
$Destino = Join-Path $env:ProgramFiles 'Soundpad'
$Datos = Join-Path $env:ProgramData 'Soundpad'
$Enlace = Join-Path $Datos 'enlace.bin'
$Diagnostico = Join-Path $Datos 'diagnostico.txt'
$Estado = Join-Path $Destino 'estado.json'
$Acceso = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\Quitar filtro del soundpad.lnk'
$Audio = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Audio'
$RaizClsid = 'SOFTWARE\Classes\CLSID'
$RaizApo = 'SOFTWARE\Classes\AudioEngine\AudioProcessingObjects'
# Efectos de flujo (uno por programa) y los modos en que se usan. Windows no los
# aplica a los programas que piden el micrófono sin procesar.
$ValorFlujo = '{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},13'
$ValorModosFlujo = '{d3993a3f-99c2-4402-b5ec-a92a0367664b},5'
# Lista de efectos de modo, compartida con los del fabricante.
$ValorModo = '{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},14'
$ValorModoUnico = '{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},6'
$HKLM = [Microsoft.Win32.RegistryKey]::OpenBaseKey('LocalMachine', 'Registry64')

function Test-Administrador {
    $yo = [Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()
    $yo.IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)
}

# Los administradores pueden escribir valores en estas claves, pero no crear
# subclaves: hay que pedir solo ese permiso.
function Open-Valores([string]$ruta) {
    $permisos = [Security.AccessControl.RegistryRights]'QueryValues, SetValue'
    $HKLM.OpenSubKey($ruta, [Microsoft.Win32.RegistryKeyPermissionCheck]::ReadWriteSubTree, $permisos)
}

# Pone una lista de filtros, o borra el valor si queda vacía.
function Set-Lista($clave, [string]$valor, [string[]]$lista) {
    if ($lista.Count) { $clave.SetValue($valor, $lista, 'MultiString') }
    else { $clave.DeleteValue($valor, $false) }
}

function Restart-Audio {
    $antes = @(Get-Service | Where-Object Status -eq 'Running').Name
    # Reinicia también Windows Audio, que depende de este servicio.
    Restart-Service AudioEndpointBuilder -Force
    Start-Service Audiosrv
    (Get-Service Audiosrv).WaitForStatus('Running', '00:00:20')
    Start-Sleep -Seconds 3
    # Algún servicio del fabricante puede caerse con el reinicio.
    foreach ($servicio in Get-Service -Name $antes -ErrorAction SilentlyContinue) {
        if ($servicio.Status -eq 'Stopped' -and $servicio.StartType -eq 'Automatic') {
            Write-Host "Vuelvo a iniciar $($servicio.Name)"
            Start-Service $servicio.Name -ErrorAction Continue
        }
    }
}
