# HyperDownload without rustyfiles

Run from this folder in Windows PowerShell, as your own user (no administrator rights):

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File install-standalone.ps1 -WhatIf   # shows what it would do
powershell -NoProfile -ExecutionPolicy Bypass -File install-standalone.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File uninstall-standalone.ps1         # undo the newest install
```

- Installs to `%LOCALAPPDATA%\HyperDownload`; `tools` there is a junction to `D:\dev\hd-tools` (ffmpeg).
- Old registry keys and files are saved to `D:\dev\backup\<time>`.
- Download lists kept by rustyfiles are not moved: unfinished downloads stay with the rustyfiles copy.
- rustyfiles registers its own copy again if it is started later; run the install again after that.
- `test-sandbox.ps1` tries install and undo in a temporary folder and a scratch registry key.
