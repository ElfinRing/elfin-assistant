# Определение видеокарты и памяти, выбор модели и размещения слоёв.
# Подключается после common.ps1.

if (-not ('JarvisGguf' -as [type])) {
    Add-Type -TypeDefinition @'
using System;
using System.IO;
using System.Text;
using System.Collections.Generic;

public class JarvisGguf {
    public string Architecture = "";
    public int Layers = 0;
    public int Experts = 0;
    public int Context = 0;
    public long ExpertBytes = 0;
    public long LazyBytes = 0;
    public long InputBytes = 0;
    public long TotalBytes = 0;

    static string Str(BinaryReader r) {
        ulong n = r.ReadUInt64();
        if (n > 16777216) throw new InvalidDataException("gguf string");
        return Encoding.UTF8.GetString(r.ReadBytes((int)n));
    }
    static int Size(uint t) {
        switch (t) {
            case 0: case 1: case 7: return 1;
            case 2: case 3: return 2;
            case 4: case 5: case 6: return 4;
            case 10: case 11: case 12: return 8;
            default: return 0;
        }
    }
    static long Num(BinaryReader r, uint t) {
        switch (t) {
            case 0: case 7: return r.ReadByte();
            case 1: return r.ReadSByte();
            case 2: return r.ReadUInt16();
            case 3: return r.ReadInt16();
            case 4: return r.ReadUInt32();
            case 5: return r.ReadInt32();
            case 10: return (long)r.ReadUInt64();
            case 11: return r.ReadInt64();
            default: r.BaseStream.Seek(Size(t), SeekOrigin.Current); return 0;
        }
    }
    static void Skip(BinaryReader r, uint t) {
        if (t == 8) { ulong n = r.ReadUInt64(); r.BaseStream.Seek((long)n, SeekOrigin.Current); return; }
        if (t == 9) {
            uint at = r.ReadUInt32(); ulong n = r.ReadUInt64();
            int s = Size(at);
            if (s > 0) { r.BaseStream.Seek((long)n * s, SeekOrigin.Current); return; }
            for (ulong i = 0; i < n; i++) Skip(r, at);
            return;
        }
        int z = Size(t);
        if (z == 0) throw new InvalidDataException("gguf type");
        r.BaseStream.Seek(z, SeekOrigin.Current);
    }

    public static JarvisGguf Read(string path) {
        var g = new JarvisGguf();
        using (var fs = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.ReadWrite, 1 << 20))
        using (var r = new BinaryReader(fs)) {
            if (r.ReadUInt32() != 0x46554747) throw new InvalidDataException("not gguf");
            r.ReadUInt32();
            ulong tensors = r.ReadUInt64();
            ulong kvs = r.ReadUInt64();
            long align = 32, nextn = 0;
            for (ulong i = 0; i < kvs; i++) {
                string k = Str(r); uint t = r.ReadUInt32();
                if (k == "general.architecture" && t == 8) { g.Architecture = Str(r); continue; }
                if (t != 8 && t != 9 && Size(t) > 0) {
                    long v = Num(r, t);
                    if (k == "general.alignment") align = v;
                    else if (k.EndsWith(".block_count")) g.Layers = (int)v;
                    else if (k.EndsWith(".expert_count")) g.Experts = (int)v;
                    else if (k == g.Architecture + ".context_length") g.Context = (int)Math.Min(v, int.MaxValue);
                    else if (k.EndsWith(".nextn_predict_layers")) nextn = v;
                    continue;
                }
                Skip(r, t);
            }
            g.Layers -= (int)nextn;
            var list = new List<KeyValuePair<long, string>>();
            for (ulong i = 0; i < tensors; i++) {
                string name = Str(r); uint dims = r.ReadUInt32();
                fs.Seek(8L * dims + 4, SeekOrigin.Current);
                list.Add(new KeyValuePair<long, string>((long)r.ReadUInt64(), name));
            }
            long start = (fs.Position + align - 1) / align * align;
            long data = Math.Max(0, fs.Length - start);
            list.Sort((a, b) => a.Key.CompareTo(b.Key));
            for (int i = 0; i < list.Count; i++) {
                long end = i + 1 < list.Count ? list[i + 1].Key : data;
                long len = Math.Max(0, end - list[i].Key);
                string n = list[i].Value;
                g.TotalBytes += len;
                if (n.StartsWith("per_layer_token_embd")) g.LazyBytes += len;
                else if (n.StartsWith("token_embd")) g.InputBytes += len;
                else if (n.Contains("_exps")) g.ExpertBytes += len;
            }
        }
        return g;
    }
}
'@
}

