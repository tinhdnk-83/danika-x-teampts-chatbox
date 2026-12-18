Add-Type -AssemblyName System.Drawing
$S = 256
$bmp = New-Object System.Drawing.Bitmap $S,$S
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.SmoothingMode = 'AntiAlias'; $g.Clear([System.Drawing.Color]::Transparent)
# vòng tròn trắng, viền đen
$g.FillEllipse([System.Drawing.Brushes]::White, 9,9,238,238)
$pen = New-Object System.Drawing.Pen ([System.Drawing.Color]::Black), 14
$g.DrawEllipse($pen, 9,9,238,238)
# chữ D to hơn 1/2 (150 -> 225px), căn giữa theo đúng khung hình chữ
$path = New-Object System.Drawing.Drawing2D.GraphicsPath
$fam = New-Object System.Drawing.FontFamily 'Segoe UI'
$path.AddString('D', $fam, [int][System.Drawing.FontStyle]::Bold, 225, (New-Object System.Drawing.PointF 0,0), [System.Drawing.StringFormat]::GenericTypographic)
$b = $path.GetBounds()
# căn giữa theo thị giác: chữ D nặng bên trái (nét đứng) nên dịch sang phải một chút
$opticalShift = 7
$m = New-Object System.Drawing.Drawing2D.Matrix
$m.Translate(($S / 2) - ($b.X + $b.Width / 2) + $opticalShift, ($S / 2) - ($b.Y + $b.Height / 2))
$path.Transform($m)
$g.FillPath([System.Drawing.Brushes]::Black, $path)
"glyph w=$([math]::Round($b.Width)) h=$([math]::Round($b.Height))"
$bmp.Save((Join-Path (Get-Location) 'assets\icon.png'), [System.Drawing.Imaging.ImageFormat]::Png)
$g.Dispose(); $bmp.Dispose()
