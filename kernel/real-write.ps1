# Mejora 14 (docs/nucleo.md): writes the PC's stick onto USB disk -Disk, as administrator
# (kernel/real.sh starts it, and Windows asks the person first). Before writing, it checks again
# that the disk is USB and the one the person confirmed (its model and size). It writes the
# image from the disk's first byte and the GPT's backup at its end, then reads both back and
# compares their SHA-256. What it did goes to -Log; it exits with 0 only if all went well.
param(
    [Parameter(Mandatory = $true)][int]$Disk,
    [Parameter(Mandatory = $true)][string]$Image,
    [Parameter(Mandatory = $true)][string]$Tail,
    [Parameter(Mandatory = $true)][string]$Expect,
    [Parameter(Mandatory = $true)][string]$Log
)
$ErrorActionPreference = 'Stop'
function Say([string]$s) { Add-Content -Path $Log -Value $s -Encoding utf8 }

function Hash-Range($stream, [long]$start, [long]$length) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    $buf = New-Object byte[] (4MB)
    $stream.Seek($start, [System.IO.SeekOrigin]::Begin) | Out-Null
    $left = $length
    while ($left -gt 0) {
        $n = $stream.Read($buf, 0, [int][Math]::Min([long]$buf.Length, $left))
        if ($n -le 0) { throw "short read at $($length - $left)" }
        $sha.TransformBlock($buf, 0, $n, $null, 0) | Out-Null
        $left -= $n
    }
    $sha.TransformFinalBlock($buf, 0, 0) | Out-Null
    return [System.BitConverter]::ToString($sha.Hash).Replace('-', '').ToLower()
}

try {
    $d = Get-Disk -Number $Disk
    if ($d.BusType -ne 'USB') { Say "disk $Disk is $($d.BusType), not USB: nothing written"; exit 2 }
    if ("$($d.FriendlyName)|$($d.Size)" -ne $Expect) {
        Say "disk $Disk is '$($d.FriendlyName)|$($d.Size)', not the one confirmed ('$Expect'): nothing written"
        exit 2
    }
    $size = [long]$d.Size
    $imageLength = (Get-Item $Image).Length
    $tailLength = (Get-Item $Tail).Length
    $tailAt = $size - $tailLength
    if ($imageLength % 512 -ne 0 -or $tailLength -ne 33 * 512 -or $imageLength -gt $tailAt) {
        Say "the image ($imageLength bytes) and its tail ($tailLength) do not fit disk $Disk ($size bytes): nothing written"
        exit 2
    }
    if ($d.IsReadOnly) { Set-Disk -Number $Disk -IsReadOnly $false }
    if ($d.PartitionStyle -ne 'RAW') {
        # Its partitions and their volumes go first, so that Windows lets the whole disk be written.
        Clear-Disk -Number $Disk -RemoveData -RemoveOEM -Confirm:$false
    }
    $device = New-Object System.IO.FileStream("\\.\PhysicalDrive$Disk", [System.IO.FileMode]::Open,
        [System.IO.FileAccess]::ReadWrite, [System.IO.FileShare]::ReadWrite, 4096, [System.IO.FileOptions]::WriteThrough)
    $buf = New-Object byte[] (4MB)
    foreach ($part in @(@($Image, 0L), @($Tail, $tailAt))) {
        $source = [System.IO.File]::OpenRead($part[0])
        $device.Seek($part[1], [System.IO.SeekOrigin]::Begin) | Out-Null
        while (($n = $source.Read($buf, 0, $buf.Length)) -gt 0) { $device.Write($buf, 0, $n) }
        $source.Close()
    }
    $device.Flush()
    $files = @{}
    foreach ($f in @($Image, $Tail)) { $files[$f] = (Get-FileHash -Algorithm SHA256 $f).Hash.ToLower() }
    $readImage = Hash-Range $device 0 $imageLength
    $readTail = Hash-Range $device $tailAt $tailLength
    $device.Close()
    Update-Disk -Number $Disk
    Say "written: $imageLength bytes at 0 and $tailLength at $tailAt of disk $Disk ($($d.FriendlyName), $size bytes)"
    Say "read back: image $readImage (the file's $($files[$Image])), tail $readTail (the file's $($files[$Tail]))"
    if ($readImage -ne $files[$Image] -or $readTail -ne $files[$Tail]) { Say "NOT the same"; exit 1 }
    Say "the same"
    exit 0
} catch {
    Say "failed: $_"
    exit 1
}
