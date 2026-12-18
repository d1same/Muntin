# Builds Muntin's full Windows (.ico) + Microsoft Store MSIX + Partner Center brand asset kit
# from assets/brand/muntin-master-source.jpg using edge-aware background flood-fill & smooth alpha feathering.
Set-StrictMode -Version Latest
$ErrorActionPreference = "Stop"

Add-Type -AssemblyName System.Drawing

$root = Split-Path -Parent $PSScriptRoot
$brandDir = Join-Path $root "assets\brand"
$storeDir = Join-Path $root "assets\store"
$sourcePath = Join-Path $brandDir "muntin-master-source.jpg"

if (-not (Test-Path -LiteralPath $sourcePath)) {
    throw "Master logo source not found at $sourcePath"
}

New-Item -ItemType Directory -Force -Path $brandDir | Out-Null
New-Item -ItemType Directory -Force -Path $storeDir | Out-Null

# Use inline C# via Add-Type for fast, crisp pixel-accurate flood-fill cutout + anti-aliased edge feathering
Add-Type -ReferencedAssemblies @("System.Drawing") -TypeDefinition @"
using System;
using System.Collections.Generic;
using System.Drawing;
using System.Drawing.Drawing2D;
using System.Drawing.Imaging;
using System.Runtime.InteropServices;

public static class MuntinLogoProcessor
{
    public static Bitmap CutoutAndTrim(string sourcePath)
    {
        using (var src = new Bitmap(sourcePath))
        {
            int w = src.Width;
            int h = src.Height;
            var argb = new Bitmap(w, h, PixelFormat.Format32bppArgb);
            using (var g = Graphics.FromImage(argb))
            {
                g.DrawImage(src, 0, 0, w, h);
            }

            var rect = new Rectangle(0, 0, w, h);
            var data = argb.LockBits(rect, ImageLockMode.ReadWrite, PixelFormat.Format32bppArgb);
            int stride = data.Stride;
            byte[] buf = new byte[stride * h];
            Marshal.Copy(data.Scan0, buf, 0, buf.Length);

            // Sample background color from top-left 8x8 patch
            long sumR = 0, sumG = 0, sumB = 0;
            int count = 0;
            for (int y = 0; y < 8; y++)
            {
                for (int x = 0; x < 8; x++)
                {
                    int idx = y * stride + x * 4;
                    sumB += buf[idx];
                    sumG += buf[idx + 1];
                    sumR += buf[idx + 2];
                    count++;
                }
            }
            int bgR = (int)(sumR / count);
            int bgG = (int)(sumG / count);
            int bgB = (int)(sumB / count);

            // Flood-fill from outer border pixels closely matching background color
            bool[] isBg = new bool[w * h];
            var q = new Queue<int>();
            const int bgDistThreshold = 15; // tight enough to never bleed into dark slate right face

            Func<int, int, int> colorDist = (x, y) =>
            {
                int idx = y * stride + x * 4;
                int db = buf[idx] - bgB;
                int dg = buf[idx + 1] - bgG;
                int dr = buf[idx + 2] - bgR;
                return Math.Max(Math.Abs(dr), Math.Max(Math.Abs(dg), Math.Abs(db)));
            };

            Action<int, int> tryPush = (x, y) =>
            {
                int p = y * w + x;
                if (!isBg[p] && colorDist(x, y) <= bgDistThreshold)
                {
                    isBg[p] = true;
                    q.Enqueue(p);
                }
            };

            for (int x = 0; x < w; x++) { tryPush(x, 0); tryPush(x, h - 1); }
            for (int y = 0; y < h; y++) { tryPush(0, y); tryPush(w - 1, y); }

            while (q.Count > 0)
            {
                int p = q.Dequeue();
                int x = p % w;
                int y = p / w;
                if (x > 0) tryPush(x - 1, y);
                if (x + 1 < w) tryPush(x + 1, y);
                if (y > 0) tryPush(x, y - 1);
                if (y + 1 < h) tryPush(x, y + 1);
            }

            // Apply transparency and 2px smooth anti-aliased edge feather on boundary pixels
            int minX = w, minY = h, maxX = 0, maxY = 0;
            for (int y = 0; y < h; y++)
            {
                for (int x = 0; x < w; x++)
                {
                    int p = y * w + x;
                    int idx = y * stride + x * 4;
                    if (isBg[p])
                    {
                        buf[idx + 3] = 0;
                    }
                    else
                    {
                        // Check if directly adjacent to background for clean AA fringe removal
                        int bgNeighbors = 0;
                        for (int dy = -1; dy <= 1; dy++)
                        {
                            for (int dx = -1; dx <= 1; dx++)
                            {
                                int nx = x + dx, ny = y + dy;
                                if (nx >= 0 && nx < w && ny >= 0 && ny < h && isBg[ny * w + nx])
                                {
                                    bgNeighbors++;
                                }
                            }
                        }
                        if (bgNeighbors > 0)
                        {
                            int d = colorDist(x, y);
                            if (d < 28)
                            {
                                int alpha = Math.Min(255, Math.Max(0, (d - 10) * 14));
                                buf[idx + 3] = (byte)alpha;
                            }
                        }
                        if (buf[idx + 3] > 20)
                        {
                            if (x < minX) minX = x;
                            if (x > maxX) maxX = x;
                            if (y < minY) minY = y;
                            if (y > maxY) maxY = y;
                        }
                    }
                }
            }

            Marshal.Copy(buf, 0, data.Scan0, buf.Length);
            argb.UnlockBits(data);

            int cropW = Math.Max(1, maxX - minX + 1);
            int cropH = Math.Max(1, maxY - minY + 1);
            int side = Math.Max(cropW, cropH);
            int pad = (int)Math.Round(side * 0.06);
            int canvas = side + pad * 2;

            var master = new Bitmap(1024, 1024, PixelFormat.Format32bppArgb);
            using (var g = Graphics.FromImage(master))
            {
                g.Clear(Color.Transparent);
                g.SmoothingMode = SmoothingMode.HighQuality;
                g.InterpolationMode = InterpolationMode.HighQualityBicubic;
                g.PixelOffsetMode = PixelOffsetMode.HighQuality;
                g.CompositingQuality = CompositingQuality.HighQuality;

                float scale = 1024f / canvas;
                float destW = cropW * scale;
                float destH = cropH * scale;
                float destX = (1024f - destW) / 2f;
                float destY = (1024f - destH) / 2f;

                using (var ia = new ImageAttributes())
                {
                    ia.SetWrapMode(WrapMode.TileFlipXY);
                    g.DrawImage(
                        argb,
                        new Rectangle((int)Math.Round(destX), (int)Math.Round(destY), (int)Math.Round(destW), (int)Math.Round(destH)),
                        minX, minY, cropW, cropH,
                        GraphicsUnit.Pixel,
                        ia
                    );
                }
            }
            argb.Dispose();
            return master;
        }
    }

