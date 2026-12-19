# Runs the PATH transform from installer-hooks.nsh against fake strings. Touches no registry.
# Usage: powershell -NoProfile -File installer/path-transform.test.ps1
$nsh = Get-Content (Join-Path $PSScriptRoot '..\installer-hooks.nsh') -Raw
if ($nsh -notmatch '(?m)^!define TW_PS_TRANSFORM "(.*)"\s*$') { throw 'TW_PS_TRANSFORM not found' }
$code = $Matches[1].Replace('$$', '$')
function Run($p, $d, $m) { Invoke-Expression $code; $n }
$fail = 0
function Check($name, $got, $want) { if ($got -ceq $want) { "ok   $name" } else { "FAIL $name`n  got : $got`n  want: $want"; $script:fail++ } }
$d = "C:\Program Files\Media'Git"
Check 'add prepends'            (Run 'C:\x;D:\y' $d 'add')                        "$d;C:\x;D:\y"
Check 'add is idempotent'       (Run "$d;C:\x" $d 'add')                          "$d;C:\x"
Check 'add moves to the front'  (Run "C:\x;$d;D:\y" $d 'add')                     "$d;C:\x;D:\y"
Check 'add ignores case+slash'  (Run "C:\x;$($d.ToUpper())\;D:\y" $d 'add')       "$d;C:\x;D:\y"
Check 'add keeps %VAR% text'    (Run '%SystemRoot%\system32;%USERPROFILE%\bin' $d 'add') "$d;%SystemRoot%\system32;%USERPROFILE%\bin"
Check 'add to empty'           (Run '' $d 'add')                                 $d
Check 'remove only our entry'   (Run "$d;C:\x;%SystemRoot%\system32;D:\y" $d 'remove') 'C:\x;%SystemRoot%\system32;D:\y'
Check 'remove keeps look-alike' (Run "C:\x;$d-old" $d 'remove')                   "C:\x;$d-old"
Check 'remove last entry'       (Run $d $d 'remove')                              ''
Check 'add keeps empty entries' (Run 'C:\x;;D:\y;' $d 'add')                      "$d;C:\x;;D:\y;"
Check 'remove keeps empty entries' (Run "$d;C:\x;" $d 'remove')                   'C:\x;'
Check 'long path (1503+)'       ((Run (('C:\p{0};' -f 1) * 200 + $d) $d 'remove').Length) (('C:\p1;' * 200).TrimEnd(';')).Length

# Guard: a ';' in the install dir exits 2 before any registry code; a normal dir runs on.
if ($nsh -notmatch '(?m)^!define TW_PS_GUARD "(.*)"\s*$') { throw 'TW_PS_GUARD not found' }
$guard = $Matches[1].Replace('$$', '$')
function Guard($dir) { powershell -NoProfile -Command "`$d='$dir'; $guard; exit 0"; $LASTEXITCODE }
Check 'guard refuses a semicolon dir' (Guard 'C:\a;b\Takewhale') 2
Check 'guard allows a normal dir'     (Guard 'C:\Program Files\Takewhale') 0
# The NSIS hook must call the system powershell by full path, never a bare name.
Check 'hook uses $SYSDIR powershell' ([bool]($nsh -match '"\$SYSDIR\\WindowsPowerShell\\v1\.0\\powershell\.exe"')) $true
Check 'hook has no bare powershell.exe' ([bool]($nsh -match '(?m)^[^;]*[^\\]powershell\.exe -NoProfile')) $false
# MSI: same refusal, as an execute-sequence error action (sees the folder picked in the UI).
$wxs = Get-Content (Join-Path $PSScriptRoot '..\windows\path.wxs') -Raw
Check 'wix refuses a semicolon dir'   ([bool]($wxs -match '(?s)Error="[^"]*semicolon.*?After="CostFinalize">NOT \(REMOVE="ALL"\) AND INSTALLDIR &gt;&lt; ";"')) $true
Check 'wix lets uninstall through'    ([bool]($wxs -match 'NOT \(REMOVE="ALL"\) AND INSTALLDIR')) $true
if ($fail) { exit 1 }
