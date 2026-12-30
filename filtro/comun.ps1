# Lo que comparten instalar.ps1 y deshacer.ps1.
$ErrorActionPreference = 'Stop'
$Clsid = '{7C0B5E52-3D0C-4E1B-9A57-5B6F2D1E8A34}'
$Destino = Join-Path $env:ProgramFiles 'Soundpad'
$Datos = Join-Path $env:ProgramData 'Soundpad'
$Enlace = Join-Path $Datos 'enlace.bin'
$Estado = Join-Path $Destino 'estado.json'
$Acceso = Join-Path $env:ProgramData 'Microsoft\Windows\Start Menu\Programs\Quitar filtro del soundpad.lnk'
$Audio = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Audio'
$ClaveClsid = "SOFTWARE\Classes\CLSID\$Clsid"
$ClaveApo = "SOFTWARE\Classes\AudioEngine\AudioProcessingObjects\$Clsid"
# PKEY_CompositeFX_ModeEffectClsid: la lista de filtros que Windows aplica en
# orden, también a las apps que piden el micrófono sin procesar. Los filtros
# propios de cada app (el hueco de al lado) no se aplican a esas.
$ValorFiltros = '{d04e05a6-594b-4fb6-a80d-01af5eed7d1d},14'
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

function Restart-Audio {
    # Reinicia también Windows Audio, que depende de este servicio.
    Restart-Service AudioEndpointBuilder -Force
    Start-Service Audiosrv
    (Get-Service Audiosrv).WaitForStatus('Running', '00:00:20')
    Start-Sleep -Seconds 3
}