    public static Bitmap ResizeCentered(Bitmap master, int width, int height, float fillRatio, Color bgColor)
    {
        var bmp = new Bitmap(width, height, PixelFormat.Format32bppArgb);
        using (var g = Graphics.FromImage(bmp))
        {
            g.Clear(bgColor);
            g.SmoothingMode = SmoothingMode.HighQuality;
            g.InterpolationMode = InterpolationMode.HighQualityBicubic;
            g.PixelOffsetMode = PixelOffsetMode.HighQuality;
            g.CompositingQuality = CompositingQuality.HighQuality;

            float side = Math.Min(width, height) * fillRatio;
            float x = (width - side) / 2f;
            float y = (height - side) / 2f;

            using (var ia = new ImageAttributes())
            {
                ia.SetWrapMode(WrapMode.TileFlipXY);
                g.DrawImage(
                    master,
                    new Rectangle((int)Math.Round(x), (int)Math.Round(y), (int)Math.Round(side), (int)Math.Round(side)),
                    0, 0, master.Width, master.Height,
                    GraphicsUnit.Pixel,
                    ia
                );
            }
        }
        return bmp;
    }
}
"@

function Write-MultiResIco {
    param([System.Drawing.Bitmap]$Master, [string]$OutPath, [int[]]$Sizes)
    $pngBlobs = @()
    foreach ($sz in $Sizes) {
        $ratio = if ($sz -le 24) { 0.96 } else { 0.92 }
        $bmp = [MuntinLogoProcessor]::ResizeCentered($Master, $sz, $sz, [float]$ratio, [System.Drawing.Color]::Transparent)
        $ms = New-Object System.IO.MemoryStream
        $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
        $pngBlobs += ,($ms.ToArray())
        $ms.Dispose()
        $bmp.Dispose()
    }

    $fs = [System.IO.File]::Open($OutPath, [System.IO.FileMode]::Create, [System.IO.FileAccess]::Write)
    $bw = New-Object System.IO.BinaryWriter($fs)
    $bw.Write([uint16]0)
    $bw.Write([uint16]1)
    $bw.Write([uint16]$Sizes.Count)

    $offset = 6 + (16 * $Sizes.Count)
    for ($i = 0; $i -lt $Sizes.Count; $i++) {
        $sz = $Sizes[$i]
        $blob = $pngBlobs[$i]
        $dimByte = if ($sz -ge 256) { [byte]0 } else { [byte]$sz }
        $bw.Write($dimByte)
        $bw.Write($dimByte)
        $bw.Write([byte]0)
        $bw.Write([byte]0)
        $bw.Write([uint16]1)
        $bw.Write([uint16]32)
        $bw.Write([uint32]$blob.Length)
        $bw.Write([uint32]$offset)
        $offset += $blob.Length
    }
    foreach ($blob in $pngBlobs) { $bw.Write($blob) }
    $bw.Dispose()
    $fs.Dispose()
}

