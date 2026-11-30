# Serves this folder to this computer only and opens it in the default browser.
# Keep the window open while you play; close it to stop. Run it with start-windows.bat.
$root = (Split-Path -Parent $MyInvocation.MyCommand.Path).TrimEnd('\') + '\'
$types = @{
  '.html' = 'text/html; charset=utf-8'; '.js' = 'text/javascript'; '.json' = 'application/json'
  '.wasm' = 'application/wasm'; '.txt' = 'text/plain; charset=utf-8'
}

# the first free port from 8034 on: Start fails when another program has the port
$port = 8034
while ($true) {
  $listener = New-Object System.Net.HttpListener
  $listener.Prefixes.Add("http://localhost:$port/")
  try { $listener.Start(); break } catch { if ($port -ge 8050) { throw }; $port++ }
}

Write-Host "Skies of Arcadia Legends, web export: http://localhost:$port/"
Write-Host "Keep this window open while you play. Close it to stop."
Start-Process "http://localhost:$port/"

while ($listener.IsListening) {
  $context = $listener.GetContext()
  # a browser that drops a request in the middle (a reload, a closed tab) breaks the write: go on serving
  try {
    $name = [Uri]::UnescapeDataString($context.Request.Url.AbsolutePath).TrimStart('/')
    if ($name -eq '') { $name = 'index.html' }
    $file = [IO.Path]::GetFullPath((Join-Path $root $name))
    if ($file.StartsWith($root, [StringComparison]::OrdinalIgnoreCase) -and (Test-Path -LiteralPath $file -PathType Leaf)) {
      $bytes = [IO.File]::ReadAllBytes($file)
      $type = $types[[IO.Path]::GetExtension($file).ToLower()]
      if (-not $type) { $type = 'application/octet-stream' }
      $context.Response.ContentType = $type
      $context.Response.Headers.Add('Cache-Control', 'no-store')
      $context.Response.ContentLength64 = $bytes.Length
      $context.Response.OutputStream.Write($bytes, 0, $bytes.Length)
    } else {
      $context.Response.StatusCode = 404
    }
    $context.Response.Close()
  } catch {
    Write-Host "a request was dropped: $($context.Request.Url.AbsolutePath)"
  }
}