function Invoke-JarvisNative {
    # В Windows PowerShell 5.1 вывод в stderr при ErrorActionPreference=Stop прерывает скрипт.
    param([string]$Exe, [string[]]$Arguments = @())
    $ErrorActionPreference = 'Continue'
    $out = & $Exe @Arguments 2>&1 | ForEach-Object { "$_" }
    return [pscustomobject]@{ Code = $LASTEXITCODE; Text = ($out -join "`n") }
}

function Get-JarvisGpuVendor {
    param([string]$Name, [string]$Pnp = '')
    if ($Pnp -match 'VEN_10DE' -or $Name -match 'NVIDIA|GeForce|Quadro|Tesla') { return 'NVIDIA' }
    if ($Pnp -match 'VEN_1002|VEN_1022' -or $Name -match 'AMD|Radeon') { return 'AMD' }
    if ($Pnp -match 'VEN_8086' -or $Name -match 'Intel') { return 'Intel' }
    return ''
}

function Test-JarvisIntegratedGpu {
    param([string]$Vendor, [string]$Name)
    if ($Vendor -eq 'Intel') { return -not ($Name -match 'Arc.*\b(Pro\s*)?[AB]\d{2,3}') }
    if ($Vendor -eq 'AMD') {
        if ($Name -match '\bRX\b|Radeon Pro|Radeon VII|Instinct|FirePro|Radeon AI') { return $false }
        return $true
    }
    return $false
}

function ConvertFrom-JarvisDeviceList {
    param([string]$Text)
    foreach ($line in ($Text -split "`r?`n")) {
        if ($line -match '^\s*([A-Za-z]+\d+)\s*:\s*(.+?)\s*\((\d+)\s*MiB,\s*(\d+)\s*MiB free\)') {
            $id = $Matches[1]; $name = $Matches[2]; $total = [int]$Matches[3]; $free = [int]$Matches[4]
            if ($name -match 'llvmpipe|SwiftShader|Basic Render') { continue }
            $vendor = Get-JarvisGpuVendor $name
            [pscustomobject]@{
                Id = $id; Name = $name; Vendor = $vendor; VramMiB = $total; FreeMiB = $free
                Integrated = [bool](Test-JarvisIntegratedGpu $vendor $name)
            }
        }
    }
}

function Get-JarvisSystemGpus {
    # Запасной путь до установки llama.cpp: объём памяти берётся из реестра драйвера.
    $mem = @{}
    $class = 'HKLM:\SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}'
    foreach ($key in @(Get-ChildItem $class -ErrorAction SilentlyContinue)) {
        $p = Get-ItemProperty $key.PSPath -ErrorAction SilentlyContinue
        if (-not $p -or -not $p.DriverDesc) { continue }
        $q = $p.'HardwareInformation.qwMemorySize'
        if ($null -eq $q) { $q = $p.'HardwareInformation.MemorySize' }
        if ($q -is [byte[]]) {
            $q = if ($q.Length -ge 8) { [BitConverter]::ToInt64($q, 0) } elseif ($q.Length -ge 4) { [int64][BitConverter]::ToUInt32($q, 0) } else { 0 }
        }
        if ($q) { $mem[[string]$p.DriverDesc] = [int]([double]$q / 1MB) }
    }
    $i = 0
    foreach ($vc in @(Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue)) {
        $name = [string]$vc.Name
        $vendor = Get-JarvisGpuVendor $name ([string]$vc.PNPDeviceID)
        if (-not $vendor) { continue }
        $total = if ($mem.ContainsKey($name)) { $mem[$name] } else { [int]([double]$vc.AdapterRAM / 1MB) }
        [pscustomobject]@{
            Id = "Vulkan$i"; Name = $name; Vendor = $vendor; VramMiB = $total; FreeMiB = $total
            Integrated = [bool](Test-JarvisIntegratedGpu $vendor $name)
        }
        $i++
    }
}

function Select-JarvisGpu {
    param($Devices, [string]$Forced = '')
    $all = @($Devices | Where-Object { $_ })
    if ($Forced) {
        if ($Forced -match '^(cpu|none)$') { return $null }
        $hit = $all | Where-Object { $_.Id -eq $Forced -or $_.Name -like "*$Forced*" } | Select-Object -First 1
        if ($hit) { return $hit }
        Write-Warning "Устройство $Forced не найдено, выбираю автоматически."
    }
    # Встроенная графика и карты меньше 2 ГБ обычно не быстрее процессора.
    return $all | Where-Object { -not $_.Integrated -and $_.VramMiB -ge 1900 } |
        Sort-Object @{ Expression = 'VramMiB'; Descending = $true }, Id | Select-Object -First 1
}