function Render-WideAndHero {
    param([System.Drawing.Bitmap]$Master, [int]$W, [int]$H, [string]$OutPath, [bool]$IncludeTagline)
    $bmp = New-Object System.Drawing.Bitmap($W, $H, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $g = [System.Drawing.Graphics]::FromImage($bmp)
    $g.SmoothingMode = [System.Drawing.Drawing2D.SmoothingMode]::HighQuality
    $g.InterpolationMode = [System.Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
    $g.TextRenderingHint = [System.Drawing.Text.TextRenderingHint]::AntiAliasGridFit

    $grad = New-Object System.Drawing.Drawing2D.LinearGradientBrush(
        [System.Drawing.PointF]::new(0, 0),
        [System.Drawing.PointF]::new([float]$W, [float]$H),
        [System.Drawing.Color]::FromArgb(255, 19, 23, 31),
        [System.Drawing.Color]::FromArgb(255, 12, 15, 21)
    )
    $g.FillRectangle($grad, 0, 0, $W, $H)

    # Subtle warm terracotta radial ambient light behind cube
    $glowSize = [int]([Math]::Min($W, $H) * 0.95)
    $gp = New-Object System.Drawing.Drawing2D.GraphicsPath
    $gx = [int]($W * 0.14)
    $gy = [int](($H - $glowSize) / 2)
    $gp.AddEllipse($gx, $gy, $glowSize, $glowSize)
    $pgb = New-Object System.Drawing.Drawing2D.PathGradientBrush($gp)
    $pgb.CenterColor = [System.Drawing.Color]::FromArgb(34, 224, 109, 59)
    $pgb.SurroundColors = @([System.Drawing.Color]::FromArgb(0, 224, 109, 59))
    $g.FillPath($pgb, $gp)

    $iconSize = [int]([Math]::Min($W, $H) * 0.46)
    $iconX = [int]($W * 0.12)
    $iconY = [int](($H - $iconSize) / 2)
    $g.DrawImage($Master, $iconX, $iconY, $iconSize, $iconSize)

    $titleFontSize = [float]($H * 0.145)
    $titleFont = New-Object System.Drawing.Font("Segoe UI Variable Display", $titleFontSize, [System.Drawing.FontStyle]::Bold, [System.Drawing.GraphicsUnit]::Pixel)
    $titleBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(245, 245, 243, 238))
    $textX = [float]($iconX + $iconSize + ($W * 0.05))
    $titleY = if ($IncludeTagline) { [float]($H * 0.36) } else { [float](($H - $titleFontSize * 1.25) / 2.0) }
    $g.DrawString("Muntin", $titleFont, $titleBrush, $textX, $titleY)

    if ($IncludeTagline) {
        $subSize = [float]($H * 0.036)
        $subFont = New-Object System.Drawing.Font("Segoe UI Variable Text", $subSize, [System.Drawing.FontStyle]::Regular, [System.Drawing.GraphicsUnit]::Pixel)
        $subBrush = New-Object System.Drawing.SolidBrush([System.Drawing.Color]::FromArgb(195, 200, 210, 225))
        $g.DrawString("Lightweight desktop organization for Windows 11.", $subFont, $subBrush, $textX + 4, $titleY + $titleFontSize * 1.24)
        $subBrush.Dispose(); $subFont.Dispose()
    }

    $titleBrush.Dispose(); $titleFont.Dispose()
    $pgb.Dispose(); $gp.Dispose(); $grad.Dispose(); $g.Dispose()
    $bmp.Save($OutPath, [System.Drawing.Imaging.ImageFormat]::Png)
    $bmp.Dispose()
}

$master = [MuntinLogoProcessor]::CutoutAndTrim($sourcePath)
try {
    # 1. Master transparent PNG & Dark Card social/Store box-art PNGs
    $master.Save((Join-Path $brandDir "muntin-logo-transparent.png"), [System.Drawing.Imaging.ImageFormat]::Png)

    $darkCard = [MuntinLogoProcessor]::ResizeCentered($master, 1024, 1024, 0.74, [System.Drawing.Color]::FromArgb(255, 16, 20, 27))
    $darkCard.Save((Join-Path $brandDir "muntin-logo-dark-card.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    $darkCard.Dispose()

    $boxArt = [MuntinLogoProcessor]::ResizeCentered($master, 300, 300, 0.76, [System.Drawing.Color]::FromArgb(255, 16, 20, 27))
    $boxArt.Save((Join-Path $brandDir "PartnerCenter_BoxArt_300x300.png"), [System.Drawing.Imaging.ImageFormat]::Png)
    $boxArt.Dispose()

    Render-WideAndHero -Master $master -W 1920 -H 1080 -OutPath (Join-Path $brandDir "StoreHero_1920x1080.png") -IncludeTagline $true

    # 2. Multi-resolution Windows .ico (16..256px)
    Write-MultiResIco -Master $master -OutPath (Join-Path $root "assets\muntin.ico") -Sizes @(16, 20, 24, 32, 40, 48, 64, 128, 256)

    # 3. Full Microsoft Store MSIX package asset matrix (clean transparent icons + wide/splash tiles)
    $msixSquares = @(
        @{ Name = "StoreLogo.png"; W = 50; H = 50; Ratio = 0.88 },
        @{ Name = "StoreLogo.scale-200.png"; W = 100; H = 100; Ratio = 0.88 },
        @{ Name = "StoreLogo.scale-400.png"; W = 200; H = 200; Ratio = 0.88 },
        @{ Name = "Square44x44Logo.png"; W = 44; H = 44; Ratio = 0.90 },
        @{ Name = "Square44x44Logo.scale-200.png"; W = 88; H = 88; Ratio = 0.90 },
        @{ Name = "Square44x44Logo.targetsize-24_altform-unplated.png"; W = 24; H = 24; Ratio = 0.94 },
        @{ Name = "Square44x44Logo.targetsize-48_altform-unplated.png"; W = 48; H = 48; Ratio = 0.94 },
        @{ Name = "Square44x44Logo.targetsize-256_altform-unplated.png"; W = 256; H = 256; Ratio = 0.92 },
        @{ Name = "Square150x150Logo.png"; W = 150; H = 150; Ratio = 0.78 },
        @{ Name = "Square150x150Logo.scale-200.png"; W = 300; H = 300; Ratio = 0.78 }
    )
    foreach ($a in $msixSquares) {
        $bmp = [MuntinLogoProcessor]::ResizeCentered($master, $a.W, $a.H, [float]$a.Ratio, [System.Drawing.Color]::Transparent)
        $bmp.Save((Join-Path $storeDir $a.Name), [System.Drawing.Imaging.ImageFormat]::Png)
        $bmp.Dispose()
    }

    # Wide310x150 and SplashScreen tiles with transparent centered icon
    foreach ($wspec in @(
        @{ Name = "Wide310x150Logo.png"; W = 310; H = 150 },
        @{ Name = "Wide310x150Logo.scale-200.png"; W = 620; H = 300 },
        @{ Name = "SplashScreen.png"; W = 620; H = 300 }
    )) {
        $bmp = [MuntinLogoProcessor]::ResizeCentered($master, $wspec.W, $wspec.H, 0.72, [System.Drawing.Color]::Transparent)
        $bmp.Save((Join-Path $storeDir $wspec.Name), [System.Drawing.Imaging.ImageFormat]::Png)
        $bmp.Dispose()
    }

    Write-Host "Built assets/muntin.ico (9 resolutions), 13 MSIX Store PNGs, and 4 brand/Partner Center PNGs."
} finally {
    $master.Dispose()
}
