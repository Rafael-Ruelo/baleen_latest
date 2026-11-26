@echo off
setlocal
set "BALEEN_URL=http://127.0.0.1:7331/"

cd /d "%~dp0"

rem Reuse Baleen if it is already running.
powershell -NoProfile -Command "try { $response = Invoke-WebRequest -UseBasicParsing -Uri '%BALEEN_URL%' -TimeoutSec 2; if ($response.StatusCode -eq 200 -and $response.Content.Contains('Your files stay on this computer')) { exit 0 }; exit 1 } catch { exit 1 }" >nul 2>&1
if not errorlevel 1 goto openApp

if exist "%~dp0baleen.exe" (
    start "Baleen server" "%~dp0baleen.exe"
) else (
    where cargo >nul 2>&1
    if errorlevel 1 (
        echo Could not find baleen.exe or Cargo.
        echo Place this launcher beside the Baleen release executable,
        echo or install Rust to run the source project with cargo.
        pause
        exit /b 1
    )
    start "Baleen server" /D "%~dp0" cmd /k cargo run
)

echo Starting Baleen. Waiting for its local server...
for /l %%i in (1,1,90) do (
    powershell -NoProfile -Command "try { $response = Invoke-WebRequest -UseBasicParsing -Uri '%BALEEN_URL%' -TimeoutSec 2; if ($response.StatusCode -eq 200 -and $response.Content.Contains('Your files stay on this computer')) { exit 0 }; exit 1 } catch { exit 1 }" >nul 2>&1
    if not errorlevel 1 goto openApp
    timeout /t 1 /nobreak >nul
)

echo Baleen did not start within 90 seconds.
echo Check the Baleen server window for an error, then try again.
pause
exit /b 1

:openApp
start "" "%BALEEN_URL%"
endlocal