function Get-JarvisHardware {
    param([string]$Root, [string]$Simulate = '')
    if ($Simulate) {
        $s = Get-Content -LiteralPath $Simulate -Raw -Encoding UTF8 | ConvertFrom-Json
        $devices = @(ConvertFrom-JarvisDeviceList ([string](@($s.devices) -join "`n")))
        $ram = [int]$s.ram_mib; $cores = [int]$s.cores; $logical = [int]$s.logical
    } else {
        $llama = Join-Path $Root 'vendor\llama.cpp\llama-server.exe'
        if (Test-Path -LiteralPath $llama) {
            $devices = @(ConvertFrom-JarvisDeviceList (Invoke-JarvisNative $llama @('--list-devices')).Text)
        } else {
            $devices = @(Get-JarvisSystemGpus)
        }
        $ram = [int]((Get-CimInstance Win32_ComputerSystem).TotalPhysicalMemory / 1MB)
        $cpus = @(Get-CimInstance Win32_Processor)
        $cores = [int](($cpus | Measure-Object NumberOfCores -Sum).Sum)
        $logical = [int](($cpus | Measure-Object NumberOfLogicalProcessors -Sum).Sum)
    }
    if ($cores -lt 1) { $cores = [Math]::Max(1, [Environment]::ProcessorCount) }
    if ($logical -lt $cores) { $logical = $cores }
    $gpu = Select-JarvisGpu $devices $env:JARVIS_DEVICE
    return [pscustomobject]@{
        Gpu = $gpu
        Devices = $devices
        VramMiB = $(if ($gpu) { [int]$gpu.VramMiB } else { 0 })
        RamMiB = $ram
        Cores = $cores
        Logical = $logical
    }
}

function Format-JarvisHardware {
    param($Hw)
    $cpu = "ОЗУ {0:N0} ГБ, ядер {1}" -f ($Hw.RamMiB / 1024), $Hw.Cores
    if ($Hw.Gpu) {
        return ("{0} ({1}, {2}), видеопамять {3} МиБ; {4}" -f $Hw.Gpu.Name, $Hw.Gpu.Vendor, $Hw.Gpu.Id, $Hw.VramMiB, $cpu)
    }
    return "подходящей видеокарты нет, работа на процессоре; $cpu"
}

function Get-JarvisManifest {
    param([string]$Root)
    return Get-Content -LiteralPath (Join-Path $Root 'manifest.json') -Raw -Encoding UTF8 | ConvertFrom-Json
}

function Test-JarvisTunedHardware {
    param($Manifest, $Hw, [string]$ModelName = '')
    $t = $Manifest.tuned_hardware
    if (-not $t -or -not $Hw.Gpu) { return $false }
    if ($Hw.Gpu.Name -notmatch [regex]::Escape([string]$t.gpu_match)) { return $false }
    if ($Hw.VramMiB -lt [int]$t.min_vram_mib) { return $false }
    if (-not $ModelName) { return $true }
    foreach ($pattern in @($t.model_match)) { if ($ModelName -like $pattern) { return $true } }
    return $false
}

function Test-JarvisCatalogFit {
    param($Entry, $Hw)
    if ($Hw.Gpu) {
        if ($Hw.VramMiB -ge [int]$Entry.min_vram_mib -and ($Hw.VramMiB + $Hw.RamMiB) -ge [int]$Entry.min_total_mib) { return $true }
        if ([int]$Entry.min_vram_mib -eq 0) { return $true }
    }
    if ($null -ne $Entry.cpu_min_ram_mib) {
        if ([int]$Entry.cpu_min_ram_mib -eq 0) { return $true }
        return ($Hw.RamMiB -ge [int]$Entry.cpu_min_ram_mib -and $Hw.Cores -ge 4)
    }
    return $false
}

function Select-JarvisCatalogModel {
    param($Manifest, $Hw, [string]$Id = 'auto')
    $catalog = @($Manifest.llm_catalog)
    if ($Id -and $Id -ne 'auto') {
        $hit = $catalog | Where-Object { $_.id -eq $Id -or ($Id -eq 'main' -and $_.main) } | Select-Object -First 1
        if (-not $hit) { throw "Неизвестная модель '$Id'. Доступны: auto, main, $((@($catalog | ForEach-Object id)) -join ', ')" }
        return $hit
    }
    foreach ($entry in $catalog) { if (Test-JarvisCatalogFit $entry $Hw) { return $entry } }
    return $catalog[-1]
}

