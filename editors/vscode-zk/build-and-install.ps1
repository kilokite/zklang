$ErrorActionPreference = "Stop"

$extRoot = Split-Path -Parent $MyInvocation.MyCommand.Path
$pkg = Get-Content (Join-Path $extRoot "package.json") -Raw -Encoding UTF8 | ConvertFrom-Json
$name = $pkg.name
$publisher = $pkg.publisher
$version = $pkg.version
$displayName = $pkg.displayName
$description = $pkg.description
$vsixPath = Join-Path $extRoot "$name-$version.vsix"

# Validate all JSON files and extension.js syntax
foreach ($jf in @("package.json", "language-configuration.json", "syntaxes\zk.tmLanguage.json", "snippets\zk.json")) {
  $null = Get-Content (Join-Path $extRoot $jf) -Raw -Encoding UTF8 | ConvertFrom-Json
}
if (Get-Command node -ErrorAction SilentlyContinue) {
  & node --check (Join-Path $extRoot "extension.js")
  if ($LASTEXITCODE -ne 0) { throw "extension.js 语法校验失败" }
}

if (Test-Path $vsixPath) { Remove-Item $vsixPath -Force }

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

$contentTypesXml = @"
<?xml version="1.0" encoding="utf-8"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension=".json" ContentType="application/json"/>
  <Default Extension=".js" ContentType="application/javascript"/>
  <Default Extension=".vsixmanifest" ContentType="text/xml"/>
</Types>
"@

$manifestXml = @"
<?xml version="1.0" encoding="utf-8"?>
<PackageManifest Version="2.0.0" xmlns="http://schemas.microsoft.com/developer/vsx-schema/2011" xmlns:d="http://schemas.microsoft.com/developer/vsx-schema-design/2011">
  <Metadata>
    <Identity Language="en-US" Id="$name" Version="$version" Publisher="$publisher"/>
    <DisplayName>$displayName</DisplayName>
    <Description xml:space="preserve">$description</Description>
    <Tags>zk,programming language,syntax highlighting,lsp</Tags>
    <Categories>Programming Languages,Snippets,Formatters,Linters</Categories>
    <GalleryFlags>Public</GalleryFlags>
    <Properties>
      <Property Id="Microsoft.VisualStudio.Code.Engine" Value="^1.75.0"/>
    </Properties>
  </Metadata>
  <Installation>
    <InstallationTarget Id="Microsoft.VisualStudio.Code"/>
  </Installation>
  <Dependencies/>
  <Assets>
    <Asset Type="Microsoft.VisualStudio.Code.Manifest" Path="extension/package.json" Addressable="true"/>
  </Assets>
</PackageManifest>
"@

function Add-ZipTextEntry($zip, [string]$entryName, [string]$text) {
  $entry = $zip.CreateEntry($entryName, [System.IO.Compression.CompressionLevel]::Optimal)
  $stream = $entry.Open()
  $bytes = [System.Text.Encoding]::UTF8.GetBytes($text)
  $stream.Write($bytes, 0, $bytes.Length)
  $stream.Dispose()
}

function Add-ZipFileEntry($zip, [string]$entryName, [string]$srcPath) {
  $entry = $zip.CreateEntry($entryName, [System.IO.Compression.CompressionLevel]::Optimal)
  $stream = $entry.Open()
  $bytes = [System.IO.File]::ReadAllBytes($srcPath)
  $stream.Write($bytes, 0, $bytes.Length)
  $stream.Dispose()
}

$fs = [System.IO.File]::Create($vsixPath)
$zip = New-Object System.IO.Compression.ZipArchive($fs, [System.IO.Compression.ZipArchiveMode]::Create)
try {
  Add-ZipTextEntry $zip "[Content_Types].xml" $contentTypesXml
  Add-ZipTextEntry $zip "extension.vsixmanifest" $manifestXml
  Add-ZipFileEntry $zip "extension/package.json" (Join-Path $extRoot "package.json")
  Add-ZipFileEntry $zip "extension/extension.js" (Join-Path $extRoot "extension.js")
  Add-ZipFileEntry $zip "extension/language-configuration.json" (Join-Path $extRoot "language-configuration.json")
  Add-ZipFileEntry $zip "extension/syntaxes/zk.tmLanguage.json" (Join-Path $extRoot "syntaxes\zk.tmLanguage.json")
  Add-ZipFileEntry $zip "extension/snippets/zk.json" (Join-Path $extRoot "snippets\zk.json")
} finally {
  $zip.Dispose()
  $fs.Dispose()
}

Write-Output "已打包 VSIX -> $vsixPath"

if (Get-Command code -ErrorAction SilentlyContinue) {
  & code --install-extension $vsixPath --force
  if ($LASTEXITCODE -ne 0) { throw "code --install-extension 失败" }
  Write-Output "已成功安装到本机 VS Code！"
} else {
  Write-Output "未检测到 code CLI，请手动在 VS Code 中执行 '从 VSIX 安装...' 选择 $vsixPath"
}
