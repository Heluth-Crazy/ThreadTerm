[CmdletBinding()]
param([string]$Executable=(Join-Path $PSScriptRoot 'target/debug/threadterm-chrome-host.exe'),[switch]$Edge,[switch]$Chromium,[switch]$TestingOnly)
$ErrorActionPreference='Stop'
$name='com.threadterm.page_comments'
$path=Join-Path (Split-Path -Parent ([IO.Path]::GetFullPath($Executable))) "$name.json"
$vendors=@('Google\Chrome')
if($TestingOnly){$vendors=@('Google\Chrome for Testing')}
if($Edge){$vendors+='Microsoft\Edge'}
if($Chromium){$vendors+='Chromium'}
foreach($vendor in $vendors){
  $key="HKCU:\Software\$vendor\NativeMessagingHosts\$name"
  if((Test-Path $key) -and (Get-Item $key).GetValue('') -eq $path){Remove-Item -LiteralPath $key}
}