function Get-JarvisCatalogEntry {
    param($Manifest, [string]$ModelPath)
    $name = [IO.Path]::GetFileName($ModelPath)
    return @($Manifest.llm_catalog) | Where-Object { $_.model.file -eq $name } | Select-Object -First 1
}

function Get-JarvisModelInfo {
    param([string]$Path, $Entry = $null)
    $fileMiB = [int]((Get-Item -LiteralPath $Path).Length / 1MB)
    $info = [pscustomobject]@{ Path = $Path; Layers = 0; Moe = $false; ResidentMiB = $fileMiB; ExpertMiB = 0; InputMiB = 0; Lazy = $false; Context = 0 }
    try {
        $g = [JarvisGguf]::Read($Path)
        $info.Layers = $g.Layers
        $info.Context = $g.Context
        $info.Moe = $g.Experts -gt 1
        $info.Lazy = $g.LazyBytes -gt 1GB
        $lazy = if ($info.Lazy) { $g.LazyBytes } else { 0 }
        $info.ResidentMiB = [int](($g.TotalBytes - $lazy) / 1MB)
        $info.ExpertMiB = [int]($g.ExpertBytes / 1MB)
        $info.InputMiB = [int]($g.InputBytes / 1MB)
        $leaf = [IO.Path]::GetFileName($Path)
        if ($leaf -match '^(.+)-00001-of-(\d{5})\.gguf$') {
            # Модель из нескольких частей: учитываем остальные файлы.
            $stem = $Matches[1]; $count = $Matches[2]
            foreach ($part in @(Get-ChildItem -LiteralPath (Split-Path $Path -Parent) -Filter "*-of-$count.gguf" -File)) {
                if ($part.Name -ne $leaf -and $part.Name.StartsWith("$stem-")) { $info.ResidentMiB += [int]($part.Length / 1MB) }
            }
        }
    } catch {
        if ($Entry) {
            $info.Layers = [int]$Entry.layers
            $info.Moe = [bool]$Entry.moe
            $info.ResidentMiB = [int]$Entry.resident_mib
            $info.Lazy = $info.ResidentMiB -lt $fileMiB * 0.8
            if ($info.Moe) { $info.ExpertMiB = [int]($info.ResidentMiB * 0.9) }
        }
    }
    return $info
}

function Select-JarvisInstalledModel {
    param([string]$Root, $Manifest, $Hw)
    $found = @(Get-JarvisChatModels -Root $Root)
    if ($found.Count -eq 0) { throw 'В каталоге models нет языковой GGUF-модели. Запустите scripts\Setup.ps1.' }
    foreach ($entry in @($Manifest.llm_catalog)) {
        $hit = $found | Where-Object { $_.Name -eq $entry.model.file } | Select-Object -First 1
        if ($hit -and (Test-JarvisCatalogFit $entry $Hw)) { return $hit.FullName }
    }
    # Модели вне каталога: самая крупная из тех, что помещаются с разумной скоростью.
    $infos = @($found | ForEach-Object { Get-JarvisModelInfo $_.FullName (Get-JarvisCatalogEntry $Manifest $_.FullName) } |
        Sort-Object ResidentMiB -Descending)
    foreach ($i in $infos) {
        if ($Hw.Gpu) {
            $limit = if ($i.Moe -and $Hw.VramMiB -ge 7500) { $Hw.VramMiB + $Hw.RamMiB * 0.6 } else { $Hw.VramMiB - 1500 }
            if ($i.ResidentMiB -le $limit) { return $i.Path }
        } elseif ($i.ResidentMiB -le [Math]::Min(4000, $Hw.RamMiB * 0.4)) {
            return $i.Path
        }
    }
    return $infos[-1].Path
}

