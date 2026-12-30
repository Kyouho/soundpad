# Servidor de prueba, solo en este PC. Si existe el archivo "cortar", envia los
# .exe a la mitad.
param([string]$Carpeta)
$l = [Net.Sockets.TcpListener]::new([Net.IPAddress]::Loopback, 8765)
$l.Start()
while ($true) {
    $c = $l.AcceptTcpClient()
    try {
        $s = $c.GetStream(); $s.ReadTimeout = 3000
        $r = [IO.StreamReader]::new($s)
        $n = Split-Path -Leaf (($r.ReadLine() -split ' ')[1])
        while ($r.ReadLine()) { }
        $f = Join-Path $Carpeta $n
        if (Test-Path -LiteralPath $f -PathType Leaf) {
            $b = [IO.File]::ReadAllBytes($f); $k = $b.Length
            if ($n -like '*.exe' -and (Test-Path (Join-Path $Carpeta 'cortar'))) { $k = [int]($k / 2) }
            $h = "HTTP/1.1 200 OK`r`nContent-Length: $($b.Length)`r`nConnection: close`r`n`r`n"
        } else { $b = @(); $k = 0; $h = "HTTP/1.1 404 No`r`nContent-Length: 0`r`nConnection: close`r`n`r`n" }
        $hb = [Text.Encoding]::ASCII.GetBytes($h); $s.Write($hb, 0, $hb.Length)
        if ($k) { $s.Write($b, 0, $k) }
        $s.Flush()
    } catch { } finally { $c.Close() }
}
