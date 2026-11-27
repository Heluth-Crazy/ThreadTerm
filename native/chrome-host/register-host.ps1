[CmdletBinding()]
param([string]$Executable=(Join-Path $PSScriptRoot 'target/debug/threadterm-chrome-host.exe'),[switch]$Edge,[switch]$Chromium,[switch]$TestingOnly)
$ErrorActionPreference='Stop'
$exe=(Get-Item -LiteralPath $Executable).FullName
$name='com.threadterm.page_comments'
$path=Join-Path (Split-Path -Parent $exe) "$name.json"
$manifest=[ordered]@{name=$name;description='ThreadTerm page comments';path=$exe;type='stdio';allowed_origins=@('chrome-extension://gkilflihfedkcboikpjmedoicpomaega/')}
$vendors=@('Google\Chrome')
if($TestingOnly){$vendors=@('Google\Chrome for Testing')}
if($Edge){$vendors+='Microsoft\Edge'}
if($Chromium){$vendors+='Chromium'}
foreach($vendor in $vendors){
  $key="HKCU:\Software\$vendor\NativeMessagingHosts\$name"
  if((Test-Path $key) -and (Get-Item $key).GetValue('') -ne $path){throw "Another host is already registered at $key"}
}
[IO.File]::WriteAllText($path,($manifest|ConvertTo-Json),[Text.UTF8Encoding]::new($false))
foreach($vendor in $vendors){
  $key="HKCU:\Software\$vendor\NativeMessagingHosts\$name"
  New-Item -Path $key -Force | Out-Null
  Set-Item -Path $key -Value $path
  Write-Output "$key -> $path"
}