function Find-JarvisProjector {
    param([string]$Root, $Manifest, [string]$ModelPath)
    $entry = Get-JarvisCatalogEntry $Manifest $ModelPath
    if ($entry) {
        $p = Join-Path $Root ($entry.mmproj.path -replace '/', '\')
        if (Test-Path -LiteralPath $p) { return $p }
        return $null
    }
    $name = [IO.Path]::GetFileName($ModelPath)
    $dir = Split-Path $ModelPath -Parent
    $near = @(Get-ChildItem -LiteralPath $dir -Filter '*mmproj*.gguf' -File -ErrorAction SilentlyContinue)
    $family = ($name -split '-')[0..1] -join '-'
    $hit = $near | Where-Object { $_.Name -like "*$family*" } | Select-Object -First 1
    if ($hit) { return $hit.FullName }
    if ($name -like '*Qwen3.5-35B-A3B*') {
        $p = Join-Path $Root 'models\qwen\mmproj-F16.gguf'
        if (Test-Path -LiteralPath $p) { return $p }
        return $null
    }
    $generic = @($near | Where-Object { $_.Name -match '^mmproj[-_.]?(model[-_.])?(f16|bf16|f32|q8_0)\.gguf$' })
    if ($generic.Count -gt 0) { return $generic[0].FullName }
    return $null
}

function Get-JarvisAutoPlacement {
    param($Hw, $Info, [string]$ProfileName, [int]$Ctx, [int]$ProjectorMiB = 0, [bool]$Running = $false)
    $threads = [Math]::Max(1, [Math]::Min(8, $Hw.Cores))
    $plan = [pscustomobject]@{
        Mode = 'cpu'; Device = 'none'; Ctx = $Ctx; Threads = $threads; ThreadsBatch = [Math]::Max($threads, [Math]::Min(16, $Hw.Cores))
        Fit = 'off'; FitTarget = 1024; Ngl = 0; NCpuMoe = $null; ProjectorOnCpu = $false; Note = 'все слои на процессоре'
    }
    if (-not $Hw.Gpu) {
        $plan.Ctx = [Math]::Min($Ctx, 8192)
        return $plan
    }

    $plan.Mode = 'auto'
    $plan.Device = $Hw.Gpu.Id
    $plan.Threads = [Math]::Max(1, [Math]::Min(8, $(if ($Hw.Cores -ge 8) { $Hw.Cores - 2 } else { $Hw.Cores })))
    if ($Hw.VramMiB -lt 6000) { $plan.Ctx = [Math]::Min($Ctx, 8192) }
    elseif ($Hw.VramMiB -lt 10000) { $plan.Ctx = [Math]::Min($Ctx, 10240) }

    # Пока модель уже загружена, свободная память занижена: для оценки берём полный объём.
    $avail = if ($Running -or $Hw.Gpu.FreeMiB -le 0) { $Hw.VramMiB - 512 } else { [Math]::Min($Hw.VramMiB, $Hw.Gpu.FreeMiB) }
    $margin = switch ($ProfileName) { 'code' { 768 } 'vision' { 1280 } default { 1024 } }
    if ($Hw.VramMiB -lt 6000) { $margin = [Math]::Min($margin, 768) }
    $plan.FitTarget = $margin
    $overhead = 512 + [int]($plan.Ctx / 1024 * 64)
    if ($ProjectorMiB -gt 0) {
        if ($avail - $margin - $overhead - $ProjectorMiB -lt 2048) { $plan.ProjectorOnCpu = $true }
        else { $overhead += $ProjectorMiB + 256 }
    }
    $budget = $avail - $margin - $overhead
    $weights = [Math]::Max(1, $Info.ResidentMiB - $Info.InputMiB)

    if ($ProfileName -eq 'fit' -or $Info.Layers -le 0) {
        $plan.Fit = 'on'; $plan.Ngl = $null; $plan.Note = 'слои подбирает llama.cpp'
        return $plan
    }
    if ($weights -le $budget) {
        $plan.Ngl = 99; $plan.Note = 'вся модель на видеокарте'
        return $plan
    }
    if ($Info.Moe -and $Info.ExpertMiB -gt 0) {
        $dense = $weights - $Info.ExpertMiB
        $perLayer = $Info.ExpertMiB / $Info.Layers
        $onGpu = [int][Math]::Floor(($budget - $dense) / $perLayer)
        if ($onGpu -ge 0) {
            $onGpu = [Math]::Min($Info.Layers, $onGpu)
            $plan.Ngl = 99
            $plan.NCpuMoe = $Info.Layers - $onGpu
            $plan.Note = "эксперты $onGpu из $($Info.Layers) слоёв на видеокарте, остальные на процессоре"
            return $plan
        }
    }
    $layers = [int][Math]::Floor([Math]::Max(0, $budget) / ($weights / $Info.Layers))
    $plan.Ngl = [Math]::Max(0, [Math]::Min($Info.Layers, $layers))
    $plan.Note = "$($plan.Ngl) из $($Info.Layers) слоёв на видеокарте"
    return $plan
}
