# Regenerates res\acriby-switch.ico: the cycle glyph in a blue-to-violet gradient on a
# transparent background, so the app icon matches the tray glyph. Drawn at 8x and box-filtered
# down. PNG frames at 16-256 px.
# Run from the project root: powershell -File scripts\make-icon.ps1 [-Preview <folder>]
param([string]$Preview)
$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Drawing
Add-Type -ReferencedAssemblies System.Drawing -TypeDefinition @'
using System; using System.Drawing; using System.Drawing.Drawing2D; using System.Drawing.Imaging;
using System.Runtime.InteropServices;
public static class CycleIcon {
    // Same numbers as cycle_glyph in src\gfx.rs: a 24-unit grid centred on (12, 12).
    const float Radius = 7.5f, Stroke = 3.0f, Dot = 3.0f, Sweep = 110f;
    // Arrowhead: tip this far ahead of the arc's end, half as wide as this, base this far back.
    const float HeadLength = 4.2f, HeadHalf = 3.9f, HeadBack = 0.2f;
    static readonly float[] Starts = { 200f, 20f };

    static PointF On(double deg, float r) { double t = deg * Math.PI / 180; return new PointF(12 + r * (float)Math.Cos(t), 12 + r * (float)Math.Sin(t)); }

    public static Region Shape() {
        var dot = new GraphicsPath(); dot.AddEllipse(12 - Dot, 12 - Dot, 2 * Dot, 2 * Dot); dot.Flatten(new Matrix(), 0.01f);
        var r = new Region(dot);
        foreach (float start in Starts) {
            var arc = new GraphicsPath(); arc.AddArc(12 - Radius, 12 - Radius, 2 * Radius, 2 * Radius, start, Sweep);
            using (var pen = new Pen(Color.Black, Stroke)) { pen.StartCap = LineCap.Round; pen.EndCap = LineCap.Round; arc.Widen(pen, new Matrix(), 0.01f); }
            arc.FillMode = FillMode.Winding;
            r.Union(arc);
            double end = start + Sweep, t = end * Math.PI / 180;
            PointF p = On(end, Radius);
            float tx = -(float)Math.Sin(t), ty = (float)Math.Cos(t), nx = (float)Math.Cos(t), ny = (float)Math.Sin(t);
            var head = new GraphicsPath();
            head.AddPolygon(new[] {
                new PointF(p.X + tx * HeadLength, p.Y + ty * HeadLength),
                new PointF(p.X + nx * HeadHalf - tx * HeadBack, p.Y + ny * HeadHalf - ty * HeadBack),
                new PointF(p.X - nx * HeadHalf - tx * HeadBack, p.Y - ny * HeadHalf - ty * HeadBack) });
            r.Union(head);
        }
        return r;
    }

    public static Bitmap Render(int size) {
        const int k = 8;
        var big = new Bitmap(size * k, size * k, PixelFormat.Format32bppPArgb);
        using (var g = Graphics.FromImage(big))
        using (var brush = new LinearGradientBrush(new RectangleF(0, 2, 24, 20), Color.FromArgb(255, 64, 156, 255), Color.FromArgb(255, 124, 92, 246), 90f)) {
            g.Clear(Color.Transparent);
            g.SmoothingMode = SmoothingMode.None;
            // Sample pixel centres, so the shape sits evenly in its square.
            g.PixelOffsetMode = PixelOffsetMode.Half;
            g.ScaleTransform(k * size / 24f, k * size / 24f);
            brush.WrapMode = WrapMode.TileFlipXY;
            g.FillRegion(brush, Shape());
        }
        var small = Box(big, k); big.Dispose(); return small;
    }

    // Averages each k x k block of a premultiplied 32-bit image into one straight-alpha pixel.
    static Bitmap Box(Bitmap src, int k) {
        int w = src.Width / k, h = src.Height / k;
        var sd = src.LockBits(new Rectangle(0, 0, src.Width, src.Height), ImageLockMode.ReadOnly, PixelFormat.Format32bppPArgb);
        var s = new byte[sd.Stride * src.Height]; Marshal.Copy(sd.Scan0, s, 0, s.Length); src.UnlockBits(sd);
        var dst = new Bitmap(w, h, PixelFormat.Format32bppArgb);
        var dd = dst.LockBits(new Rectangle(0, 0, w, h), ImageLockMode.WriteOnly, PixelFormat.Format32bppArgb);
        var d = new byte[dd.Stride * h];
        for (int y = 0; y < h; y++) for (int x = 0; x < w; x++) {
            double b = 0, g = 0, r = 0, a = 0;
            for (int j = 0; j < k; j++) for (int i = 0; i < k; i++) {
                int o = (y * k + j) * sd.Stride + (x * k + i) * 4;
                b += s[o]; g += s[o + 1]; r += s[o + 2]; a += s[o + 3];
            }
            int q = y * dd.Stride + x * 4;
            if (a > 0) {
                d[q] = (byte)Math.Min(255, Math.Round(b * 255 / a));
                d[q + 1] = (byte)Math.Min(255, Math.Round(g * 255 / a));
                d[q + 2] = (byte)Math.Min(255, Math.Round(r * 255 / a));
                d[q + 3] = (byte)Math.Round(a / (k * k));
            }
        }
        Marshal.Copy(d, 0, dd.Scan0, d.Length); dst.UnlockBits(dd); return dst;
    }
}
'@
Set-Location (Split-Path $PSScriptRoot -Parent)

$sizes = 16, 20, 24, 32, 40, 48, 64, 256
$frames = foreach ($s in $sizes) {
    $bmp = [CycleIcon]::Render($s)
    $ms = New-Object System.IO.MemoryStream
    $bmp.Save($ms, [System.Drawing.Imaging.ImageFormat]::Png)
    if ($Preview) { New-Item -ItemType Directory -Force $Preview | Out-Null; $bmp.Save((Join-Path $Preview "icon-$s.png")) }
    $bmp.Dispose()
    , @($s, $ms.ToArray())
}
$out = New-Object System.IO.MemoryStream
$w = New-Object System.IO.BinaryWriter $out
$w.Write([uint16]0); $w.Write([uint16]1); $w.Write([uint16]$frames.Count)
$offset = 6 + 16 * $frames.Count
foreach ($f in $frames) {
    $s = $f[0]; $data = $f[1]
    $w.Write([byte]($(if ($s -ge 256) { 0 } else { $s }))); $w.Write([byte]($(if ($s -ge 256) { 0 } else { $s })))
    $w.Write([byte]0); $w.Write([byte]0); $w.Write([uint16]1); $w.Write([uint16]32)
    $w.Write([uint32]$data.Length); $w.Write([uint32]$offset)
    $offset += $data.Length
}
foreach ($f in $frames) { $w.Write([byte[]]$f[1]) }
$w.Flush()
[System.IO.File]::WriteAllBytes((Join-Path (Get-Location) 'res\acriby-switch.ico'), $out.ToArray())
"wrote res\acriby-switch.ico ($($out.Length) bytes, $($frames.Count) sizes)"
